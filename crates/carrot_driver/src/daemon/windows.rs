//! Native (no TCP) resident endpoint. A byte-framed acknowledgement lets the server disconnect
//! without losing a buffered response, or hanging forever in FlushFileBuffers on a vanished client.
use super::*;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_INVALID_HANDLE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED, HANDLE_FLAG_INHERIT,
    SetHandleInformation,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[path = "windows_pipe.rs"]
mod pipe;
use pipe::Pipe;

struct Endpoint {
    name: String,
    sid: String,
}
impl Endpoint {
    fn new() -> io::Result<Self> {
        let home = package::home_dir().ok_or_else(|| io::Error::other("cannot find CARROT_HOME"))?;
        std::fs::create_dir_all(&home)?;
        let home = std::fs::canonicalize(home)?;
        let sid = pipe::user_sid()?;
        let mut hash = carrot_sha256::Sha256::new();
        hash.update(sid.as_bytes());
        hash.update(&[0]);
        for unit in home.as_os_str().encode_wide() {
            hash.update(&unit.to_le_bytes());
        }
        Ok(Self { name: format!(r"\\.\pipe\carrot-analysis-v1-{}", hash.finish_hex()), sid })
    }

    fn connect(&self, timeout: Duration) -> io::Result<Pipe> {
        Pipe::open(&self.name, &self.sid, timeout)
    }
}

fn message(method: &str) -> Json {
    static IDS: AtomicU32 = AtomicU32::new(1);
    Json::obj()
        .with("id", IDS.fetch_add(1, Ordering::Relaxed))
        .with("method", method)
        .with("protocol", PROTOCOL)
        .with("compiler", identity())
}

fn exchange(stream: &Pipe, request: Json, timeout: Duration) -> Result<Json, String> {
    let end = Instant::now() + timeout;
    let id = request.get("id").as_u32();
    let mut frame = request.to_text();
    frame.push('\n');
    if frame.len() as u64 > MAX_REQUEST {
        return Err("daemon request exceeds the protocol limit".into());
    }
    stream.write(frame.as_bytes(), end).map_err(|e| e.to_string())?;
    let text = stream.line(MAX_RESPONSE, end).map_err(|e| e.to_string())?;
    stream.write(b"ack\n", end).map_err(|e| e.to_string())?;
    let response = Json::parse(&text)?;
    if response.get("id").as_u32() != id
        || response.get("protocol").as_u32() != Some(PROTOCOL)
        || response.get("compiler").as_str() != Some(&identity())
    {
        return Err("daemon version or response ID mismatch".into());
    }
    if let Some(error) = response.get("error").as_str() {
        return Err(error.into());
    }
    Ok(response.get("result").clone())
}

fn request(endpoint: &Endpoint, method: &str, target: Option<&Path>, test: bool) -> Result<Json, String> {
    let mut req = message(method);
    if let Some(target) = target {
        req = req.with("path", package::source_path_text(target)).with("mode", if test { "test" } else { "check" });
    }
    let stream =
        endpoint.connect(Duration::from_secs(if method == "analyze" { 120 } else { 5 })).map_err(|e| e.to_string())?;
    exchange(&stream, req, Duration::from_secs(if method == "analyze" { 120 } else { 5 }))
}

pub(super) fn checkpoint(target: &Path) -> Option<String> {
    let stream = Endpoint::new().ok()?.connect(Duration::from_millis(250)).ok()?;
    let request = message("checkpoint").with("config", config_stamp()).with("path", package::source_path_text(target));
    exchange(&stream, request, Duration::from_secs(30)).ok()?.get("key").as_str().map(str::to_owned)
}

pub(super) fn verdicts(req: Json) -> Option<Json> {
    let stream = Endpoint::new().ok()?.connect(Duration::from_millis(250)).ok()?;
    exchange(&stream, req, Duration::from_secs(2)).ok()
}

pub(super) fn check_cli(target: &Path, options: &crate::CompileOptions) -> Option<Json> {
    let stream = Endpoint::new().ok()?.connect(Duration::from_millis(250)).ok()?;
    exchange(&stream, cli_request(message("analyze"), target, options), Duration::from_secs(120)).ok()
}

fn transaction(pipe: &Pipe, state: &mut Resident) -> io::Result<bool> {
    let text = pipe.line(MAX_REQUEST, Instant::now() + Duration::from_secs(10))?;
    let (response, stop) = match Json::parse(&text) {
        Ok(req) => state.respond(&req),
        Err(error) => (Json::obj().with("error", error), false),
    };
    let mut text = response.to_text();
    text.push('\n');
    if text.len() as u64 > MAX_RESPONSE {
        text = "{\"error\":\"daemon response too large\"}\n".into();
    }
    // A client may exit immediately after making a complete request. A valid stop still stops.
    if pipe.write(text.as_bytes(), Instant::now() + Duration::from_secs(30)).is_ok() {
        let _ = pipe.line(4, Instant::now() + Duration::from_secs(3));
    }
    Ok(stop)
}

fn serve(endpoint: &Endpoint) -> Result<(), String> {
    let pipe =
        Pipe::bind(&endpoint.name, &endpoint.sid).map_err(|e| format!("cannot create owner-only daemon pipe: {e}"))?;
    let mut state = Resident::default();
    loop {
        match pipe.accept() {
            Ok(()) => {
                let stop = transaction(&pipe, &mut state).unwrap_or(false);
                pipe.disconnect();
                if stop {
                    return Ok(());
                }
            }
            Err(error)
                if matches!(
                    error.raw_os_error().map(|n| n as u32),
                    Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
                ) =>
            {
                pipe.disconnect();
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Keeps the daemon from inheriting this process's standard handles. `Command` lets a child inherit every handle marked
/// for it, whatever the child's own streams are, and a caller that captures the output of `carrot daemon start` waits
/// until the last copy of its pipe is closed: for as long as the daemon runs.
fn keep_std_handles() -> io::Result<()> {
    let handles =
        [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()];
    for handle in handles.into_iter().filter(|handle| !handle.is_null()) {
        // SAFETY: the handle is this process's own and stays open; only its inherit flag changes.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            let error = io::Error::last_os_error();
            // A caller may start this process with a stream it already closed; nothing is inherited then.
            if error.raw_os_error() != Some(ERROR_INVALID_HANDLE as i32) {
                return Err(error);
            }
        }
    }
    Ok(())
}

fn start(endpoint: &Endpoint) -> Result<(), String> {
    // Don't spawn over a busy/incompatible endpoint or a pipe owned by a different principal.
    match endpoint.connect(Duration::from_secs(1)) {
        Ok(stream) => {
            exchange(&stream, message("hello"), Duration::from_secs(5))?;
            println!("daemon already running");
            return Ok(());
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    keep_std_handles().map_err(|e| e.to_string())?;
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["daemon", "serve"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(stream) = endpoint.connect(Duration::from_millis(100))
            && exchange(&stream, message("hello"), Duration::from_millis(500)).is_ok()
        {
            println!("daemon started");
            return Ok(());
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("daemon exited during startup: {status}"));
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err("daemon startup timed out".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn run(args: &[String]) -> Result<ExitCode, String> {
    let endpoint = Endpoint::new().map_err(|e| e.to_string())?;
    match args {
        [cmd] if cmd == "serve" => serve(&endpoint)?,
        [cmd] if cmd == "start" => start(&endpoint)?,
        [cmd] if cmd == "status" => {
            request(&endpoint, "hello", None, false)?;
            println!("daemon running");
        }
        [cmd] if cmd == "stop" => {
            request(&endpoint, "stop", None, false)?;
            println!("daemon stopped");
        }
        [cmd, target] if cmd == "check" || cmd == "test-check" => {
            let target = Path::new(target).canonicalize().map_err(|e| e.to_string())?;
            let result = request(&endpoint, "analyze", Some(&target), cmd == "test-check")?;
            println!("{}", result.to_text());
            return Ok(if result.get("ok").as_bool() == Some(true) { ExitCode::SUCCESS } else { ExitCode::from(1) });
        }
        _ => return Err("usage: carrot daemon start|status|stop|serve [--stdio]|check PATH|test-check PATH".into()),
    }
    Ok(ExitCode::SUCCESS)
}

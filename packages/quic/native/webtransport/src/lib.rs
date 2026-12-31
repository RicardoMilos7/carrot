//! Optional native WebTransport-over-HTTP/3 provider for Carrot.
//!
//! QUIC, TLS, loss recovery, stream/session negotiation and HTTP/3 are supplied
//! by web-transport-quinn/Quinn/rustls. No application packet is encrypted with publicly
//! derivable QUIC Initial keys, and no certificate verification bypass is used.
use bytes::Bytes;
use quinn::{Endpoint, Incoming as IncomingSession};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde::Deserialize;
use std::{
    collections::HashMap,
    ffi::c_void,
    net::SocketAddr,
    panic::{AssertUnwindSafe, catch_unwind},
    slice,
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    runtime::{Builder, Runtime},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use web_transport_quinn::{
    RecvStream, Request, SendStream, ServerBuilder, Session as Connection, SessionError, WebTransportError, quinn,
};

pub const ABI: u32 = 1;
pub const CHUNK: usize = 16_384;
pub const DATAGRAM_MAX: usize = 1200;
const STREAMS: usize = 16;
const WRITE_QUEUE: usize = 8;
const OPEN_QUEUE: usize = 8;
const EVENT_QUEUE: usize = 128;
// Includes all pending handshakes and admissions. The same permit stays
// with each accepted task until its final close event has been queued.
const MAX_SESSIONS: usize = 200;
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(8);

// Stable public statuses; accepted queue writes are not delivery receipts.
pub const OK: i32 = 1;
pub const WOULD_BLOCK: i32 = 0;
pub const CLOSED: i32 = -1;
pub const INVALID: i32 = -2;
pub const FAILED: i32 = -3;
pub const OVERSIZE: i32 = -4;

pub const REQUEST: u32 = 1;
pub const CONNECTED: u32 = 2;
pub const BIDI: u32 = 3;
pub const UNI: u32 = 4;
pub const DATA: u32 = 5;
pub const FIN: u32 = 6;
pub const DATAGRAM: u32 = 7;
pub const SESSION_CLOSED: u32 = 8;
pub const ERROR: u32 = 9;
pub const STREAM_CLOSED: u32 = 10;
// BIDI/UNI incoming vs server-initiated. FIN signals read-side EOF, not
// complete stream termination; STREAM_CLOSED indicates both halves are done.
pub const OUTGOING: u32 = 1;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub bind: String,
    pub certificate: String,
    pub private_key: String,
    pub authority: String,
    pub origin: String,
    pub path: String,
    pub max_sessions: usize,
}

impl Config {
    fn validate(&self) -> Result<SocketAddr, String> {
        let address: SocketAddr = self.bind.parse().map_err(|_| "invalid numeric bind address")?;
        if self.max_sessions == 0
            || self.max_sessions > MAX_SESSIONS
            || self.authority.is_empty()
            || self.authority.len() > 255
            || !self.authority.is_ascii()
            || self.authority.bytes().any(|b| b <= 32 || b == 127 || b"/?#@".contains(&b))
            || self.origin.len() > 512
            || !self.origin.starts_with("https://")
            || self.origin.bytes().any(|b| b <= 32 || b == 127)
            || self.path.len() > 512
            || !self.path.starts_with('/')
            || self.path.contains(['?', '#'])
            || self.path.bytes().any(|b| b <= 32 || b == 127)
            || self.certificate.is_empty()
            || self.private_key.is_empty()
        {
            return Err("invalid authority, secure origin, path, certificate, or session limit".into());
        }
        Ok(address)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct EventHeader {
    pub kind: u32,
    pub flags: u32,
    pub session: u64,
    pub stream: u64,
    pub cookie: u64,
    pub len: usize,
}

#[derive(Debug)]
pub struct Event {
    pub header: EventHeader,
    pub bytes: Vec<u8>,
}
impl Event {
    fn new(kind: u32, session: u64, stream: u64, cookie: u64, flags: u32, bytes: Vec<u8>) -> Self {
        Self { header: EventHeader { kind, session, stream, cookie, flags, len: bytes.len() }, bytes }
    }
    fn error(session: u64, stream: u64, cookie: u64, message: &'static str) -> Self {
        Self::new(ERROR, session, stream, cookie, 0, message.as_bytes().to_vec())
    }
}
struct Write {
    bytes: Vec<u8>,
    end: bool,
}
struct StreamControl {
    writes: Option<mpsc::Sender<Write>>,
    cancel: watch::Sender<bool>,
}
struct Open {
    cookie: u64,
    bidi: bool,
}
struct Session {
    approval: Mutex<Option<oneshot::Sender<bool>>>,
    connection: Mutex<Option<Connection>>,
    streams: Mutex<HashMap<u64, StreamControl>>,
    opens: mpsc::Sender<Open>,
}
struct Shared {
    events: mpsc::Sender<Event>,
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
    ids: AtomicU64,
}

pub struct Server {
    runtime: Option<Runtime>,
    accept: Option<JoinHandle<()>>,
    endpoint: Arc<Endpoint>,
    shared: Arc<Shared>,
    events: Mutex<mpsc::Receiver<Event>>,
    pending_event: Mutex<Option<Event>>,
    port: u16,
}

impl Server {
    pub fn bind(mut config: Config) -> Result<Self, String> {
        let address = config.validate()?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "cannot start bounded transport runtime")?;
        let endpoint = runtime.block_on(async {
            let chain = CertificateDer::pem_file_iter(&config.certificate)
                .map_err(|_| "cannot load certificate")?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "invalid PEM certificate")?;
            let key = PrivateKeyDer::from_pem_file(&config.private_key).map_err(|_| "cannot load private key")?;
            // The upstream provider configures TLS 1.3 with its standard
            // rustls crypto provider, including secure Retry/reset keys.
            let mut quic = quinn::TransportConfig::default();
            // The base HTTP/3 CONNECT/control streams also consume QUIC stream
            // slots. A separate application semaphore enforces STREAMS.
            quic.max_concurrent_bidi_streams((STREAMS as u32 + 1).into())
                .max_concurrent_uni_streams((STREAMS as u32 + 4).into())
                .stream_receive_window((64 * 1024u32).into())
                .receive_window((1024 * 1024u32).into())
                .send_window(1024 * 1024)
                .datagram_receive_buffer_size(Some(32 * 1024))
                .datagram_send_buffer_size(32 * 1024);
            quic.max_idle_timeout(Some(Duration::from_secs(30).try_into().map_err(|_| "invalid idle timeout")?));
            let server = ServerBuilder::new()
                .with_addr(address)
                .with_transport_config(quic)
                .with_certificate(chain, key)
                .map_err(|_| "cannot bind secure WebTransport endpoint")?;
            // Use the raw endpoint and Request::accept below so Retry and a
            // strict semaphore apply before any expensive connection handshake.
            Ok::<_, &str>((*server).clone())
        })?;
        let port = endpoint.local_addr().map_err(|_| "cannot inspect endpoint")?.port();
        // An explicitly empty ephemeral-port spelling is forbidden. Support
        // :0 as a deliberate test/local-development request and pin to the
        // actual assigned port before admission.
        if let Some(host) = config.authority.strip_suffix(":0") {
            if address.port() != 0 {
                return Err("authority :0 requires ephemeral bind".into());
            }
            config.authority = format!("{host}:{port}");
        }
        let endpoint = Arc::new(endpoint);
        let (send, receive) = mpsc::channel(EVENT_QUEUE);
        let shared = Arc::new(Shared { events: send, sessions: Mutex::new(HashMap::new()), ids: AtomicU64::new(1) });
        let accept = runtime.spawn(accept_loop(endpoint.clone(), shared.clone(), Arc::new(config)));
        Ok(Self {
            runtime: Some(runtime),
            accept: Some(accept),
            endpoint,
            shared,
            events: Mutex::new(receive),
            pending_event: Mutex::new(None),
            port,
        })
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    fn session(&self, id: u64) -> Result<Arc<Session>, i32> {
        let all = self.shared.sessions.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => WOULD_BLOCK,
            _ => FAILED,
        })?;
        all.get(&id).cloned().ok_or(CLOSED)
    }
    pub fn poll(&self) -> Result<Option<Event>, i32> {
        self.events.try_lock().map_err(|_| WOULD_BLOCK).map(|mut rx| rx.try_recv().ok())
    }
    pub fn admit(&self, id: u64, allow: bool) -> i32 {
        let session = match self.session(id) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Ok(mut approval) = session.approval.try_lock() else {
            return WOULD_BLOCK;
        };
        match approval.take() {
            Some(tx) => {
                if tx.send(allow).is_ok() {
                    OK
                } else {
                    CLOSED
                }
            }
            None => CLOSED,
        }
    }
    pub fn open(&self, id: u64, cookie: u64, bidi: bool) -> i32 {
        let session = match self.session(id) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Ok(conn) = session.connection.try_lock() else {
            return WOULD_BLOCK;
        };
        if conn.is_none() {
            return CLOSED;
        }
        status(session.opens.try_send(Open { cookie, bidi }))
    }
    pub fn write(&self, id: u64, stream: u64, bytes: &[u8], end: bool) -> i32 {
        if bytes.len() > CHUNK || (bytes.is_empty() && !end) {
            return OVERSIZE;
        }
        let session = match self.session(id) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Ok(mut streams) = session.streams.try_lock() else { return WOULD_BLOCK };
        let Some(stream) = streams.get_mut(&stream) else {
            return CLOSED;
        };
        let Some(tx) = &stream.writes else {
            return CLOSED;
        };
        let answer = queue_write(tx, bytes, end);
        if answer == OK && end {
            stream.writes = None;
        }
        answer
    }
    pub fn datagram(&self, id: u64, bytes: &[u8]) -> i32 {
        if bytes.len() > DATAGRAM_MAX {
            return OVERSIZE;
        }
        let session = match self.session(id) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Ok(connection) = session.connection.try_lock() else {
            return WOULD_BLOCK;
        };
        let Some(conn) = &*connection else {
            return CLOSED;
        };
        let max = conn.max_datagram_size();
        if max == 0 || bytes.len() > max {
            return OVERSIZE;
        }
        match conn.send_datagram(Bytes::copy_from_slice(bytes)) {
            Ok(_) => OK,
            Err(_) => FAILED,
        }
    }
    pub fn cancel_stream(&self, id: u64, stream: u64) -> i32 {
        let session = match self.session(id) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Ok(streams) = session.streams.try_lock() else { return WOULD_BLOCK };
        match streams.get(&stream) {
            Some(s) if s.cancel.send(true).is_ok() => OK,
            _ => CLOSED,
        }
    }
    pub fn close_session(&self, id: u64) -> i32 {
        let session = match self.session(id) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let Ok(connection) = session.connection.try_lock() else {
            return WOULD_BLOCK;
        };
        if let Some(conn) = &*connection {
            conn.close(0, b"closed");
            OK
        } else {
            drop(connection);
            self.admit(id, false)
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            // Quinn Endpoint::accept expects an open endpoint. Stop and
            // join that task before closing the endpoint. Drop joins the
            // runtime threads before the Carrot owner unloads this library.
            // Certificate-file I/O completed during bind; session tasks do
            // no blocking I/O or blocking executor work.
            if let Some(accept) = self.accept.take() {
                accept.abort();
                let _ = runtime.block_on(accept);
            }
            self.endpoint.close(0u32.into(), b"server stopped");
            drop(runtime);
        }
    }
}
// Reserve the bounded slot before allocating/copying caller bytes. In
// particular WouldBlock is cheap and leaves a queued FIN retryable.
fn queue_write(tx: &mpsc::Sender<Write>, bytes: &[u8], end: bool) -> i32 {
    match tx.try_reserve() {
        Ok(permit) => {
            permit.send(Write { bytes: bytes.to_vec(), end });
            OK
        }
        Err(mpsc::error::TrySendError::Full(_)) => WOULD_BLOCK,
        Err(mpsc::error::TrySendError::Closed(_)) => CLOSED,
    }
}
fn status<T>(r: Result<(), mpsc::error::TrySendError<T>>) -> i32 {
    match r {
        Ok(()) => OK,
        Err(mpsc::error::TrySendError::Full(_)) => WOULD_BLOCK,
        Err(mpsc::error::TrySendError::Closed(_)) => CLOSED,
    }
}

async fn accept_loop(endpoint: Arc<Endpoint>, shared: Arc<Shared>, config: Arc<Config>) {
    let sessions = Arc::new(Semaphore::new(config.max_sessions));
    loop {
        let Some(incoming) = endpoint.accept().await else {
            break;
        };
        // Stateless Retry verifies the source address before allocating any
        // per-connection application state. Quinn still manages TLS itself.
        if !incoming.remote_address_validated() {
            let _ = incoming.retry();
            continue;
        }
        let Ok(slot) = sessions.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let id = shared.ids.fetch_add(1, Ordering::Relaxed);
        if id == 0 {
            incoming.refuse();
            continue;
        }
        tokio::spawn(session_task(incoming, id, shared.clone(), config.clone(), slot));
    }
}
async fn session_task(
    incoming: IncomingSession,
    id: u64,
    shared: Arc<Shared>,
    config: Arc<Config>,
    _slot: OwnedSemaphorePermit,
) {
    let Ok(Ok(conn)) = timeout(ADMISSION_TIMEOUT, incoming).await else {
        return;
    };
    let Ok(Ok(request)) = timeout(ADMISSION_TIMEOUT, Request::accept(conn.clone())).await else {
        conn.close(0u32.into(), b"handshake failed");
        return;
    };
    let path =
        request.url.query().map_or_else(|| request.url.path().to_string(), |q| format!("{}?{q}", request.url.path()));
    let mut origins = request.headers.get_all("origin").iter();
    let origin = origins.next().and_then(|v| v.to_str().ok());
    let unique_origin = origins.next().is_none();
    // Exact origin and authority, and exact path without query. The full
    // path including query is sent to the app for token/admission validation.
    if request.url.authority() != config.authority
        || !unique_origin
        || origin != Some(config.origin.as_str())
        || path.len() > 2048
        || path.bytes().any(|b| b <= 32 || b == 127 || b == b'#')
        || path.split_once('?').map_or(path.as_str(), |(route, _)| route) != config.path
    {
        let _ = timeout(ADMISSION_TIMEOUT, request.reject(http::StatusCode::FORBIDDEN)).await;
        return;
    }
    let request_bytes = path.as_bytes().to_vec();
    let (permit_send, permit_recv) = oneshot::channel();
    let (opens, open_rx) = mpsc::channel(OPEN_QUEUE);
    let session = Arc::new(Session {
        approval: Mutex::new(Some(permit_send)),
        connection: Mutex::new(None),
        streams: Mutex::new(HashMap::new()),
        opens,
    });
    shared.sessions.lock().unwrap().insert(id, session.clone());
    let approved = timeout(ADMISSION_TIMEOUT, async {
        shared.events.send(Event::new(REQUEST, id, 0, 0, 0, request_bytes)).await.ok()?;
        permit_recv.await.ok()
    })
    .await;
    if !matches!(approved, Ok(Some(true))) {
        let _ = timeout(ADMISSION_TIMEOUT, request.reject(http::StatusCode::FORBIDDEN)).await;
        shared.sessions.lock().unwrap().remove(&id);
        let _ = shared.events.send(Event::new(SESSION_CLOSED, id, 0, 0, 0, vec![])).await;
        return;
    }
    let connection = match timeout(ADMISSION_TIMEOUT, request.ok()).await {
        Ok(Ok(connection)) => connection,
        _ => {
            shared.sessions.lock().unwrap().remove(&id);
            let _ = shared.events.send(Event::error(id, 0, 0, "WebTransport acceptance failed")).await;
            let _ = shared.events.send(Event::new(SESSION_CLOSED, id, 0, 0, 0, vec![])).await;
            return;
        }
    };
    *session.connection.lock().unwrap() = Some(connection.clone());
    let reason = if shared.events.send(Event::new(CONNECTED, id, 0, 0, 0, vec![])).await.is_ok() {
        session_loop(connection, id, shared.events.clone(), session, open_rx).await
    } else {
        (0, vec![])
    };
    shared.sessions.lock().unwrap().remove(&id);
    let _ = shared.events.send(Event::new(SESSION_CLOSED, id, 0, reason.0, 0, reason.1)).await;
}

async fn session_loop(
    connection: Connection,
    session_id: u64,
    events: mpsc::Sender<Event>,
    session: Arc<Session>,
    mut opens: mpsc::Receiver<Open>,
) -> (u64, Vec<u8>) {
    let mut reason = (0, Vec::new());
    let slots = Arc::new(Semaphore::new(STREAMS));
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            err = connection.closed() => {
                match err {
                    SessionError::WebTransportError(WebTransportError::Closed(code, detail)) => {
                        reason = (code as u64, detail.into_bytes().into_iter().take(512).collect());
                    }
                    SessionError::ConnectionError(quinn::ConnectionError::LocallyClosed) => {},
                    other => { reason.1 = other.to_string().into_bytes().into_iter().take(512).collect(); }
                }
                break;
            },
            done = tasks.join_next(), if !tasks.is_empty() => { let _ = done; },
            incoming = connection.accept_bi() => {
                let Ok((mut send, mut recv)) = incoming else { break; };
                match slots.clone().try_acquire_owned() {
                    Ok(slot) => { tasks.spawn(stream_task(session_id, session.clone(), events.clone(), Some(send), Some(recv), 0, BIDI, 0, slot)); }
                    Err(_) => { let _ = send.reset(0); let _ = recv.stop(0); }
                }
            },
            incoming = connection.accept_uni() => {
                let Ok(mut recv) = incoming else { break; };
                match slots.clone().try_acquire_owned() {
                    Ok(slot) => { tasks.spawn(stream_task(session_id, session.clone(), events.clone(), None, Some(recv), 0, UNI, 0, slot)); }
                    Err(_) => { let _ = recv.stop(0); },
                }
            },
            datagram = connection.read_datagram() => {
                let Ok(packet) = datagram else { break; };
                // Distinct datagrams can drop; never extend the bounded event
                // queue or make a reliable stream wait to preserve this packet.
                if packet.len() <= DATAGRAM_MAX {
                    if let Ok(permit) = events.try_reserve() {
                        permit.send(Event::new(DATAGRAM, session_id, 0, 0, 0, packet.to_vec()));
                    }
                }
            },
            open = opens.recv() => {
                let Some(open) = open else { break; };
                match slots.clone().try_acquire_owned() {
                    Ok(slot) => { tasks.spawn(open_task(connection.clone(), session_id, session.clone(), events.clone(), open, slot)); }
                    Err(_) => { let _ = events.send(Event::error(session_id, 0, open.cookie, "stream limit reached")).await; }
                }
            }
        }
    }
    connection.close(0, b"closed");
    tasks.shutdown().await;
    session.streams.lock().unwrap().clear();
    reason
}
async fn open_task(
    connection: Connection,
    id: u64,
    session: Arc<Session>,
    events: mpsc::Sender<Event>,
    open: Open,
    slot: OwnedSemaphorePermit,
) {
    let result = timeout(ADMISSION_TIMEOUT, async {
        if open.bidi {
            let (send, recv) = connection.open_bi().await.ok()?;
            Some((Some(send), Some(recv), BIDI))
        } else {
            let send = connection.open_uni().await.ok()?;
            Some((Some(send), None, UNI))
        }
    })
    .await;
    if let Ok(Some((send, recv, kind))) = result {
        stream_task(id, session, events, send, recv, open.cookie, kind, OUTGOING, slot).await;
    } else {
        let _ = events.send(Event::error(id, 0, open.cookie, "cannot open stream")).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_task(
    id: u64,
    session: Arc<Session>,
    events: mpsc::Sender<Event>,
    mut send: Option<SendStream>,
    mut recv: Option<RecvStream>,
    cookie: u64,
    kind: u32,
    flags: u32,
    _slot: OwnedSemaphorePermit,
) {
    let stream = send
        .as_ref()
        .map(|s| u64::from(s.quic_id()))
        .or_else(|| recv.as_ref().map(|s| u64::from(s.quic_id())))
        .expect("one direction exists");
    let (tx, mut rx) = mpsc::channel::<Write>(WRITE_QUEUE);
    let (cancel, mut cancelled) = watch::channel(false);
    session.streams.lock().unwrap().insert(stream, StreamControl { writes: send.is_some().then_some(tx), cancel });
    if events.send(Event::new(kind, id, stream, cookie, flags, vec![])).await.is_ok() {
        let read = async {
            if let Some(recv) = recv.as_mut() {
                let mut buffer = vec![0u8; CHUNK];
                loop {
                    match recv.read(&mut buffer).await {
                        Ok(Some(n)) => {
                            if events.send(Event::new(DATA, id, stream, 0, 0, buffer[..n].to_vec())).await.is_err() {
                                break;
                            }
                        }
                        Ok(None) => {
                            let _ = events.send(Event::new(FIN, id, stream, 0, 0, vec![])).await;
                            break;
                        }
                        Err(_) => {
                            let _ = events.send(Event::error(id, stream, 0, "stream read stopped")).await;
                            break;
                        }
                    }
                }
            }
        };
        let write = async {
            if let Some(send) = send.as_mut() {
                while let Some(write) = rx.recv().await {
                    if send.write_all(&write.bytes).await.is_err() {
                        let _ = events.send(Event::error(id, stream, 0, "stream write stopped")).await;
                        break;
                    }
                    if write.end {
                        // Do not accept new writes after the queued FIN.
                        rx.close();
                        if send.finish().is_err() {
                            let _ = events.send(Event::error(id, stream, 0, "stream finish failed")).await;
                        }
                        break;
                    }
                }
            }
        };
        let was_cancelled = tokio::select! {
            _ = cancelled.changed() => true,
            _ = async { tokio::join!(read, write); } => false,
        };
        if was_cancelled {
            if let Some(send) = send.as_mut() {
                let _ = send.reset(0);
            }
            if let Some(mut recv) = recv.take() {
                let _ = recv.stop(0);
            }
        }
    }
    session.streams.lock().unwrap().remove(&stream);
    let _ = events.send(Event::new(STREAM_CLOSED, id, stream, 0, 0, vec![])).await;
}

// Stable C ABI. An owning caller must serialize lifetime/destruction with all
// other calls; pointers designate the declared lengths for the call duration.
unsafe fn input<'a>(p: *const u8, n: usize, max: usize) -> Option<&'a [u8]> {
    if n > max || (n != 0 && p.is_null()) {
        None
    } else if n == 0 {
        Some(&[])
    } else {
        Some(unsafe { slice::from_raw_parts(p, n) })
    }
}
fn no_unwind(f: impl FnOnce() -> i32) -> i32 {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(FAILED)
}
#[unsafe(no_mangle)]
pub extern "C" fn carrot_wt_abi() -> u32 {
    ABI
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrot_wt_start(config: *const u8, len: usize, out_port: *mut u16) -> *mut c_void {
    catch_unwind(AssertUnwindSafe(|| {
        if out_port.is_null() {
            return std::ptr::null_mut();
        }
        let Some(input) = (unsafe { input(config, len, 16_384) }) else {
            return std::ptr::null_mut();
        };
        let Ok(config) = serde_json::from_slice::<Config>(input) else {
            return std::ptr::null_mut();
        };
        let Ok(server) = Server::bind(config) else {
            return std::ptr::null_mut();
        };
        unsafe { out_port.write(server.port()) };
        Box::into_raw(Box::new(server)).cast()
    }))
    .unwrap_or(std::ptr::null_mut())
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrot_wt_stop(handle: *mut c_void) {
    if !handle.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| unsafe { drop(Box::from_raw(handle.cast::<Server>())) }));
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrot_wt_poll(
    handle: *mut c_void,
    header: *mut EventHeader,
    bytes: *mut u8,
    capacity: usize,
) -> i32 {
    no_unwind(|| {
        let Some(server) = (unsafe { handle.cast::<Server>().as_ref() }) else {
            return CLOSED;
        };
        if header.is_null() || bytes.is_null() || capacity > CHUNK {
            return INVALID;
        }
        let Ok(mut pending) = server.pending_event.try_lock() else {
            return WOULD_BLOCK;
        };
        if pending.is_none() {
            match server.poll() {
                Ok(event) => *pending = event,
                Err(e) => return e,
            }
        }
        let Some(event) = pending.as_ref() else {
            return WOULD_BLOCK;
        };
        if event.bytes.len() > capacity {
            return OVERSIZE;
        } // don't lose reliable data
        let event = pending.take().unwrap();
        unsafe {
            header.write(event.header);
            std::ptr::copy_nonoverlapping(event.bytes.as_ptr(), bytes, event.bytes.len());
        }
        OK
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrot_wt_command(
    handle: *mut c_void,
    command: u32,
    session: u64,
    stream: u64,
    data: *const u8,
    len: usize,
    flag: u32,
) -> i32 {
    no_unwind(|| {
        let Some(server) = (unsafe { handle.cast::<Server>().as_ref() }) else {
            return CLOSED;
        };
        let Some(data) = (unsafe { input(data, len, CHUNK) }) else {
            return OVERSIZE;
        };
        if flag > 1 {
            return INVALID;
        }
        match command {
            1 if data.is_empty() => server.admit(session, flag == 1),
            2 if data.is_empty() => server.open(session, stream, flag == 1),
            3 => server.write(session, stream, data, flag == 1),
            4 => server.datagram(session, data),
            5 if data.is_empty() => server.cancel_stream(session, stream),
            6 if data.is_empty() => server.close_session(session),
            _ => INVALID,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Config {
        Config {
            bind: "127.0.0.1:0".into(),
            certificate: "leaf.pem".into(),
            private_key: "key.pem".into(),
            authority: "127.0.0.1:0".into(),
            origin: "https://localhost:8443".into(),
            path: "/game".into(),
            max_sessions: 8,
        }
    }

    #[test]
    fn configuration_refuses_unsafe_or_unbounded_routes() {
        assert!(config().validate().is_ok());
        let mut bad = config();
        bad.max_sessions = 200;
        assert!(bad.validate().is_ok());
        bad.max_sessions = 0;
        assert!(bad.validate().is_err());
        bad.max_sessions = MAX_SESSIONS + 1;
        assert!(bad.validate().is_err());
        let mut bad = config();
        bad.origin = "http://localhost:8443".into();
        assert!(bad.validate().is_err());
        let mut bad = config();
        bad.path = "/game?ambiguous".into();
        assert!(bad.validate().is_err());
        let mut bad = config();
        bad.authority = "example.com/path".into();
        assert!(bad.validate().is_err());
        let mut bad = config();
        bad.bind = "localhost:0".into();
        assert!(bad.validate().is_err());
        assert!(Server::bind(config()).is_err());
    }

    #[test]
    fn reliable_queue_full_is_not_reported_as_delivered() {
        let (send, mut recv) = mpsc::channel::<Write>(WRITE_QUEUE);
        for n in 0..WRITE_QUEUE {
            assert_eq!(queue_write(&send, &[n as u8; CHUNK], false), OK);
        }
        assert_eq!(queue_write(&send, &[255; CHUNK], true), WOULD_BLOCK);
        for n in 0..WRITE_QUEUE {
            let item = recv.try_recv().unwrap();
            assert_eq!(item.bytes, vec![n as u8; CHUNK]);
            assert!(!item.end);
        }
        assert_eq!(queue_write(&send, &[255; CHUNK], true), OK);
        assert!(recv.try_recv().unwrap().end);
        drop(recv);
        assert_eq!(queue_write(&send, &[], false), CLOSED);
    }

    #[test]
    fn c_abi_invalid_handles_and_config_fail_closed() {
        assert_eq!(carrot_wt_abi(), 1);
        unsafe {
            let mut port = 0;
            assert!(carrot_wt_start(std::ptr::null(), 1, &mut port).is_null());
            assert!(carrot_wt_start(b"{}".as_ptr(), 2, &mut port).is_null());
            assert_eq!(carrot_wt_command(std::ptr::null_mut(), 1, 1, 1, std::ptr::null(), 0, 1), CLOSED);
            assert_eq!(carrot_wt_poll(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0), CLOSED);
            carrot_wt_stop(std::ptr::null_mut());
        }
    }
}

//! Local byte pipe for the resident compiler. The kernel enforces the current user's protected
//! DACL; clients verify the kernel-reported owner *before writing anything*, and never permit
//! impersonation. The first instance stays open for the entire server lifetime.
use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::{Authorization::*, *};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::{IO::*, Pipes::*, Threading::*};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: all callers pass a fresh, successful Win32 handle owned by this process.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

/// A security descriptor or SID string returned by an API that specifies LocalFree.
struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

// `sid` belongs to a live token buffer or the descriptor returned by GetSecurityInfo.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    if sid.is_null() || unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _free = Local(text.cast());
    // SID strings contain only S, ASCII digits and '-'. The API owns the NUL terminator.
    let mut size = 0;
    while unsafe { *text.add(size) } != 0 {
        size += 1;
    }
    String::from_utf16(unsafe { std::slice::from_raw_parts(text, size) })
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Windows SID"))
}

pub(super) fn user_sid() -> io::Result<String> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = owned(token)?;
        let mut size = 0;
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size);
        if io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
            || size < size_of::<TOKEN_USER>() as u32
        {
            return Err(io::Error::last_os_error());
        }
        // usize provides the pointer alignment TOKEN_USER requires on x64 and arm64.
        let mut bytes = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(token.as_raw_handle(), TokenUser, bytes.as_mut_ptr().cast(), size, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        sid_text((*bytes.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

fn verify_owner(handle: &OwnedHandle, expected: &str) -> io::Result<()> {
    unsafe {
        let mut sid = null_mut();
        let mut descriptor = null_mut();
        let rc = GetSecurityInfo(
            handle.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let _free = Local(descriptor);
        if sid_text(sid)? != expected {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "daemon pipe belongs to another Windows user"));
        }
        Ok(())
    }
}

pub(super) struct Pipe(OwnedHandle);
impl Pipe {
    pub(super) fn bind(name: &str, sid: &str) -> io::Result<Self> {
        // Explicit owner and protected, one-ACE DACL. No Everyone, Administrators, network or inherited ACEs.
        let policy = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        unsafe {
            let mut descriptor = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                policy.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let _free = Local(descriptor);
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            owned(CreateNamedPipeW(
                wide(name).as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64 * 1024,
                4096,
                250,
                &attributes,
            ))
            .map(Self)
        }
    }

    pub(super) fn open(name: &str, sid: &str, timeout: Duration) -> io::Result<Self> {
        let name = wide(name);
        let end = Instant::now() + timeout;
        loop {
            let h = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            match owned(h) {
                Ok(owned) => {
                    verify_owner(&owned, sid)?;
                    return Ok(Self(owned));
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && Instant::now() < end => {
                    // A client may win the race following WaitNamedPipe: retry the open while the deadline lasts.
                    let left = end.saturating_duration_since(Instant::now()).as_millis().clamp(1, 100) as u32;
                    unsafe { WaitNamedPipeW(name.as_ptr(), left) };
                }
                Err(e) => return Err(e),
            }
        }
    }

    // One operation, one manual-reset event. `issue` borrows the caller's buffers until this method returns.
    // On timeout even a racing completion is drained before the OVERLAPPED, event or buffers are dropped.
    fn operation(
        &self,
        end: Option<Instant>,
        accepting: bool,
        issue: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    ) -> io::Result<usize> {
        unsafe {
            let h = self.0.as_raw_handle();
            let event = owned(CreateEventW(null(), 1, 0, null()))?;
            let mut op: OVERLAPPED = zeroed();
            op.hEvent = event.as_raw_handle();
            if issue(h, &mut op) == 0 {
                let err = io::Error::last_os_error();
                match err.raw_os_error().map(|n| n as u32) {
                    Some(ERROR_PIPE_CONNECTED) if accepting => return Ok(0),
                    Some(ERROR_IO_PENDING) => {}
                    _ => return Err(err),
                }
                let wait = end.map_or(INFINITE, |t| {
                    t.saturating_duration_since(Instant::now()).as_millis().min(u128::from(INFINITE - 1)) as u32
                });
                let rc = WaitForSingleObject(event.as_raw_handle(), wait);
                if rc != WAIT_OBJECT_0 {
                    let failure = if rc == WAIT_TIMEOUT {
                        io::Error::new(io::ErrorKind::TimedOut, "daemon pipe timed out")
                    } else {
                        io::Error::last_os_error()
                    };
                    CancelIoEx(h, &op);
                    let mut ignored = 0;
                    GetOverlappedResult(h, &op, &mut ignored, 1);
                    return Err(failure);
                }
            }
            let mut n = 0;
            if GetOverlappedResult(h, &op, &mut n, 0) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(n as usize)
        }
    }

    pub(super) fn accept(&self) -> io::Result<()> {
        self.operation(None, true, |h, op| unsafe { ConnectNamedPipe(h, op) }).map(|_| ())
    }

    pub(super) fn disconnect(&self) {
        unsafe { DisconnectNamedPipe(self.0.as_raw_handle()) };
    }

    pub(super) fn write(&self, mut bytes: &[u8], end: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            if Instant::now() >= end {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "daemon write deadline"));
            }
            let count = bytes.len().min(64 * 1024) as u32;
            let n = self
                .operation(Some(end), false, |h, op| unsafe { WriteFile(h, bytes.as_ptr(), count, null_mut(), op) })?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "daemon closed its pipe"));
            }
            bytes = &bytes[n..];
        }
        Ok(())
    }

    pub(super) fn line(&self, max: u64, end: Instant) -> io::Result<String> {
        let mut out = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if Instant::now() >= end {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "daemon read deadline"));
            }
            let n = self.operation(Some(end), false, |h, op| unsafe {
                ReadFile(h, chunk.as_mut_ptr(), chunk.len() as u32, null_mut(), op)
            })?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "daemon closed its pipe"));
            }
            if out.len() as u64 + n as u64 > max {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "oversized daemon frame"));
            }
            out.extend_from_slice(&chunk[..n]);
            if let Some(at) = chunk[..n].iter().position(|&b| b == b'\n') {
                if at + 1 != n {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes in daemon frame"));
                }
                return String::from_utf8(out).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn name() -> String {
        format!(
            r"\\.\pipe\carrot-test-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
        )
    }

    #[test]
    fn named_pipe_has_one_protected_user_ace_and_will_not_replace_an_existing_instance() {
        let me = user_sid().unwrap();
        let name = name();
        let server = Pipe::bind(&name, &me).unwrap();
        assert!(Pipe::bind(&name, &me).is_err());
        unsafe {
            let mut acl = null_mut();
            let mut owner = null_mut();
            let mut descriptor = null_mut();
            assert_eq!(
                GetSecurityInfo(
                    server.0.as_raw_handle(),
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
                    &mut owner,
                    null_mut(),
                    &mut acl,
                    null_mut(),
                    &mut descriptor
                ),
                ERROR_SUCCESS
            );
            let _free = Local(descriptor);
            assert_eq!(sid_text(owner).unwrap(), me);
            let (mut control, mut revision) = (0, 0);
            assert_ne!(GetSecurityDescriptorControl(descriptor, &mut control, &mut revision), 0);
            assert_ne!(control & SE_DACL_PROTECTED, 0);
            assert!(!acl.is_null());
            assert_eq!((*acl).AceCount, 1);
            let mut ace = null_mut();
            assert_ne!(GetAce(acl, 0, &mut ace), 0);
            let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            assert_eq!(ace.Header.AceType, 0); // ACCESS_ALLOWED_ACE_TYPE
            assert_eq!(sid_text(std::ptr::addr_of!(ace.SidStart).cast_mut().cast()).unwrap(), me);
        }
        // Real owner retrieval, not just a comparison of the endpoint's name.
        assert_eq!(verify_owner(&server.0, "S-1-0-0").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn named_pipe_times_out_partial_frames_then_accepts_a_fresh_client() {
        let me = user_sid().unwrap();
        let name = name();
        let server = Pipe::bind(&name, &me).unwrap();
        std::thread::scope(|s| {
            let (ready, done) = std::sync::mpsc::channel();
            let client_name = &name;
            let client_sid = &me;
            let client = s.spawn(move || {
                let peer = Pipe::open(client_name, client_sid, Duration::from_secs(5)).unwrap();
                peer.write(b"unfinished", Instant::now() + Duration::from_secs(5)).unwrap();
                done.recv_timeout(Duration::from_secs(5)).unwrap();
            });
            server.accept().unwrap();
            assert_eq!(
                server.line(100, Instant::now() + Duration::from_millis(150)).unwrap_err().kind(),
                io::ErrorKind::TimedOut
            );
            server.disconnect();
            ready.send(()).unwrap();
            client.join().unwrap();
            let peer = s.spawn(|| {
                let peer = Pipe::open(&name, &me, Duration::from_secs(5)).unwrap();
                peer.write(b"ready\n", Instant::now() + Duration::from_secs(5)).unwrap();
                assert_eq!(peer.line(8, Instant::now() + Duration::from_secs(5)).unwrap(), "OK\n");
                peer.write(b"ack\n", Instant::now() + Duration::from_secs(5)).unwrap();
            });
            server.accept().unwrap();
            assert_eq!(server.line(8, Instant::now() + Duration::from_secs(5)).unwrap(), "ready\n");
            server.write(b"OK\n", Instant::now() + Duration::from_secs(5)).unwrap();
            assert_eq!(server.line(4, Instant::now() + Duration::from_secs(5)).unwrap(), "ack\n");
            peer.join().unwrap();
        });
    }
}

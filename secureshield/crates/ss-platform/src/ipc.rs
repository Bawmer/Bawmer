//! Local control channel between `ssctl`/UI and the service.
//!
//! * **Windows**: named pipe `\\.\pipe\SecureShield.Service.<name>` with DACL
//!   `D:P(A;;GA;;;SY)(A;;GA;;;BA)`, i.e. only SYSTEM and Administrators can
//!   connect. An unelevated admin's token carries Administrators as deny-only,
//!   so elevation is required. `FILE_FLAG_FIRST_PIPE_INSTANCE` makes the
//!   service fail loudly if another process already owns the name (pipe
//!   squatting), and `PIPE_REJECT_REMOTE_CLIENTS` blocks network access.
//! * **Unix**: socket file in the data directory, mode 0600, so only the owner
//!   (root for the system service) can connect.
//!
//! Streams are plain blocking `Read + Write`.

use std::io;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

/// Where the service listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint(pub PathBuf);

/// Who may connect to an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// SYSTEM + elevated Administrators (Windows) / owner only (Unix).
    Admin,
    /// Additionally every authenticated local user (Windows `AU`) / everyone who can
    /// reach the socket (Unix, mode 0666). The service must only serve
    /// read-only and harmless requests on such an endpoint.
    User,
    /// Only the account running the server (Windows: DACL with the
    /// process user's SID alone; Unix: mode 0600). For per-user agents
    /// such as the password vault.
    Owner,
}

impl Endpoint {
    /// The endpoint for a data directory. On Windows the pipe name is derived
    /// from `instance` (default `"default"`) so test instances do not collide.
    pub fn for_data_dir(data_dir: &std::path::Path, instance: &str) -> Self {
        #[cfg(windows)]
        {
            let _ = data_dir;
            let safe: String = instance
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect();
            Self(PathBuf::from(format!(
                r"\\.\pipe\SecureShield.Service.{safe}"
            )))
        }
        #[cfg(not(windows))]
        {
            let _ = instance;
            Self(data_dir.join("ssd.sock"))
        }
    }

    /// The user-level (read-only) endpoint for a data directory.
    pub fn user_for_data_dir(data_dir: &std::path::Path, instance: &str) -> Self {
        #[cfg(windows)]
        {
            let _ = data_dir;
            let safe: String = instance
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect();
            Self(PathBuf::from(format!(r"\\.\pipe\SecureShield.User.{safe}")))
        }
        #[cfg(not(windows))]
        {
            let _ = instance;
            Self(data_dir.join("ssd-user.sock"))
        }
    }
}

impl Endpoint {
    /// The calling user's vault agent endpoint: Windows
    /// `\\.\pipe\SecureShield.Vault.<user SID>`, elsewhere
    /// `$XDG_RUNTIME_DIR/secureshield-vault.sock` (or the data directory
    /// under `$HOME` when there is no runtime directory). `SS_VAULT_AGENT`
    /// overrides it (tests).
    ///
    /// # Errors
    /// The user's identity cannot be read (Windows).
    pub fn vault_for_current_user() -> io::Result<Self> {
        if let Some(p) = std::env::var_os("SS_VAULT_AGENT") {
            return Ok(Self(PathBuf::from(p)));
        }
        #[cfg(windows)]
        {
            Ok(Self(PathBuf::from(format!(
                r"\\.\pipe\SecureShield.Vault.{}",
                win::current_user_sid()?
            ))))
        }
        #[cfg(not(windows))]
        {
            let dir = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .filter(|d| d.is_dir())
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(|h| PathBuf::from(h).join(".local/share/secureshield"))
                })
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home directory"))?;
            std::fs::create_dir_all(&dir)?;
            Ok(Self(dir.join("secureshield-vault.sock")))
        }
    }
}

/// A connected stream.
#[cfg(unix)]
pub type Stream = std::os::unix::net::UnixStream;
/// A connected stream.
#[cfg(windows)]
pub type Stream = std::fs::File;

/// Connect to a listening service.
///
/// # Errors
/// I/O errors (not running, access denied).
pub fn connect(ep: &Endpoint) -> io::Result<Stream> {
    #[cfg(unix)]
    {
        std::os::unix::net::UnixStream::connect(&ep.0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Identification level only: a server that is not the service must
        // not be able to impersonate the caller (ImpersonateNamedPipeClient).
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION)
            .open(&ep.0)?;
        win::verify_server(&f)?;
        Ok(f)
    }
}

/// Bounds the blocking pipe/socket I/O of the **current thread**: when the
/// guard is still alive after `limit`, pending synchronous I/O of this thread
/// is cancelled (Windows `CancelSynchronousIo`; the call then fails with
/// `ERROR_OPERATION_ABORTED`). Synchronous named pipes have no timeouts, so a
/// client that connects and never sends (or never reads) would otherwise
/// block a serial service loop for everyone (audit B-02). On Unix use socket
/// timeouts instead; the guard does nothing there.
pub struct IoDeadline {
    #[cfg(windows)]
    done: Option<std::sync::mpsc::Sender<()>>,
    #[cfg(windows)]
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl IoDeadline {
    /// Start the deadline for the calling thread.
    #[must_use]
    pub fn new(limit: std::time::Duration) -> Self {
        #[cfg(windows)]
        {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let Some(thread) = win::current_thread_for_cancel() else {
                return Self {
                    done: None,
                    watcher: None,
                };
            };
            let watcher = std::thread::spawn(move || {
                if rx.recv_timeout(limit) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    thread.cancel_io();
                }
            });
            Self {
                done: Some(tx),
                watcher: Some(watcher),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = limit;
            Self {}
        }
    }
}

impl Drop for IoDeadline {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            drop(self.done.take());
            if let Some(w) = self.watcher.take() {
                let _ = w.join();
            }
        }
    }
}

/// Listening side.
pub struct Server {
    ep: Endpoint,
    #[cfg(unix)]
    listener: std::os::unix::net::UnixListener,
    #[cfg(windows)]
    audience: Audience,
    #[cfg(windows)]
    next: Option<win::Instance>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("endpoint", &self.ep)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Start listening.
    ///
    /// # Errors
    /// I/O errors; on Windows `ERROR_ACCESS_DENIED` if the pipe name is
    /// already owned by another process.
    pub fn bind(ep: &Endpoint) -> io::Result<Self> {
        Self::bind_for(ep, Audience::Admin)
    }

    /// Start listening for `audience`.
    ///
    /// # Errors
    /// As [`Server::bind`].
    pub fn bind_for(ep: &Endpoint, audience: Audience) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(dir) = ep.0.parent() {
                if audience == Audience::Owner && !dir.as_os_str().is_empty() {
                    std::fs::create_dir_all(dir)?;
                }
            }
            remove_stale_socket(&ep.0)?;
            let listener = std::os::unix::net::UnixListener::bind(&ep.0)?;
            let mode = if audience == Audience::User {
                0o666
            } else {
                0o600
            };
            std::fs::set_permissions(&ep.0, std::fs::Permissions::from_mode(mode))?;
            Ok(Self {
                ep: ep.clone(),
                listener,
            })
        }
        #[cfg(windows)]
        {
            let first = win::Instance::create(&ep.0, true, audience)?;
            Ok(Self {
                ep: ep.clone(),
                audience,
                next: Some(first),
            })
        }
    }

    /// Wait for the next client.
    ///
    /// # Errors
    /// I/O errors.
    pub fn accept(&mut self) -> io::Result<Stream> {
        #[cfg(unix)]
        {
            self.listener.accept().map(|(s, _)| s)
        }
        #[cfg(windows)]
        {
            let inst = match self.next.take() {
                Some(i) => i,
                None => win::Instance::create(&self.ep.0, false, self.audience)?,
            };
            let stream = inst.connect()?;
            self.next = Some(win::Instance::create(&self.ep.0, false, self.audience)?);
            Ok(stream)
        }
    }

    /// The endpoint.
    pub fn endpoint(&self) -> &Endpoint {
        &self.ep
    }
}

#[cfg(unix)]
impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.ep.0);
    }
}

/// Remove a leftover socket from a previous run — but only if it is a socket.
#[cfg(unix)]
fn remove_stale_socket(p: &Path) -> io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_socket() => {
            // A live server answers: never steal its endpoint.
            if std::os::unix::net::UnixStream::connect(p).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("{} is in use by a running service", p.display()),
                ));
            }
            std::fs::remove_file(p)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a socket", p.display()),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
mod win {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::path::Path;
    use windows_sys::Win32::Foundation::{
        GetLastError, LocalFree, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    use super::Audience;

    /// SYSTEM and BUILTIN\Administrators: full control. Protected (no inheritance).
    const SDDL_ADMIN: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)";
    /// As above, plus read/write for authenticated local users (`AU`; remote
    /// clients are rejected by `PIPE_REJECT_REMOTE_CLIENTS`). The default medium
    /// mandatory label still keeps low-integrity (sandboxed) processes out. The
    /// service only serves read-only data and quick scans on this pipe.
    const SDDL_USER: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)";

    pub struct Instance(HANDLE);

    /// String SID (`S-1-5-21-…`) of the user running this process.
    pub fn current_user_sid() -> io::Result<String> {
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: pseudo handle of the current process; `token` is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u64; 64];
        let mut len = 0u32;
        // SAFETY: `buf` is writable for its full length.
        let got = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                u32::try_from(buf.len() * 8).unwrap_or(0),
                &raw mut len,
            )
        };
        let err = io::Error::last_os_error();
        // SAFETY: we own `token` and close it once.
        unsafe { drop(std::fs::File::from_raw_handle(token as RawHandle)) };
        if got == 0 {
            return Err(err);
        }
        // SAFETY: GetTokenInformation succeeded; `buf` holds a TOKEN_USER.
        let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut w: *mut u16 = std::ptr::null_mut();
        // SAFETY: valid SID; `w` receives a LocalAlloc'd string freed below.
        if unsafe { ConvertSidToStringSidW(sid, &raw mut w) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `w` is a NUL-terminated UTF-16 string from the call above.
        let out = unsafe {
            let mut n = 0;
            while *w.add(n) != 0 {
                n += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(w, n))
        };
        // SAFETY: allocated by ConvertSidToStringSidW.
        unsafe { LocalFree(w.cast()) };
        Ok(out)
    }

    /// A handle to a thread with `THREAD_TERMINATE` (needed by
    /// `CancelSynchronousIo`); closed on drop.
    pub struct ThreadHandle(HANDLE);

    // SAFETY: a thread handle may be used from any thread.
    unsafe impl Send for ThreadHandle {}

    pub fn current_thread_for_cancel() -> Option<ThreadHandle> {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThreadId, OpenThread, THREAD_TERMINATE,
        };
        // SAFETY: plain calls; the returned handle is owned by ThreadHandle.
        let h = unsafe { OpenThread(THREAD_TERMINATE, 0, GetCurrentThreadId()) };
        (!h.is_null()).then_some(ThreadHandle(h))
    }

    impl ThreadHandle {
        pub fn cancel_io(&self) {
            // SAFETY: valid thread handle with THREAD_TERMINATE; cancelling when
            // nothing is pending just fails with ERROR_NOT_FOUND.
            unsafe { windows_sys::Win32::System::IO::CancelSynchronousIo(self.0) };
        }
    }

    impl Drop for ThreadHandle {
        fn drop(&mut self) {
            // SAFETY: we own the handle and close it once.
            unsafe { drop(std::fs::File::from_raw_handle(self.0 as RawHandle)) };
        }
    }

    /// Pipe squatting from the client side: while the service is stopped,
    /// any local user can create a pipe with the service's name, receive
    /// requests (URLs, e-mails) and answer with fake verdicts. A pipe's owner
    /// is set by its creator's token and cannot be forged without privileges,
    /// so accept only pipes owned by SYSTEM, the Administrators group (the
    /// default owner for elevated admins) or the calling user itself (a
    /// service run in a console for development).
    pub fn verify_server(f: &std::fs::File) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
        use windows_sys::Win32::Security::{
            EqualSid, GetTokenInformation, IsWellKnownSid, TokenUser, WinBuiltinAdministratorsSid,
            WinLocalSystemSid, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        let mut owner: PSID = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: valid pipe handle opened with GENERIC_READ (includes
        // READ_CONTROL); out-pointers are valid; `sd` is LocalFree'd below and
        // `owner` points into it.
        let rc = unsafe {
            GetSecurityInfo(
                f.as_raw_handle() as HANDLE,
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &raw mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut sd,
            )
        };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(
                i32::try_from(rc).unwrap_or(-1),
            ));
        }
        // SAFETY: `owner` is a valid SID inside `sd` (checked rc == 0).
        let mut ok = unsafe {
            IsWellKnownSid(owner, WinLocalSystemSid) != 0
                || IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0
        };
        if !ok {
            let mut token: HANDLE = std::ptr::null_mut();
            // SAFETY: pseudo handle of the current process; `token` receives a
            // handle that is closed below.
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } != 0 {
                let mut buf = vec![0u64; 64]; // 512 bytes, 8-aligned
                let mut len = 0u32;
                // SAFETY: `buf` is writable for its full length; TokenUser
                // fills a TOKEN_USER followed by its SID.
                let got = unsafe {
                    GetTokenInformation(
                        token,
                        TokenUser,
                        buf.as_mut_ptr().cast(),
                        u32::try_from(buf.len() * 8).unwrap_or(0),
                        &raw mut len,
                    )
                };
                if got != 0 {
                    // SAFETY: GetTokenInformation succeeded, so `buf` starts
                    // with an initialised TOKEN_USER whose SID lies in `buf`.
                    let me = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
                    // SAFETY: both are valid SIDs.
                    ok = unsafe { EqualSid(owner, me) } != 0;
                }
                // SAFETY: we own `token` and close it once.
                unsafe { drop(std::fs::File::from_raw_handle(token as RawHandle)) };
            }
        }
        // SAFETY: `sd` was allocated by GetSecurityInfo; `owner` is not used
        // after this.
        unsafe { LocalFree(sd.cast()) };
        if ok {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the SecureShield pipe belongs to another account (refusing to talk to it)",
            ))
        }
    }

    // SAFETY: the pipe handle is owned exclusively by this value and may be
    // moved between threads like any kernel handle.
    unsafe impl Send for Instance {}

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    impl Instance {
        pub fn create(name: &Path, first: bool, audience: Audience) -> io::Result<Self> {
            let owner_sddl;
            let sddl = wide(std::ffi::OsStr::new(match audience {
                Audience::User => SDDL_USER,
                Audience::Admin => SDDL_ADMIN,
                Audience::Owner => {
                    owner_sddl = format!("D:P(A;;GA;;;{})", current_user_sid()?);
                    owner_sddl.as_str()
                }
            }));
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: `sddl` is a NUL-terminated UTF-16 string; `sd` receives a
            // LocalAlloc'd descriptor which we free below.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &raw mut sd,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            let sa = SECURITY_ATTRIBUTES {
                nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let wname = wide(name.as_os_str());
            let mut open_mode = PIPE_ACCESS_DUPLEX;
            if first {
                open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
            }
            // SAFETY: `wname` is NUL-terminated; `sa` and the descriptor it points
            // to are valid for the duration of the call.
            let h = unsafe {
                CreateNamedPipeW(
                    wname.as_ptr(),
                    open_mode,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    0,
                    &raw const sa,
                )
            };
            let err = io::Error::last_os_error();
            // SAFETY: `sd` was allocated by ConvertStringSecurityDescriptor...W.
            unsafe { LocalFree(sd) };
            if h == INVALID_HANDLE_VALUE {
                return Err(err);
            }
            Ok(Self(h))
        }

        /// Block until a client connects; the instance becomes the stream.
        pub fn connect(self) -> io::Result<std::fs::File> {
            // SAFETY: `self.0` is a valid pipe handle; synchronous call (no OVERLAPPED).
            let ok = unsafe { ConnectNamedPipe(self.0, std::ptr::null_mut()) };
            // SAFETY: GetLastError has no preconditions.
            if ok == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
                return Err(io::Error::last_os_error());
            }
            let h = self.0;
            std::mem::forget(self);
            // SAFETY: we own `h` (ownership moved out of `self`, which is forgotten).
            Ok(unsafe { std::fs::File::from_raw_handle(h as RawHandle) })
        }
    }

    impl Drop for Instance {
        fn drop(&mut self) {
            // SAFETY: we own the handle and close it exactly once.
            unsafe { drop(std::fs::File::from_raw_handle(self.0 as RawHandle)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let ep = Endpoint::for_data_dir(d.path(), &format!("test{}", std::process::id()));
        let mut srv = Server::bind(&ep).unwrap();
        #[cfg(windows)]
        {
            // Pipe squatting: a second "first instance" with the same name must fail.
            assert!(Server::bind(&ep).is_err());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&ep.0).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let ep2 = ep.clone();
        let client = std::thread::spawn(move || {
            let mut c = connect(&ep2).unwrap();
            c.write_all(b"ping\n").unwrap();
            let mut line = String::new();
            BufReader::new(c).read_line(&mut line).unwrap();
            line
        });
        let mut s = srv.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&mut s).read_line(&mut line).unwrap();
        assert_eq!(line, "ping\n");
        s.write_all(b"pong\n").unwrap();
        drop(s);
        assert_eq!(client.join().unwrap(), "pong\n");
    }

    #[test]
    fn owner_endpoint_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let ep = {
            let _ = &d;
            let base = Endpoint::vault_for_current_user().unwrap();
            assert!(base.0.to_string_lossy().contains("S-1-"));
            Endpoint(PathBuf::from(format!(
                "{}.t{}",
                base.0.display(),
                std::process::id()
            )))
        };
        #[cfg(unix)]
        let ep = Endpoint(d.path().join("sub/agent.sock"));
        let mut srv = Server::bind_for(&ep, Audience::Owner).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&ep.0).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let ep2 = ep.clone();
        let client = std::thread::spawn(move || {
            let mut c = connect(&ep2).unwrap();
            c.write_all(b"hi\n").unwrap();
        });
        let s = srv.accept().unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        assert_eq!(line, "hi\n");
        client.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_take_over_a_live_endpoint() {
        let d = tempfile::tempdir().unwrap();
        let ep = Endpoint::for_data_dir(d.path(), "live");
        let _first = Server::bind(&ep).unwrap();
        assert_eq!(
            Server::bind(&ep).unwrap_err().kind(),
            std::io::ErrorKind::AddrInUse
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_replace_a_non_socket() {
        let d = tempfile::tempdir().unwrap();
        let ep = Endpoint::for_data_dir(d.path(), "x");
        std::fs::write(&ep.0, b"not a socket").unwrap();
        assert!(Server::bind(&ep).is_err());
        assert_eq!(std::fs::read(&ep.0).unwrap(), b"not a socket");
    }

    /// A client that connects and sends nothing must not block the server
    /// forever (audit B-02).
    #[cfg(windows)]
    #[test]
    fn silent_client_hits_the_io_deadline() {
        let d = tempfile::tempdir().unwrap();
        let ep = Endpoint::for_data_dir(d.path(), &format!("dl{}", std::process::id()));
        let mut srv = Server::bind(&ep).unwrap();
        let ep2 = ep.clone();
        let client = std::thread::spawn(move || {
            let c = connect(&ep2).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(4));
            drop(c);
        });
        let mut s = srv.accept().unwrap();
        let t = std::time::Instant::now();
        let r = {
            let _deadline = IoDeadline::new(std::time::Duration::from_millis(500));
            let mut b = [0u8; 1];
            std::io::Read::read(&mut s, &mut b)
        };
        assert!(r.is_err(), "{r:?}");
        assert!(t.elapsed() < std::time::Duration::from_secs(3));
        client.join().unwrap();
    }
}

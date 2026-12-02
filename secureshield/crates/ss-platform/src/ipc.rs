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
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&ep.0)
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

    // SAFETY: the pipe handle is owned exclusively by this value and may be
    // moved between threads like any kernel handle.
    unsafe impl Send for Instance {}

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    impl Instance {
        pub fn create(name: &Path, first: bool, audience: Audience) -> io::Result<Self> {
            let sddl = wide(std::ffi::OsStr::new(if audience == Audience::User {
                SDDL_USER
            } else {
                SDDL_ADMIN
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
}

//! Layer-3 TUN adapters for the VPN (ADR-0012).
//!
//! * Linux: `/dev/net/tun` with `IFF_TUN | IFF_NO_PI` (needs `CAP_NET_ADMIN`).
//! * Windows: Wintun. `wintun.dll` is loaded **only from an absolute path**
//!   (the install directory), never through the DLL search order.
//!
//! Address, route and DNS configuration is done by the caller; this module
//! only moves packets.

use std::io;
use std::time::Duration;

/// A TUN adapter carrying raw IPv4/IPv6 packets.
pub struct Tun {
    inner: imp::Tun,
}

impl std::fmt::Debug for Tun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tun").field("name", &self.name()).finish()
    }
}

impl Tun {
    /// Create (or attach to) the adapter `name`.
    ///
    /// `driver` is the absolute path of `wintun.dll` on Windows and ignored
    /// elsewhere.
    ///
    /// # Errors
    /// Missing privileges, missing driver, invalid name.
    pub fn create(name: &str, driver: Option<&std::path::Path>) -> io::Result<Self> {
        if name.is_empty()
            || name.len() > 15
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "adapter name: 1-15 of [A-Za-z0-9_-]",
            ));
        }
        Ok(Self {
            inner: imp::Tun::create(name, driver)?,
        })
    }

    /// Interface name.
    pub fn name(&self) -> &str {
        self.inner.name()
    }

    /// OS interface index (routes, firewall rules).
    ///
    /// # Errors
    /// The interface vanished.
    pub fn index(&self) -> io::Result<u32> {
        self.inner.index()
    }

    /// Next packet from the OS, or `None` after `timeout`.
    ///
    /// # Errors
    /// Device errors.
    pub fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
        self.inner.recv(buf, timeout)
    }

    /// Hand a packet to the OS.
    ///
    /// # Errors
    /// Device errors.
    pub fn send(&self, pkt: &[u8]) -> io::Result<()> {
        self.inner.send(pkt)
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    use rustix::ioctl::{ioctl, opcode, Updater};
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::time::Duration;

    const IFF_TUN: i16 = 0x0001;
    const IFF_NO_PI: i16 = 0x1000;
    const IFNAMSIZ: usize = 16;
    /// `TUNSETIFF = _IOW('T', 202, int)`; the kernel reads and writes `struct ifreq`.
    const TUNSETIFF: rustix::ioctl::Opcode = opcode::write::<rustix::ffi::c_int>(b'T', 202);

    pub struct Tun {
        file: File,
        name: String,
    }

    impl Tun {
        pub fn create(name: &str, _driver: Option<&std::path::Path>) -> io::Result<Self> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/net/tun")?;
            // struct ifreq: char ifr_name[16]; union { short ifr_flags; ... } (24 bytes).
            let mut ifr = [0u8; 40];
            ifr[..name.len()].copy_from_slice(name.as_bytes());
            ifr[IFNAMSIZ..IFNAMSIZ + 2].copy_from_slice(&(IFF_TUN | IFF_NO_PI).to_ne_bytes());
            // SAFETY: TUNSETIFF takes a pointer to a 40-byte `struct ifreq`, which
            // `ifr` is; the kernel writes back at most the same 40 bytes.
            let req = unsafe { Updater::<TUNSETIFF, [u8; 40]>::new(&mut ifr) };
            // SAFETY: `file` is an open /dev/net/tun descriptor and `req` is valid
            // for this opcode (see above).
            unsafe { ioctl(&file, req) }.map_err(io::Error::from)?;
            let end = ifr[..IFNAMSIZ]
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(IFNAMSIZ);
            let name = String::from_utf8_lossy(&ifr[..end]).into_owned();
            Ok(Self { file, name })
        }

        pub fn name(&self) -> &str {
            &self.name
        }

        pub fn index(&self) -> io::Result<u32> {
            let s = std::fs::read_to_string(format!("/sys/class/net/{}/ifindex", self.name))?;
            s.trim().parse().map_err(|_| io::Error::other("ifindex"))
        }

        pub fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
            let ts = Timespec::try_from(timeout).map_err(|_| io::Error::other("timeout"))?;
            let mut fds = [PollFd::new(&self.file, PollFlags::IN)];
            match poll(&mut fds, Some(&ts)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => return Ok(None),
                Ok(_) => {}
                Err(e) => return Err(e.into()),
            }
            match (&self.file).read(buf) {
                Ok(n) => Ok(Some(n)),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
                Err(e) => Err(e),
            }
        }

        pub fn send(&self, pkt: &[u8]) -> io::Result<()> {
            (&self.file).write_all(pkt)
        }
    }
}

/// A packet device over a descriptor handed over by the OS (Android
/// `VpnService.Builder.establish()` → `ParcelFileDescriptor.detachFd()`).
#[cfg(unix)]
#[derive(Debug)]
pub struct FdDevice {
    file: std::fs::File,
}

#[cfg(unix)]
impl FdDevice {
    /// Take ownership of `fd`. The caller must own the descriptor and must
    /// not use or close it afterwards (on Android: the value returned by
    /// `ParcelFileDescriptor.detachFd()`). The descriptor is checked to be
    /// open and is closed when the device is dropped.
    ///
    /// # Errors
    /// `fd` is negative or not an open descriptor.
    pub fn adopt(fd: i32) -> io::Result<Self> {
        use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};
        if fd < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative descriptor",
            ));
        }
        // SAFETY: `fd` is non-negative; it is only borrowed for the duration of
        // the F_GETFD query below, which fails (EBADF) if it is not open.
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
        rustix::io::fcntl_getfd(borrowed).map_err(io::Error::from)?;
        // SAFETY: the descriptor is open (checked above) and, per this
        // function's contract, owned by the caller and handed over to us, so
        // no one else closes it.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        Ok(Self {
            file: std::fs::File::from(owned),
        })
    }

    /// Next packet, or `None` after `timeout`.
    ///
    /// # Errors
    /// Device errors.
    pub fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
        use rustix::event::{poll, PollFd, PollFlags, Timespec};
        use std::io::Read;
        let ts = Timespec::try_from(timeout).map_err(|_| io::Error::other("timeout"))?;
        let mut fds = [PollFd::new(&self.file, PollFlags::IN)];
        match poll(&mut fds, Some(&ts)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => return Ok(None),
            Ok(_) => {}
            Err(e) => return Err(e.into()),
        }
        match (&self.file).read(buf) {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Write one packet.
    ///
    /// # Errors
    /// Device errors.
    pub fn send(&self, pkt: &[u8]) -> io::Result<()> {
        use std::io::Write;
        (&self.file).write_all(pkt)
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::sync::Arc;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    /// Fixed adapter GUID so reconnects reuse one adapter instead of piling up
    /// "SecureShield 2", "SecureShield 3", ... in the network settings.
    const ADAPTER_GUID: u128 = 0x5ec0_5e1d_0000_4a11_9e5c_0000_0000_0001;

    pub struct Tun {
        name: String,
        adapter: Arc<wintun::Adapter>,
        session: Arc<wintun::Session>,
    }

    fn err(e: impl std::fmt::Display) -> io::Error {
        io::Error::other(format!("wintun: {e}"))
    }

    impl Tun {
        pub fn create(name: &str, driver: Option<&std::path::Path>) -> io::Result<Self> {
            let path = driver.ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "wintun.dll path required")
            })?;
            if !path.is_absolute() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "wintun.dll path must be absolute",
                ));
            }
            // SAFETY: the DLL is loaded from an absolute path inside the
            // administrator-only install directory (verified by the installer's
            // pinned hash), never via the search order, so no planted DLL runs.
            let lib = unsafe { wintun::load_from_path(path) }.map_err(err)?;
            let adapter = match wintun::Adapter::open(&lib, name) {
                Ok(a) => a,
                Err(_) => wintun::Adapter::create(&lib, name, "SecureShield", Some(ADAPTER_GUID))
                    .map_err(err)?,
            };
            let session = Arc::new(
                adapter
                    .start_session(wintun::MAX_RING_CAPACITY)
                    .map_err(err)?,
            );
            Ok(Self {
                name: name.to_owned(),
                adapter,
                session,
            })
        }

        pub fn name(&self) -> &str {
            &self.name
        }

        pub fn index(&self) -> io::Result<u32> {
            self.adapter.get_adapter_index().map_err(err)
        }

        pub fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
            loop {
                if let Some(p) = self.session.try_receive().map_err(err)? {
                    let b = p.bytes();
                    let n = b.len().min(buf.len());
                    buf[..n].copy_from_slice(&b[..n]);
                    return Ok(Some(n));
                }
                let ev = self.session.get_read_wait_event().map_err(err)?;
                let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
                // SAFETY: `ev` is the session's read-wait event handle, owned by
                // the session, which outlives this call.
                match unsafe { WaitForSingleObject(ev as _, ms) } {
                    WAIT_OBJECT_0 => {}
                    WAIT_TIMEOUT => return Ok(None),
                    _ => return Err(io::Error::last_os_error()),
                }
            }
        }

        pub fn send(&self, pkt: &[u8]) -> io::Result<()> {
            let len = u16::try_from(pkt.len())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "packet too large"))?;
            let mut p = self.session.allocate_send_packet(len).map_err(err)?;
            p.bytes_mut().copy_from_slice(pkt);
            self.session.send_packet(p);
            Ok(())
        }
    }

    impl Drop for Tun {
        fn drop(&mut self) {
            let _ = self.session.shutdown();
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use std::io;
    use std::time::Duration;

    pub struct Tun;

    impl Tun {
        pub fn create(_: &str, _: Option<&std::path::Path>) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "TUN not supported on this platform",
            ))
        }
        pub fn name(&self) -> &str {
            ""
        }
        pub fn index(&self) -> io::Result<u32> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn recv(&self, _: &mut [u8], _: Duration) -> io::Result<Option<usize>> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn send(&self, _: &[u8]) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn fd_device_moves_datagrams_and_owns_the_descriptor() {
        use std::os::fd::IntoRawFd;
        use std::os::unix::net::UnixDatagram;
        assert!(FdDevice::adopt(-1).is_err());
        let (a, b) = UnixDatagram::pair().unwrap();
        let dev = FdDevice::adopt(a.into_raw_fd()).unwrap();
        let mut buf = [0u8; 64];
        assert_eq!(dev.recv(&mut buf, Duration::from_millis(20)).unwrap(), None);
        b.send(b"packet-1").unwrap();
        assert_eq!(dev.recv(&mut buf, Duration::from_secs(1)).unwrap(), Some(8));
        assert_eq!(&buf[..8], b"packet-1");
        dev.send(b"reply").unwrap();
        let mut got = [0u8; 16];
        assert_eq!(b.recv(&mut got).unwrap(), 5);
        drop(dev);
        // The device closed its end: the peer can no longer send to it.
        assert!(b.send(b"x").is_err());
        // A closed descriptor number is refused.
        let (c, _d) = UnixDatagram::pair().unwrap();
        let raw = c.into_raw_fd();
        drop(FdDevice::adopt(raw).unwrap());
        assert!(FdDevice::adopt(raw).is_err());
    }

    #[test]
    fn names_are_validated() {
        for bad in ["", "a-name-that-is-too-long", "sp ace", "semi;colon"] {
            let e = Tun::create(bad, None).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad}");
        }
    }

    /// Needs `CAP_NET_ADMIN`; run with `SS_TUN_TESTS=1`.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_tun_moves_packets() {
        if std::env::var_os("SS_TUN_TESTS").is_none() {
            return;
        }
        let t = Tun::create("sstest0", None).unwrap();
        assert_eq!(t.name(), "sstest0");
        assert!(t.index().unwrap() > 0);
        let run = |args: &[&str]| {
            assert!(std::process::Command::new("ip")
                .args(args)
                .status()
                .unwrap()
                .success());
        };
        run(&["addr", "add", "10.233.0.1/24", "dev", "sstest0"]);
        run(&["link", "set", "sstest0", "up"]);
        // A UDP datagram to 10.233.0.2 is routed into the adapter.
        let s = std::net::UdpSocket::bind("10.233.0.1:0").unwrap();
        s.send_to(b"tun-test", "10.233.0.2:9").unwrap();
        let mut buf = [0u8; 2048];
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            assert!(std::time::Instant::now() < deadline, "no packet");
            if let Some(n) = t.recv(&mut buf, Duration::from_millis(200)).unwrap() {
                if buf[0] >> 4 == 4 && buf[9] == 17 && buf[..n].ends_with(b"tun-test") {
                    break;
                }
            }
        }
    }
}

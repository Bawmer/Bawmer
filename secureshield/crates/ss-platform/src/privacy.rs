//! Camera, microphone and other sensitive-device access: which apps may use
//! them, which used them last, and which are using them right now.
//!
//! * Windows: the per-user capability consent store that Windows itself
//!   keeps for the "recently used" lists in Settings
//!   (`HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore`).
//!   Each app has `Value` (`Allow`/`Deny`) and `LastUsedTimeStart` /
//!   `LastUsedTimeStop` (FILETIME); a start with a zero stop means the app
//!   is using the device now. Desktop apps sit under `NonPackaged`, keyed by
//!   their path with `\` written as `#`.
//! * Linux: open file descriptors on `/dev/video*` (camera) and ALSA
//!   capture devices `/dev/snd/pcmC*D*c` (microphone), read from `/proc`.
//!   Only processes of the current user are visible, which is what the
//!   dashboard needs. There is no permission store, so `allowed` is `None`.
//!
//! Nothing here records or sends anything; the dashboard polls
//! [`UsageWatcher`] to raise "camera in use" alerts.

use std::collections::BTreeSet;

/// A sensitive device or data class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    /// Webcam.
    Camera,
    /// Microphone.
    Microphone,
    /// Location.
    Location,
    /// Contacts.
    Contacts,
    /// Screen capture (Windows "graphicsCaptureProgrammatic").
    ScreenCapture,
}

impl Capability {
    /// All capabilities, in display order.
    pub const ALL: [Capability; 5] = [
        Capability::Camera,
        Capability::Microphone,
        Capability::Location,
        Capability::Contacts,
        Capability::ScreenCapture,
    ];

    /// Stable lower-case name for output and JSON.
    pub fn name(self) -> &'static str {
        match self {
            Capability::Camera => "camera",
            Capability::Microphone => "microphone",
            Capability::Location => "location",
            Capability::Contacts => "contacts",
            Capability::ScreenCapture => "screen",
        }
    }

    /// The Windows consent-store key for this capability.
    pub fn consent_key(self) -> &'static str {
        match self {
            Capability::Camera => "webcam",
            Capability::Microphone => "microphone",
            Capability::Location => "location",
            Capability::Contacts => "contacts",
            Capability::ScreenCapture => "graphicsCaptureProgrammatic",
        }
    }
}

/// One app's relation to one capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAccess {
    /// The capability.
    pub capability: Capability,
    /// Display name: package family name, executable path or process name.
    pub app: String,
    /// Whether the app is allowed (`None`: the OS keeps no setting).
    pub allowed: Option<bool>,
    /// Last use started (Unix seconds).
    pub last_start: Option<u64>,
    /// Last use ended (Unix seconds).
    pub last_stop: Option<u64>,
    /// Using the device right now.
    pub in_use: bool,
}

/// Snapshot of every app the OS knows for the given capabilities.
pub fn app_access(caps: &[Capability]) -> Vec<AppAccess> {
    let mut v = sys::app_access(caps);
    v.sort_by(|a, b| {
        (
            a.capability,
            !a.in_use,
            std::cmp::Reverse(a.last_start),
            &a.app,
        )
            .cmp(&(
                b.capability,
                !b.in_use,
                std::cmp::Reverse(b.last_start),
                &b.app,
            ))
    });
    v
}

/// Whether access to the capability is switched on for the user as a whole
/// (Windows: the master toggle in Settings; elsewhere `None`).
pub fn capability_enabled(cap: Capability) -> Option<bool> {
    sys::capability_enabled(cap)
}

/// A change seen by [`UsageWatcher::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageChange {
    /// The app started using the device.
    Started(Capability, String),
    /// The app stopped using it.
    Stopped(Capability, String),
}

/// Remembers who was using the camera and microphone at the last poll.
#[derive(Debug, Default)]
pub struct UsageWatcher {
    active: BTreeSet<(Capability, String)>,
    primed: bool,
}

impl UsageWatcher {
    /// A watcher that reports nothing for apps already active at the first poll.
    pub fn new() -> Self {
        Self::default()
    }

    /// Who is using the camera or microphone now.
    pub fn active(&self) -> impl Iterator<Item = &(Capability, String)> {
        self.active.iter()
    }

    /// Poll the OS and return the changes since the last call.
    pub fn poll(&mut self) -> Vec<UsageChange> {
        let now = app_access(&[Capability::Camera, Capability::Microphone])
            .into_iter()
            .filter(|a| a.in_use)
            .map(|a| (a.capability, a.app));
        self.update(now)
    }

    /// Apply a snapshot of active uses (also used by tests).
    pub fn update(
        &mut self,
        now: impl IntoIterator<Item = (Capability, String)>,
    ) -> Vec<UsageChange> {
        let now: BTreeSet<_> = now.into_iter().collect();
        let mut out = Vec::new();
        if self.primed {
            out.extend(
                now.difference(&self.active)
                    .map(|(c, a)| UsageChange::Started(*c, a.clone())),
            );
            out.extend(
                self.active
                    .difference(&now)
                    .map(|(c, a)| UsageChange::Stopped(*c, a.clone())),
            );
        }
        self.active = now;
        self.primed = true;
        out
    }
}

/// Convert a Windows FILETIME (100 ns since 1601) to Unix seconds.
pub fn filetime_to_unix(ft: u64) -> Option<u64> {
    const EPOCH_DIFF: u64 = 11_644_473_600;
    if ft == 0 {
        return None;
    }
    (ft / 10_000_000).checked_sub(EPOCH_DIFF)
}

/// Display name for a consent-store subkey: `NonPackaged` names encode the
/// executable path with `#` in place of `\`.
pub fn consent_app_name(key: &str, non_packaged: bool) -> String {
    if non_packaged {
        key.replace('#', "\\")
    } else {
        key.to_owned()
    }
}

/// Which capability a device node path stands for (Linux).
pub fn device_capability(path: &str) -> Option<Capability> {
    if let Some(n) = path.strip_prefix("/dev/video") {
        return (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .then_some(Capability::Camera);
    }
    let pcm = path.strip_prefix("/dev/snd/pcmC")?;
    // pcmC<card>D<device>c — `c` is capture, `p` playback.
    let (card, rest) = pcm.split_once('D')?;
    let dev = rest.strip_suffix('c')?;
    (!card.is_empty()
        && !dev.is_empty()
        && card.bytes().all(|b| b.is_ascii_digit())
        && dev.bytes().all(|b| b.is_ascii_digit()))
    .then_some(Capability::Microphone)
}

#[cfg(unix)]
mod sys {
    use super::{device_capability, AppAccess, Capability};
    use std::collections::BTreeSet;
    use std::fs;

    pub fn capability_enabled(_: Capability) -> Option<bool> {
        None
    }

    pub fn app_access(caps: &[Capability]) -> Vec<AppAccess> {
        let mut seen = BTreeSet::new();
        let Ok(procs) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        for p in procs.flatten() {
            let name = p.file_name();
            let Some(pid) = name
                .to_str()
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            else {
                continue;
            };
            // Other users' fd tables are unreadable; skipped quietly.
            let Ok(fds) = fs::read_dir(p.path().join("fd")) else {
                continue;
            };
            let mut found = BTreeSet::new();
            for fd in fds.flatten() {
                if let Ok(target) = fs::read_link(fd.path()) {
                    if let Some(c) = target.to_str().and_then(device_capability) {
                        if caps.contains(&c) {
                            found.insert(c);
                        }
                    }
                }
            }
            if found.is_empty() {
                continue;
            }
            let comm = fs::read_to_string(format!("/proc/{pid}/comm"))
                .map_or_else(|_| pid.to_owned(), |s| s.trim().to_owned());
            for c in found {
                seen.insert((c, comm.clone()));
            }
        }
        seen.into_iter()
            .map(|(capability, app)| AppAccess {
                capability,
                app,
                allowed: None,
                last_start: None,
                last_stop: None,
                in_use: true,
            })
            .collect()
    }
}

#[cfg(windows)]
mod sys {
    use super::{consent_app_name, filetime_to_unix, AppAccess, Capability};
    use std::ffi::OsStr;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_READ, REG_QWORD, REG_SZ,
    };

    const STORE: &str =
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// An open registry key, closed on drop.
    struct Key(HKEY);

    impl Key {
        fn open(parent: HKEY, path: &str) -> Option<Key> {
            let p = wide(path);
            let mut h: HKEY = std::ptr::null_mut();
            // SAFETY: `p` is NUL-terminated and outlives the call; `h` is a
            // valid out pointer. The returned handle is owned by `Key`.
            let rc = unsafe { RegOpenKeyExW(parent, p.as_ptr(), 0, KEY_READ, &raw mut h) };
            (rc == ERROR_SUCCESS).then_some(Key(h))
        }

        fn sub(&self, name: &str) -> Option<Key> {
            Key::open(self.0, name)
        }

        fn subkeys(&self) -> Vec<String> {
            let mut out = Vec::new();
            let mut buf = [0u16; 512];
            for i in 0u32.. {
                let mut len = u32::try_from(buf.len()).unwrap_or(0);
                // SAFETY: `buf` holds `len` u16s; the optional out pointers
                // are null, which the API permits.
                let rc = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        i,
                        buf.as_mut_ptr(),
                        &raw mut len,
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                if rc != ERROR_SUCCESS {
                    break;
                }
                let n = usize::try_from(len).unwrap_or(0).min(buf.len());
                out.push(
                    std::ffi::OsString::from_wide(&buf[..n])
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            out
        }

        fn raw(&self, name: &str) -> Option<(u32, Vec<u8>)> {
            let n = wide(name);
            let mut ty = 0u32;
            let mut buf = vec![0u8; 1024];
            let mut len = u32::try_from(buf.len()).unwrap_or(0);
            // SAFETY: `n` is NUL-terminated; `buf` has `len` writable bytes;
            // `ty` and `len` are valid out pointers.
            let rc = unsafe {
                RegQueryValueExW(
                    self.0,
                    n.as_ptr(),
                    std::ptr::null(),
                    &raw mut ty,
                    buf.as_mut_ptr(),
                    &raw mut len,
                )
            };
            if rc != ERROR_SUCCESS {
                return None;
            }
            buf.truncate(usize::try_from(len).unwrap_or(0));
            Some((ty, buf))
        }

        fn string(&self, name: &str) -> Option<String> {
            let (ty, b) = self.raw(name)?;
            if ty != REG_SZ {
                return None;
            }
            let w: Vec<u16> = b
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .take_while(|&c| c != 0)
                .collect();
            Some(String::from_utf16_lossy(&w))
        }

        fn qword(&self, name: &str) -> Option<u64> {
            let (ty, b) = self.raw(name)?;
            (ty == REG_QWORD && b.len() == 8)
                .then(|| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
        }

        fn allowed(&self) -> Option<bool> {
            match self.string("Value")?.as_str() {
                "Allow" => Some(true),
                "Deny" => Some(false),
                _ => None,
            }
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the handle came from RegOpenKeyExW and is closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn entry(cap: Capability, k: &Key, app: String) -> Option<AppAccess> {
        let start = k.qword("LastUsedTimeStart");
        let stop = k.qword("LastUsedTimeStop");
        let allowed = k.allowed();
        if allowed.is_none() && start.is_none() {
            return None;
        }
        Some(AppAccess {
            capability: cap,
            app,
            allowed,
            last_start: start.and_then(filetime_to_unix),
            last_stop: stop.and_then(filetime_to_unix),
            in_use: start.is_some_and(|s| s != 0) && stop == Some(0),
        })
    }

    pub fn capability_enabled(cap: Capability) -> Option<bool> {
        Key::open(HKEY_CURRENT_USER, STORE)?
            .sub(cap.consent_key())?
            .allowed()
    }

    pub fn app_access(caps: &[Capability]) -> Vec<AppAccess> {
        let mut out = Vec::new();
        let Some(store) = Key::open(HKEY_CURRENT_USER, STORE) else {
            return out;
        };
        for &cap in caps {
            let Some(root) = store.sub(cap.consent_key()) else {
                continue;
            };
            for name in root.subkeys() {
                if name == "NonPackaged" {
                    let Some(np) = root.sub(&name) else { continue };
                    for exe in np.subkeys() {
                        if let Some(k) = np.sub(&exe) {
                            out.extend(entry(cap, &k, consent_app_name(&exe, true)));
                        }
                    }
                } else if let Some(k) = root.sub(&name) {
                    out.extend(entry(cap, &k, consent_app_name(&name, false)));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetimes_convert() {
        assert_eq!(filetime_to_unix(0), None);
        assert_eq!(filetime_to_unix(116_444_736_000_000_000), Some(0));
        assert_eq!(
            filetime_to_unix(133_000_000_000_000_000),
            Some(1_655_526_400)
        );
        assert_eq!(filetime_to_unix(1), None);
    }

    #[test]
    fn consent_names_decode() {
        assert_eq!(
            consent_app_name("C:#Program Files#Zoom#bin#Zoom.exe", true),
            r"C:\Program Files\Zoom\bin\Zoom.exe"
        );
        assert_eq!(
            consent_app_name("Microsoft.WindowsCamera_8wekyb3d8bbwe", false),
            "Microsoft.WindowsCamera_8wekyb3d8bbwe"
        );
    }

    #[test]
    fn device_nodes_classify() {
        assert_eq!(device_capability("/dev/video0"), Some(Capability::Camera));
        assert_eq!(device_capability("/dev/video12"), Some(Capability::Camera));
        assert_eq!(device_capability("/dev/video"), None);
        assert_eq!(device_capability("/dev/videox"), None);
        assert_eq!(
            device_capability("/dev/snd/pcmC0D0c"),
            Some(Capability::Microphone)
        );
        assert_eq!(
            device_capability("/dev/snd/pcmC1D10c"),
            Some(Capability::Microphone)
        );
        assert_eq!(device_capability("/dev/snd/pcmC0D0p"), None);
        assert_eq!(device_capability("/dev/snd/pcmCD0c"), None);
        assert_eq!(device_capability("/dev/snd/controlC0"), None);
        assert_eq!(device_capability("/tmp/x"), None);
    }

    #[test]
    fn watcher_reports_changes_after_first_poll() {
        let mut w = UsageWatcher::new();
        let zoom = (Capability::Camera, "zoom".to_owned());
        let mic = (Capability::Microphone, "zoom".to_owned());
        assert!(
            w.update([zoom.clone()]).is_empty(),
            "already active at start"
        );
        assert_eq!(w.active().count(), 1);
        assert_eq!(
            w.update([zoom.clone(), mic.clone()]),
            vec![UsageChange::Started(Capability::Microphone, "zoom".into())]
        );
        assert_eq!(
            w.update([mic]),
            vec![UsageChange::Stopped(Capability::Camera, "zoom".into())]
        );
        assert_eq!(
            w.update([(Capability::Microphone, "zoom".to_owned())]),
            vec![]
        );
    }

    #[test]
    fn snapshot_works_here() {
        // No camera in CI; the scan must still succeed and be consistent.
        let all = app_access(&Capability::ALL);
        assert!(all.iter().all(|a| Capability::ALL.contains(&a.capability)));
        let mut w = UsageWatcher::new();
        let _ = w.poll();
        let _ = capability_enabled(Capability::Camera);
        assert_eq!(Capability::ALL.map(Capability::name).len(), 5);
        assert!(Capability::ALL.iter().all(|c| !c.consent_key().is_empty()));
    }
}

//! Performance and session helpers: working-set trim (Boost), the user's
//! "quiet time" state (full-screen apps, presentations), the Recycle Bin and
//! the clipboard (Bank Mode).
//!
//! Windows implements all of it; elsewhere the functions report
//! "unsupported" (`None` / `false`) so callers can say so instead of
//! pretending.

/// Result of trimming working sets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrimReport {
    /// Processes trimmed.
    pub trimmed: usize,
    /// Working-set bytes released (sum of before − after).
    pub freed_bytes: u64,
}

/// Ask Windows to page out the working sets of these processes (the memory
/// returns on demand; nothing is killed). Processes we may not open are
/// skipped. `None` on systems without the facility.
pub fn trim_working_sets(pids: &[u32]) -> Option<TrimReport> {
    #[cfg(windows)]
    return Some(sys::trim(pids));
    #[cfg(not(windows))]
    sys::trim(pids)
}

/// The user is busy: a full-screen app (game, video), Direct3D exclusive
/// mode or presentation mode. `None` where this cannot be detected.
pub fn quiet_time() -> Option<bool> {
    sys::quiet_time()
}

/// Items and bytes in the current user's Recycle Bin (all drives).
pub fn recycle_bin_size() -> Option<(u64, u64)> {
    sys::recycle_bin_size()
}

/// Empty the current user's Recycle Bin without confirmation dialogs.
/// Returns `false` where unsupported or on failure.
pub fn empty_recycle_bin() -> bool {
    sys::empty_recycle_bin()
}

/// Clear the clipboard. Returns whether it was cleared.
pub fn clear_clipboard() -> bool {
    sys::clear_clipboard()
}

/// A number that changes whenever the clipboard content changes (`None`
/// where unsupported).
pub fn clipboard_sequence() -> Option<u32> {
    #[cfg(windows)]
    return Some(sys::clipboard_sequence());
    #[cfg(not(windows))]
    sys::clipboard_sequence()
}

#[cfg(not(windows))]
mod sys {
    use super::TrimReport;
    pub fn trim(_: &[u32]) -> Option<TrimReport> {
        None
    }
    pub fn quiet_time() -> Option<bool> {
        None
    }
    pub fn recycle_bin_size() -> Option<(u64, u64)> {
        None
    }
    pub fn empty_recycle_bin() -> bool {
        false
    }
    pub fn clear_clipboard() -> bool {
        false
    }
    pub fn clipboard_sequence() -> Option<u32> {
        None
    }
}

#[cfg(windows)]
mod sys {
    use super::TrimReport;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, SetProcessWorkingSetSize, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    };
    use windows_sys::Win32::UI::Shell::{
        SHEmptyRecycleBinW, SHQueryRecycleBinW, SHQueryUserNotificationState, QUNS_BUSY,
        QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHERB_NOCONFIRMATION,
        SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHQUERYRBINFO,
    };

    fn working_set(h: HANDLE) -> Option<u64> {
        let mut c: PROCESS_MEMORY_COUNTERS = PROCESS_MEMORY_COUNTERS {
            cb: 0,
            PageFaultCount: 0,
            PeakWorkingSetSize: 0,
            WorkingSetSize: 0,
            QuotaPeakPagedPoolUsage: 0,
            QuotaPagedPoolUsage: 0,
            QuotaPeakNonPagedPoolUsage: 0,
            QuotaNonPagedPoolUsage: 0,
            PagefileUsage: 0,
            PeakPagefileUsage: 0,
        };
        let size = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
        c.cb = size;
        // SAFETY: `h` is a live process handle; `c` is a properly sized,
        // writable PROCESS_MEMORY_COUNTERS.
        let ok = unsafe { K32GetProcessMemoryInfo(h, &raw mut c, size) };
        (ok != 0).then_some(c.WorkingSetSize as u64)
    }

    pub fn trim(pids: &[u32]) -> TrimReport {
        let mut r = TrimReport::default();
        for &pid in pids {
            // SAFETY: plain call; a null handle is checked below.
            let h = unsafe {
                OpenProcess(
                    PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            if h.is_null() {
                continue;
            }
            let before = working_set(h);
            // SAFETY: `h` was opened with PROCESS_SET_QUOTA; (usize::MAX,
            // usize::MAX) is the documented "trim" request.
            let ok = unsafe { SetProcessWorkingSetSize(h, usize::MAX, usize::MAX) };
            let after = working_set(h);
            // SAFETY: closing the handle we opened, once.
            unsafe { CloseHandle(h) };
            if ok != 0 {
                r.trimmed += 1;
                if let (Some(b), Some(a)) = (before, after) {
                    r.freed_bytes += b.saturating_sub(a);
                }
            }
        }
        r
    }

    pub fn quiet_time() -> Option<bool> {
        let mut state = 0;
        // SAFETY: `state` is a valid out pointer.
        let hr = unsafe { SHQueryUserNotificationState(&raw mut state) };
        if hr < 0 {
            return None;
        }
        Some(matches!(
            state,
            QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
        ))
    }

    pub fn recycle_bin_size() -> Option<(u64, u64)> {
        let mut info = SHQUERYRBINFO {
            cbSize: u32::try_from(std::mem::size_of::<SHQUERYRBINFO>()).ok()?,
            i64Size: 0,
            i64NumItems: 0,
        };
        // SAFETY: null root = all drives; `info` is sized and writable.
        let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &raw mut info) };
        if hr < 0 {
            return None;
        }
        Some((
            u64::try_from(info.i64NumItems).unwrap_or(0),
            u64::try_from(info.i64Size).unwrap_or(0),
        ))
    }

    pub fn empty_recycle_bin() -> bool {
        // SAFETY: null window and null root (all drives) are permitted.
        let hr = unsafe {
            SHEmptyRecycleBinW(
                std::ptr::null_mut(),
                std::ptr::null(),
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            )
        };
        hr >= 0
    }

    pub fn clear_clipboard() -> bool {
        // SAFETY: null owner window is allowed; every successful
        // OpenClipboard is paired with CloseClipboard.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            }
            let ok = EmptyClipboard() != 0;
            CloseClipboard();
            ok
        }
    }

    pub fn clipboard_sequence() -> u32 {
        // SAFETY: no arguments, no pointers.
        unsafe { GetClipboardSequenceNumber() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_safe_here() {
        // On Linux CI everything reports "unsupported"; on Windows the calls
        // must succeed for the test process itself.
        let me = std::process::id();
        let r = trim_working_sets(&[me]);
        assert_eq!(r.is_some(), cfg!(windows));
        if cfg!(windows) {
            assert_eq!(r.map(|r| r.trimmed), Some(1));
            assert!(quiet_time().is_some());
            assert!(clipboard_sequence().is_some());
        } else {
            assert_eq!(quiet_time(), None);
            assert_eq!(recycle_bin_size(), None);
            assert!(!empty_recycle_bin());
            assert!(!clear_clipboard());
            assert_eq!(clipboard_sequence(), None);
        }
    }
}

//! Change stamps for the verdict cache (audit A-01).
//!
//! A stamp must change whenever file content may have changed, and must not be
//! settable by an unprivileged user. `None` means "no trustworthy stamp": the
//! caller must not use the cache for that file.
//!
//! * **Unix**: `ctime` (set by the kernel on every data or inode change, not
//!   settable via `utimes`) + device + inode + mtime.
//! * **Windows**: volume serial + 128-bit NTFS/ReFS file ID + the file's last
//!   USN from the change journal (`FSCTL_READ_FILE_USN_DATA`). The USN advances
//!   on every write and cannot be set from user mode. Without an active journal
//!   (some removable or FAT volumes) there is no stamp, so no caching.

use std::fs::Metadata;
use std::path::Path;

/// Stamp for `path`, whose `lstat` metadata the caller already has.
pub fn path_stamp(path: &Path, meta: &Metadata) -> Option<String> {
    imp::path_stamp(path, meta)
}

#[cfg(unix)]
mod imp {
    use std::fs::Metadata;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    #[allow(clippy::unnecessary_wraps)] // signature shared with the Windows variant
    pub fn path_stamp(_path: &Path, m: &Metadata) -> Option<String> {
        Some(format!(
            "u:{}.{}:{}:{}:{}.{}",
            m.ctime(),
            m.ctime_nsec(),
            m.dev(),
            m.ino(),
            m.mtime(),
            m.mtime_nsec()
        ))
    }
}

#[cfg(windows)]
mod imp {
    use std::fs::{Metadata, OpenOptions};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandleEx, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    use windows_sys::Win32::System::Ioctl::FSCTL_READ_FILE_USN_DATA;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    fn file_id(h: HANDLE) -> Option<(u64, [u8; 16])> {
        // SAFETY: FILE_ID_INFO is plain data; all-zero is a valid value.
        let mut info: FILE_ID_INFO = unsafe { std::mem::zeroed() };
        let size = u32::try_from(std::mem::size_of::<FILE_ID_INFO>()).ok()?;
        // SAFETY: `h` is a valid open handle; `info` is a writable buffer of `size` bytes.
        let ok = unsafe {
            GetFileInformationByHandleEx(h, FileIdInfo, std::ptr::from_mut(&mut info).cast(), size)
        };
        (ok != 0).then_some((info.VolumeSerialNumber, info.FileId.Identifier))
    }

    /// The file's last USN, parsed from the `USN_RECORD_V2`/`V3` the call returns.
    fn last_usn(h: HANDLE) -> Option<i64> {
        let mut buf = [0u8; 1024];
        let mut returned = 0u32;
        let cap = u32::try_from(buf.len()).ok()?;
        // SAFETY: `h` is a valid handle; no input buffer; `buf` is writable for
        // `cap` bytes; `returned` is a valid out-parameter; synchronous call.
        let ok = unsafe {
            DeviceIoControl(
                h,
                FSCTL_READ_FILE_USN_DATA,
                std::ptr::null(),
                0,
                buf.as_mut_ptr().cast(),
                cap,
                &raw mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || returned < 8 {
            return None;
        }
        let major = u16::from_le_bytes([buf[4], buf[5]]);
        // V2: RecordLength(4) Major(2) Minor(2) FileRef(8) ParentRef(8) Usn(8)
        // V3: RecordLength(4) Major(2) Minor(2) FileRef(16) ParentRef(16) Usn(8)
        let off = match major {
            2 => 24,
            3 => 40,
            _ => return None,
        };
        let raw: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
        let usn = i64::from_le_bytes(raw);
        (usn > 0).then_some(usn)
    }

    pub fn path_stamp(path: &Path, meta: &Metadata) -> Option<String> {
        let f = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        let h = f.as_raw_handle() as HANDLE;
        let (vol, id) = file_id(h)?;
        let usn = last_usn(h)?;
        let id_hex = id.iter().fold(String::with_capacity(32), |mut acc, b| {
            use std::fmt::Write as _;
            let _ = write!(acc, "{b:02x}");
            acc
        });
        Some(format!(
            "w:{vol:x}:{id_hex}:{usn}:{}",
            meta.last_write_time()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn stamp(p: &Path) -> Option<String> {
        path_stamp(p, &std::fs::symlink_metadata(p).unwrap())
    }

    #[test]
    fn stamp_changes_on_write_even_with_restored_mtime() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f.bin");
        std::fs::write(&p, vec![b'A'; 68]).unwrap();
        let Some(before) = stamp(&p) else {
            eprintln!("no change journal on this volume; stamp unsupported (cache disabled) — ok");
            return;
        };
        assert_eq!(
            stamp(&p).as_deref(),
            Some(before.as_str()),
            "stable when unchanged"
        );
        let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.write_all(&[b'B'; 68]).unwrap();
        f.set_modified(mtime).unwrap();
        drop(f);
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), mtime);
        assert_ne!(
            stamp(&p),
            Some(before),
            "content change must change the stamp"
        );
    }
}

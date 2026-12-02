//! Race-free file access for a privileged scanner (audit P2-1).
//!
//! [`SecureFile::open`] opens `expected` (an absolute, canonical path) and
//! proves that the handle really refers to a regular file at that location:
//!
//! * **Windows**: opened with `FILE_FLAG_OPEN_REPARSE_POINT`, so a symlink or
//!   junction at the final component is opened as itself and rejected. The
//!   final path of the handle (`GetFinalPathNameByHandleW`) must equal
//!   `expected`, which catches junctions anywhere in the parent chain.
//!   Deletion goes through the same handle (`FileDispositionInfoEx` with
//!   POSIX semantics), so no later path lookup can be redirected.
//! * **Unix**: the parent directory is opened with `O_NOFOLLOW` and its real
//!   path (`/proc/self/fd/N`, or `F_GETPATH` on Apple) must equal the expected
//!   parent; the file is opened relative to that directory with `O_NOFOLLOW`.
//!   Deletion uses `unlinkat` on the pinned directory after checking that the
//!   name still refers to the same device/inode.
//!
//! [`Access::Read`] shares read, write and delete with other processes, so
//! scanning never blocks applications. [`Access::ReadDelete`] additionally
//! requests delete access, for quarantine.

use crate::{PlatformError, Result};
use std::fs::File;
use std::path::{Path, PathBuf};

/// Requested access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Read only (scan).
    Read,
    /// Read and delete (quarantine).
    ReadDelete,
}

/// A verified handle to a regular file at an expected location.
#[derive(Debug)]
pub struct SecureFile {
    file: File,
    path: PathBuf,
    #[cfg(unix)]
    dir: std::os::fd::OwnedFd,
    #[cfg(unix)]
    name: std::ffi::OsString,
    #[cfg(unix)]
    id: (u64, u64),
}

impl SecureFile {
    /// Open and verify. `expected` must be absolute and canonical (as produced
    /// by `std::fs::canonicalize`, without the `\\?\` prefix on Windows).
    ///
    /// # Errors
    /// [`PlatformError::Link`], [`PlatformError::Redirected`],
    /// [`PlatformError::NotRegular`] or I/O errors (including sharing violations).
    pub fn open(expected: &Path, access: Access) -> Result<Self> {
        imp::open(expected, access)
    }

    /// The open file (for reading; seek back to the start before reuse).
    pub fn file(&mut self) -> &mut File {
        &mut self.file
    }

    /// The verified path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Delete the file this handle refers to. Requires [`Access::ReadDelete`].
    ///
    /// # Errors
    /// [`PlatformError::Replaced`] if the name now refers to another file
    /// (Unix), or I/O errors.
    pub fn delete(self) -> Result<()> {
        imp::delete(self)
    }
}

/// Canonical location of `path` **without** following a link at the final
/// component: the parent is canonicalised, the file name is kept. A symlink
/// named `evil.exe` pointing at a system file therefore stays `.../evil.exe`
/// (and [`SecureFile::open`] then refuses it) instead of turning into the
/// system file's path.
///
/// # Errors
/// I/O errors canonicalising the parent.
pub fn canonical_location(path: &Path) -> std::io::Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    let (Some(parent), Some(name)) = (abs.parent(), abs.file_name()) else {
        return Ok(strip_verbatim(std::fs::canonicalize(&abs)?));
    };
    Ok(strip_verbatim(std::fs::canonicalize(parent)?).join(name))
}

/// Whether no component of `dir` (or any ancestor) is a symlink, junction or
/// other reparse point — checked per component, so harmless spelling
/// differences such as Windows 8.3 short names (`RUNNER~1`) or letter case are
/// not mistaken for redirection. Used before writing into a directory on
/// someone's behalf.
///
/// # Errors
/// I/O errors (e.g. a component does not exist).
pub fn is_unredirected_dir(dir: &Path) -> std::io::Result<bool> {
    let abs = std::path::absolute(dir)?;
    for p in abs.ancestors() {
        if p.parent().is_none() {
            break; // filesystem root / drive root
        }
        if is_link(&std::fs::symlink_metadata(p)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_link(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        m.file_type().is_symlink() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

fn strip_verbatim(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    p
}

/// Compare two paths the way the platform's filesystem does.
fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let norm = |p: &Path| {
            let s = p.to_string_lossy().replace('/', "\\");
            let s = s
                .strip_prefix(r"\\?\UNC\")
                .map_or_else(|| s.clone(), |r| format!(r"\\{r}"));
            let s = s
                .strip_prefix(r"\\?\")
                .unwrap_or(&s)
                .trim_end_matches('\\')
                .to_lowercase();
            s
        };
        norm(a) == norm(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

#[cfg(unix)]
mod imp {
    use super::{same_path, Access, PlatformError, Result, SecureFile};
    use rustix::fs::{AtFlags, FileType, Mode, OFlags};
    use std::fs::File;
    use std::path::{Path, PathBuf};

    fn real_dir_path(dir: &std::os::fd::OwnedFd) -> Result<PathBuf> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            use std::os::fd::AsRawFd;
            Ok(std::fs::read_link(format!(
                "/proc/self/fd/{}",
                dir.as_raw_fd()
            ))?)
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            use std::os::unix::ffi::OsStrExt;
            let p = rustix::fs::getpath(dir).map_err(std::io::Error::from)?;
            Ok(PathBuf::from(std::ffi::OsStr::from_bytes(p.as_bytes())))
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios"
        )))]
        {
            let _ = dir;
            Err(PlatformError::Io(std::io::Error::other(
                "no fd-to-path support on this OS",
            )))
        }
    }

    pub fn open(expected: &Path, _access: Access) -> Result<SecureFile> {
        let display = || expected.display().to_string();
        let (Some(parent), Some(name)) = (expected.parent(), expected.file_name()) else {
            return Err(PlatformError::NotRegular(display()));
        };
        let dir = rustix::fs::open(
            parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| {
            if e == rustix::io::Errno::LOOP {
                PlatformError::Link(parent.display().to_string())
            } else {
                PlatformError::Io(e.into())
            }
        })?;
        let real = real_dir_path(&dir)?;
        if !same_path(&real, parent) {
            return Err(PlatformError::Redirected {
                expected: parent.display().to_string(),
                actual: real.display().to_string(),
            });
        }
        // NONBLOCK so a FIFO planted under the expected name cannot hang us; regular
        // files ignore it.
        let fd = rustix::fs::openat(
            &dir,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|e| {
            if e == rustix::io::Errno::LOOP {
                PlatformError::Link(display())
            } else {
                PlatformError::Io(e.into())
            }
        })?;
        let st = rustix::fs::fstat(&fd).map_err(std::io::Error::from)?;
        if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
            return Err(PlatformError::NotRegular(display()));
        }
        #[allow(clippy::useless_conversion, clippy::unnecessary_cast)]
        let id = (st.st_dev as u64, st.st_ino as u64);
        Ok(SecureFile {
            file: File::from(fd),
            path: expected.to_path_buf(),
            dir,
            name: name.to_os_string(),
            id,
        })
    }

    #[allow(clippy::needless_pass_by_value)] // consumes the handle by design
    pub fn delete(f: SecureFile) -> Result<()> {
        let st = rustix::fs::statat(&f.dir, f.name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW)
            .map_err(std::io::Error::from)?;
        #[allow(clippy::useless_conversion, clippy::unnecessary_cast)]
        let now = (st.st_dev as u64, st.st_ino as u64);
        if now != f.id {
            return Err(PlatformError::Replaced(f.path.display().to_string()));
        }
        rustix::fs::unlinkat(&f.dir, f.name.as_os_str(), AtFlags::empty())
            .map_err(std::io::Error::from)?;
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use super::{same_path, Access, PlatformError, Result, SecureFile};
    use std::fs::OpenOptions;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{GENERIC_READ, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, FileDispositionInfoEx, GetFinalPathNameByHandleW,
        SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO,
        FILE_DISPOSITION_INFO_EX, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, VOLUME_NAME_DOS,
    };

    fn final_path(h: HANDLE) -> Result<PathBuf> {
        let mut buf = vec![0u16; 512];
        loop {
            let cap = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            // SAFETY: `h` is a valid open handle owned by the caller; `buf` is a
            // writable buffer of `cap` UTF-16 units.
            let n = unsafe {
                GetFinalPathNameByHandleW(
                    h,
                    buf.as_mut_ptr(),
                    cap,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            };
            if n == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            if (n as usize) < buf.len() {
                buf.truncate(n as usize);
                return Ok(PathBuf::from(String::from_utf16_lossy(&buf)));
            }
            buf.resize(n as usize + 1, 0);
        }
    }

    pub fn open(expected: &Path, access: Access) -> Result<SecureFile> {
        let display = || expected.display().to_string();
        let mut rights = GENERIC_READ;
        if access == Access::ReadDelete {
            rights |= DELETE;
        }
        let file = OpenOptions::new()
            .access_mode(rights)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(expected)?;
        let attrs = file.metadata()?.file_attributes();
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(PlatformError::Link(display()));
        }
        if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
            return Err(PlatformError::NotRegular(display()));
        }
        let actual = final_path(file.as_raw_handle() as HANDLE)?;
        if !same_path(&actual, expected) {
            return Err(PlatformError::Redirected {
                expected: display(),
                actual: actual.display().to_string(),
            });
        }
        Ok(SecureFile {
            file,
            path: expected.to_path_buf(),
        })
    }

    pub fn delete(f: SecureFile) -> Result<()> {
        let h = f.file.as_raw_handle() as HANDLE;
        let ex = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        };
        let size = u32::try_from(std::mem::size_of::<FILE_DISPOSITION_INFO_EX>()).unwrap_or(4);
        // SAFETY: `h` is the valid handle owned by `f`, opened with DELETE access;
        // `ex` is a properly initialised FILE_DISPOSITION_INFO_EX of `size` bytes.
        let ok = unsafe {
            SetFileInformationByHandle(
                h,
                FileDispositionInfoEx,
                std::ptr::from_ref(&ex).cast(),
                size,
            )
        };
        if ok == 0 {
            // Older Windows or non-NTFS volumes: classic delete-on-close.
            let classic = FILE_DISPOSITION_INFO { DeleteFile: 1 };
            let size = u32::try_from(std::mem::size_of::<FILE_DISPOSITION_INFO>()).unwrap_or(1);
            // SAFETY: as above, with a FILE_DISPOSITION_INFO of `size` bytes.
            let ok = unsafe {
                SetFileInformationByHandle(
                    h,
                    FileDispositionInfo,
                    std::ptr::from_ref(&classic).cast(),
                    size,
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        drop(f); // closing the last handle completes the delete
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn canon(p: &Path) -> PathBuf {
        let c = std::fs::canonicalize(p).unwrap();
        #[cfg(windows)]
        let c = PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\").to_string());
        c
    }

    #[test]
    fn opens_reads_and_deletes_regular_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.bin");
        std::fs::write(&p, b"hello").unwrap();
        let mut f = SecureFile::open(&canon(&p), Access::ReadDelete).unwrap();
        let mut s = String::new();
        f.file().read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello");
        f.delete().unwrap();
        assert!(!p.exists());
    }

    #[test]
    fn canonical_location_keeps_link_names() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(d.path());
        std::fs::write(root.join("t"), b"x").unwrap();
        assert_eq!(canonical_location(&root.join("t")).unwrap(), root.join("t"));
        assert!(is_unredirected_dir(&root).unwrap());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("t"), root.join("l")).unwrap();
            assert_eq!(canonical_location(&root.join("l")).unwrap(), root.join("l"));
            std::os::unix::fs::symlink(&root, root.join("dl")).unwrap();
            assert!(!is_unredirected_dir(&root.join("dl")).unwrap());
        }
    }

    #[test]
    fn missing_file_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(SecureFile::open(&canon(d.path()).join("nope"), Access::Read).is_err());
    }

    #[test]
    fn directory_is_not_regular() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        assert!(SecureFile::open(&canon(&d.path().join("sub")), Access::Read).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_and_redirected_parent() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let root = canon(d.path());
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("victim"), b"keep").unwrap();
        // Final component is a symlink.
        symlink(real.join("victim"), root.join("link")).unwrap();
        assert!(matches!(
            SecureFile::open(&root.join("link"), Access::ReadDelete),
            Err(PlatformError::Link(_))
        ));
        // Parent is a symlink to another directory: the "expected" path names a
        // directory that is not where the file really lives.
        symlink(&real, root.join("dirlink")).unwrap();
        assert!(
            SecureFile::open(&root.join("dirlink").join("victim"), Access::ReadDelete).is_err()
        );
        assert!(real.join("victim").exists());
    }

    #[cfg(unix)]
    #[test]
    fn delete_refuses_a_swapped_name() {
        let d = tempfile::tempdir().unwrap();
        let p = canon(d.path()).join("x");
        std::fs::write(&p, b"original").unwrap();
        let f = SecureFile::open(&p, Access::ReadDelete).unwrap();
        std::fs::remove_file(&p).unwrap();
        std::fs::write(&p, b"replacement").unwrap();
        assert!(matches!(f.delete(), Err(PlatformError::Replaced(_))));
        assert_eq!(std::fs::read(&p).unwrap(), b"replacement");
    }

    #[cfg(windows)]
    #[test]
    fn refuses_junctioned_parent() {
        let d = tempfile::tempdir().unwrap();
        let root = canon(d.path());
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("victim"), b"keep").unwrap();
        let st = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("junc"))
            .arg(&real)
            .status()
            .unwrap();
        assert!(st.success(), "mklink /J failed");
        let r = SecureFile::open(&root.join("junc").join("victim"), Access::ReadDelete);
        assert!(matches!(r, Err(PlatformError::Redirected { .. })), "{r:?}");
        assert!(real.join("victim").exists());
    }

    #[cfg(windows)]
    #[test]
    fn unredirected_dir_detects_junctions_but_not_short_names() {
        let d = tempfile::tempdir().unwrap();
        // %TEMP% on CI uses an 8.3 short name; that alone must not count as a redirect.
        assert!(is_unredirected_dir(d.path()).unwrap());
        let real = d.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let st = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(d.path().join("j"))
            .arg(&real)
            .status()
            .unwrap();
        assert!(st.success());
        assert!(!is_unredirected_dir(&d.path().join("j")).unwrap());
        std::fs::create_dir(real.join("sub")).unwrap();
        assert!(!is_unredirected_dir(&d.path().join("j").join("sub")).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn delete_while_another_reader_has_it_open() {
        let d = tempfile::tempdir().unwrap();
        let p = canon(d.path()).join("busy.bin");
        std::fs::write(&p, b"x").unwrap();
        let other = std::fs::File::open(&p).unwrap(); // default sharing allows delete
        let f = SecureFile::open(&p, Access::ReadDelete).unwrap();
        f.delete().unwrap();
        drop(other);
        assert!(!p.exists());
    }
}

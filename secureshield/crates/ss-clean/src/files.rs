//! Large-file and duplicate-file finders.
//!
//! Duplicates are found in three steps so most files are never read in
//! full: same size → same SHA-256 of the first 64 KiB → same full SHA-256.
//! Hard links to one file are not duplicates (Unix: same device + inode).

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// A file found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    /// Path.
    pub path: PathBuf,
    /// Size.
    pub bytes: u64,
    /// Modified (Unix seconds).
    pub modified: i64,
}

/// A set of identical files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DupGroup {
    /// SHA-256 (hex).
    pub hash: String,
    /// Size of each file.
    pub bytes: u64,
    /// The files, oldest first.
    pub files: Vec<Found>,
}

impl DupGroup {
    /// Space freed by keeping one copy.
    pub fn wasted(&self) -> u64 {
        self.bytes * (self.files.len() as u64).saturating_sub(1)
    }
}

/// Directory names skipped by the finders (caches, VCS, app internals).
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    ".cache",
    "AppData",
    "Library",
    "$Recycle.Bin",
    ".Trash",
    "Trash",
    "target",
];

fn files_under(roots: &[PathBuf], min: u64) -> impl Iterator<Item = (Found, (u64, u64))> + '_ {
    roots.iter().flat_map(move |root| {
        walkdir::WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || !(e.file_type().is_dir()
                        && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()))
            })
            .filter_map(Result::ok)
            .filter_map(move |e| {
                let m = e.metadata().ok()?;
                if !m.file_type().is_file() || m.len() < min {
                    return None;
                }
                #[cfg(unix)]
                let id = {
                    use std::os::unix::fs::MetadataExt;
                    (m.dev(), m.ino())
                };
                #[cfg(not(unix))]
                let id = (0, 0);
                Some((
                    Found {
                        path: e.path().to_path_buf(),
                        bytes: m.len(),
                        modified: crate::mtime(&m),
                    },
                    id,
                ))
            })
    })
}

/// The `top` largest files of at least `min` bytes under the roots.
pub fn large(roots: &[PathBuf], min: u64, top: usize) -> Vec<Found> {
    let mut v: Vec<Found> = files_under(roots, min).map(|(f, _)| f).collect();
    v.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    v.truncate(top);
    v
}

fn hash(path: &Path, limit: Option<u64>) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    let mut r: Box<dyn Read> = match limit {
        Some(n) => Box::new(f.take(n)),
        None => Box::new(f),
    };
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = r.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(hex::encode(h.finalize()))
}

/// Groups of identical files of at least `min` bytes, most wasted space first.
pub fn duplicates(roots: &[PathBuf], min: u64) -> Vec<DupGroup> {
    let mut by_size: HashMap<u64, Vec<Found>> = HashMap::new();
    let mut seen_ids = std::collections::HashSet::new();
    for (f, id) in files_under(roots, min.max(1)) {
        if id != (0, 0) && !seen_ids.insert(id) {
            continue; // another hard link to a file already listed
        }
        by_size.entry(f.bytes).or_default().push(f);
    }
    let mut groups = Vec::new();
    for (size, files) in by_size {
        if files.len() < 2 {
            continue;
        }
        let mut by_head: HashMap<String, Vec<Found>> = HashMap::new();
        for f in files {
            if let Some(h) = hash(&f.path, Some(64 * 1024)) {
                by_head.entry(h).or_default().push(f);
            }
        }
        for (_, cands) in by_head {
            if cands.len() < 2 {
                continue;
            }
            let mut by_full: HashMap<String, Vec<Found>> = HashMap::new();
            if size <= 64 * 1024 {
                // The head hash already covered the whole file.
                if let Some(h) = hash(&cands[0].path, None) {
                    by_full.insert(h, cands);
                }
            } else {
                for f in cands {
                    if let Some(h) = hash(&f.path, None) {
                        by_full.entry(h).or_default().push(f);
                    }
                }
            }
            for (h, mut fs) in by_full {
                if fs.len() >= 2 {
                    fs.sort_by(|a, b| {
                        a.modified
                            .cmp(&b.modified)
                            .then_with(|| a.path.cmp(&b.path))
                    });
                    groups.push(DupGroup {
                        hash: h,
                        bytes: size,
                        files: fs,
                    });
                }
            }
        }
    }
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then_with(|| a.hash.cmp(&b.hash))
    });
    groups
}

/// Delete all copies in a group except `keep`, after checking each one still
/// has the group's content. Returns bytes freed.
///
/// # Errors
/// `keep` is not in the group, a protected path, or I/O.
pub fn remove_copies(group: &DupGroup, keep: &Path) -> crate::Result<u64> {
    if !group.files.iter().any(|f| f.path == keep) {
        return Err(crate::Error::Refused(
            "the copy to keep is not in the group".into(),
        ));
    }
    if hash(keep, None).as_deref() != Some(group.hash.as_str()) {
        return Err(crate::Error::Refused(format!(
            "{} changed since the scan",
            keep.display()
        )));
    }
    let mut freed = 0;
    for f in &group.files {
        if f.path == keep {
            continue;
        }
        if crate::protected(&f.path) {
            return Err(crate::Error::Refused(f.path.display().to_string()));
        }
        let m = std::fs::symlink_metadata(&f.path)?;
        if !m.file_type().is_file() || hash(&f.path, None).as_deref() != Some(group.hash.as_str()) {
            continue; // changed or replaced since the scan: leave it
        }
        std::fs::remove_file(&f.path)?;
        freed += m.len();
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_large_files_and_skips_caches() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("node_modules")).unwrap();
        fs::write(d.path().join("big.iso"), vec![1u8; 5000]).unwrap();
        fs::write(d.path().join("mid.zip"), vec![1u8; 3000]).unwrap();
        fs::write(d.path().join("small.txt"), vec![1u8; 10]).unwrap();
        fs::write(d.path().join("node_modules/huge.bin"), vec![1u8; 9000]).unwrap();
        let v = large(&[d.path().to_path_buf()], 1000, 10);
        let names: Vec<_> = v
            .iter()
            .map(|f| f.path.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["big.iso", "mid.zip"]);
        assert_eq!(large(&[d.path().to_path_buf()], 1000, 1).len(), 1);
    }

    #[test]
    fn finds_and_removes_duplicates() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut big2 = big.clone();
        *big2.last_mut().unwrap() ^= 1; // same size and head, different tail
        fs::create_dir_all(p.join("a")).unwrap();
        fs::write(p.join("a/one.bin"), &big).unwrap();
        fs::write(p.join("two.bin"), &big).unwrap();
        fs::write(p.join("near.bin"), &big2).unwrap();
        fs::write(p.join("s1.txt"), b"same small content").unwrap();
        fs::write(p.join("s2.txt"), b"same small content").unwrap();
        fs::write(p.join("other.txt"), b"different content!").unwrap();
        #[cfg(unix)]
        fs::hard_link(p.join("two.bin"), p.join("hard.bin")).unwrap();

        let g = duplicates(&[p.to_path_buf()], 1);
        assert_eq!(g.len(), 2, "{g:#?}");
        assert_eq!(g[0].bytes, 200_000);
        assert_eq!(g[0].files.len(), 2, "near-duplicate and hard link excluded");
        assert_eq!(g[0].wasted(), 200_000);
        assert_eq!(g[1].files.len(), 2);

        let keep = g[0].files[0].path.clone();
        assert!(remove_copies(&g[0], Path::new("/not/in/group")).is_err());
        let freed = remove_copies(&g[0], &keep).unwrap();
        assert_eq!(freed, 200_000);
        assert!(keep.exists());
        assert_eq!(g[0].files.iter().filter(|f| f.path.exists()).count(), 1);
        assert!(p.join("near.bin").exists());

        // A copy changed after the scan is left alone.
        fs::write(&g[1].files[1].path, b"changed afterwards!").unwrap();
        assert_eq!(remove_copies(&g[1], &g[1].files[0].path).unwrap(), 0);
        assert!(g[1].files[1].path.exists());
    }
}

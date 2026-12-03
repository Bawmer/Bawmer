//! Does new content still look like the file type it claims to be?

use std::path::Path;

/// Analysis result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// Content looks encrypted / no longer matches its type.
    pub suspicious: bool,
    /// Shannon entropy of the first 64 KiB (bits per byte).
    pub entropy_milli: u32,
}

/// Shannon entropy in bits per byte.
pub fn entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0u64; 256];
    for &b in data {
        counts[usize::from(b)] += 1;
    }
    #[allow(clippy::cast_precision_loss)]
    let n = data.len() as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            #[allow(clippy::cast_precision_loss)]
            let p = c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

fn ext(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Expected leading bytes for common document/media types.
fn magic_ok(ext: &str, d: &[u8]) -> Option<bool> {
    let starts = |m: &[u8]| d.starts_with(m);
    Some(match ext {
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "zip" | "epub" => {
            starts(b"PK\x03\x04") || starts(b"PK\x05\x06")
        }
        "pdf" => d.windows(5).take(1024).any(|w| w == b"%PDF-"),
        "png" => starts(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => starts(&[0xFF, 0xD8, 0xFF]),
        "gif" => starts(b"GIF87a") || starts(b"GIF89a"),
        "doc" | "xls" | "ppt" | "msg" => starts(&[0xD0, 0xCF, 0x11, 0xE0]),
        "mp3" => starts(b"ID3") || (d.len() > 1 && d[0] == 0xFF && d[1] & 0xE0 == 0xE0),
        "mp4" | "mov" | "m4a" => d.get(4..8).is_some_and(|b| b == b"ftyp"),
        "7z" => starts(b"7z\xBC\xAF\x27\x1C"),
        "rar" => starts(b"Rar!"),
        _ => return None,
    })
}

/// Types whose content is normally low-entropy text.
const TEXTY: &[&str] = &[
    "txt", "csv", "md", "rtf", "html", "htm", "xml", "json", "log", "ini", "tex", "svg", "eml",
];

/// Analyse new content of `path`.
pub fn analyze(path: &Path, data: &[u8]) -> Verdict {
    let head = &data[..data.len().min(64 * 1024)];
    let h = entropy(head);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let entropy_milli = (h * 1000.0) as u32;
    if data.len() < 64 {
        return Verdict {
            suspicious: false,
            entropy_milli,
        };
    }
    let e = ext(path);
    let suspicious = match magic_ok(&e, data) {
        Some(ok) => !ok,
        None if TEXTY.contains(&e.as_str()) => h > 7.0,
        None => false,
    };
    Verdict {
        suspicious,
        entropy_milli,
    }
}

/// Known document/media extensions (a rename *away* from one of these to
/// something unknown is a ransomware trait: `report.docx` → `report.docx.lckd`).
const KNOWN: &[&str] = &[
    "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "pdf", "txt", "csv", "rtf",
    "md", "jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "heic", "mp3", "mp4", "mov", "wav",
    "m4a", "zip", "7z", "rar", "psd", "ai", "svg", "html", "xml", "json",
];

/// Whether `from` → `to` looks like ransomware renaming.
pub fn suspicious_rename(from: &Path, to: &Path) -> bool {
    let (fe, te) = (ext(from), ext(to));
    KNOWN.contains(&fe.as_str()) && !KNOWN.contains(&te.as_str()) && fe != te
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random(n: usize) -> Vec<u8> {
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x.to_le_bytes()[0]
            })
            .collect()
    }

    #[test]
    fn genuine_files_are_fine() {
        let mut docx = b"PK\x03\x04".to_vec();
        docx.extend(random(4000)); // compressed ZIP content is high-entropy and still fine
        assert!(!analyze(Path::new("a.docx"), &docx).suspicious);
        let pdf = [b"%PDF-1.7\n".as_slice(), &random(2000)].concat();
        assert!(!analyze(Path::new("a.pdf"), &pdf).suspicious);
        let txt = "Meeting notes: budget, roadmap, hiring.\n".repeat(50);
        assert!(!analyze(Path::new("notes.txt"), txt.as_bytes()).suspicious);
        assert!(
            !analyze(Path::new("unknown.bin"), &random(5000)).suspicious,
            "unknown types never flagged"
        );
    }

    #[test]
    fn encrypted_content_is_suspicious() {
        let enc = random(5000);
        for name in [
            "a.docx",
            "a.pdf",
            "photo.jpg",
            "img.png",
            "notes.txt",
            "data.csv",
            "old.doc",
        ] {
            assert!(analyze(Path::new(name), &enc).suspicious, "{name}");
        }
    }

    #[test]
    fn rename_heuristic() {
        assert!(suspicious_rename(
            Path::new("r.docx"),
            Path::new("r.docx.lckd")
        ));
        assert!(suspicious_rename(
            Path::new("p.jpg"),
            Path::new("p.jpg.encrypted")
        ));
        assert!(!suspicious_rename(Path::new("a.txt"), Path::new("b.txt")));
        assert!(
            !suspicious_rename(Path::new("draft.tmp"), Path::new("final.docx")),
            "save-as pattern"
        );
        assert!(!suspicious_rename(Path::new("a.docx"), Path::new("a.pdf")));
    }
}

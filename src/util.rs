//! Small helpers: sizes, durations, paths, wide strings.

use std::path::{Path, PathBuf};

/// NUL-terminated UTF-16 for the Windows API.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// `1.4 GB`, `812 KB`, `17 bytes`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return if bytes == 1 {
            "1 byte".to_string()
        } else {
            format!("{bytes} bytes")
        };
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// `3 s`, `4 min 05 s`, `2 h 13 min`.
pub fn human_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else {
        format!("{} h {:02} min", secs / 3600, (secs % 3600) / 60)
    }
}

/// `1 file` / `3 files`.
pub fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", group_digits(n))
    }
}

/// `1,234,567`
pub fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A path as people write it: without the `\\?\` prefix.
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{rest}")
    } else if let Some(rest) = s.strip_prefix("\\\\?\\") {
        rest.to_string()
    } else {
        s.into_owned()
    }
}

/// The same path with the `\\?\` prefix, so that paths longer than 260
/// characters and odd names (trailing dots, spaces) work in every API.
pub fn long_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if s.starts_with("\\\\?\\") || s.starts_with("\\\\.\\") {
        return p.to_path_buf();
    }
    let abs = full_path(p);
    let s = abs.to_string_lossy().replace('/', "\\");
    if let Some(rest) = s.strip_prefix("\\\\") {
        PathBuf::from(format!("\\\\?\\UNC\\{rest}"))
    } else {
        PathBuf::from(format!("\\\\?\\{s}"))
    }
}

/// The full form of a path. A path that is complete already is kept letter for
/// letter: Windows' own normalisation drops trailing dots and spaces, which
/// would turn `report.` into its neighbour `report`, a different file.
pub fn full_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if p.is_absolute() && !s.split(['\\', '/']).any(|part| part == "." || part == "..") {
        return p.to_path_buf();
    }
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Replaces a file in one step: the text goes to a neighbouring file first, so
/// a crash or a full disk cannot leave half a file behind.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut temp = path.as_os_str().to_os_string();
    temp.push(format!(".{}.tmp", std::process::id()));
    let temp = PathBuf::from(temp);
    let write = || {
        let mut f = std::fs::File::create(&temp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temp, path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// Lower-case, backslashes, no `\\?\`, no trailing separator (except `c:\`
/// becomes `c:`): the form used to compare paths.
pub fn norm(p: &Path) -> String {
    let mut s = display_path(p).replace('/', "\\").to_lowercase();
    while s.len() > 2 && s.ends_with('\\') {
        s.pop();
    }
    if s.len() == 3 && s.ends_with(":\\") {
        s.pop();
    }
    s
}

/// The drive letter of an absolute path, upper case.
pub fn drive_letter(p: &Path) -> Option<char> {
    let s = display_path(p);
    let mut chars = s.chars();
    let c = chars.next()?;
    (chars.next() == Some(':') && c.is_ascii_alphabetic()).then(|| c.to_ascii_uppercase())
}

/// Cuts the middle out of a long string: `C:\Users\…\file.txt`.
pub fn middle_elide(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max || max < 8 {
        return s.to_string();
    }
    let head = (max - 1) / 3;
    let tail = max - 1 - head;
    let start: String = s.chars().take(head).collect();
    let end: String = s.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// The absolute paths in a piece of pasted text, one per line, with or
/// without quotes (what Explorer's "Copy as path" produces). Anything that is
/// not a full path is ignored.
pub fn paths_from_text(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(|l| l.trim().trim_matches('"').trim())
        .filter(|l| {
            let b = l.as_bytes();
            l.len() < 32_000
                && ((b.len() >= 3
                    && b[0].is_ascii_alphabetic()
                    && b[1] == b':'
                    && (b[2] == b'\\' || b[2] == b'/'))
                    || l.starts_with("\\\\"))
        })
        .take(500)
        .map(PathBuf::from)
        .collect()
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_durations() {
        assert_eq!(human_size(0), "0 bytes");
        assert_eq!(human_size(1), "1 byte");
        assert_eq!(human_size(1023), "1023 bytes");
        assert_eq!(human_size(1024), "1.00 KB");
        assert_eq!(human_size(1536), "1.50 KB");
        assert_eq!(human_size(250 * 1024 * 1024), "250 MB");
        assert_eq!(human_size(2 * 1024 * 1024 * 1024 * 1024), "2.00 TB");
        assert_eq!(human_duration(5), "5 s");
        assert_eq!(human_duration(245), "4 min 05 s");
        assert_eq!(human_duration(7980), "2 h 13 min");
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(plural(1, "file", "files"), "1 file");
        assert_eq!(plural(1200, "file", "files"), "1,200 files");
    }

    #[test]
    fn pasted_text_gives_only_full_paths() {
        let text = "\"C:\\Temp\\a b.txt\"\r\nD:/x/y.pdf\n  E:\\folder  \nhello world\nrelative\\file.txt\n\\\\nas\\share\\f\nC:\n";
        let paths = paths_from_text(text);
        assert_eq!(
            paths,
            [
                PathBuf::from("C:\\Temp\\a b.txt"),
                PathBuf::from("D:/x/y.pdf"),
                PathBuf::from("E:\\folder"),
                PathBuf::from("\\\\nas\\share\\f"),
            ]
        );
        assert!(paths_from_text("just some words").is_empty());
        assert!(paths_from_text("").is_empty());
    }

    #[test]
    fn a_full_path_is_not_rewritten() {
        for odd in ["C:\\Data\\report.", "C:\\Data\\report ", "C:/Data/x"] {
            assert_eq!(full_path(Path::new(odd)), PathBuf::from(odd));
        }
        assert_eq!(
            full_path(Path::new("C:\\Data\\..\\x")),
            PathBuf::from("C:\\x")
        );
        assert!(full_path(Path::new("x.txt")).is_absolute());
    }

    #[test]
    fn path_forms() {
        let p = Path::new("C:\\Data\\Old\\");
        assert_eq!(norm(p), "c:\\data\\old");
        assert_eq!(norm(Path::new("C:\\")), "c:");
        assert_eq!(norm(Path::new("\\\\?\\C:\\Data")), "c:\\data");
        assert_eq!(
            long_path(Path::new("C:\\Data\\a.txt")),
            PathBuf::from("\\\\?\\C:\\Data\\a.txt")
        );
        assert_eq!(
            long_path(Path::new("\\\\server\\share\\a.txt")),
            PathBuf::from("\\\\?\\UNC\\server\\share\\a.txt")
        );
        assert_eq!(
            display_path(Path::new("\\\\?\\UNC\\server\\share\\a.txt")),
            "\\\\server\\share\\a.txt"
        );
        assert_eq!(drive_letter(Path::new("d:\\x")), Some('D'));
        assert_eq!(drive_letter(Path::new("\\\\server\\share")), None);
        assert_eq!(
            middle_elide("abcdefghijklmnopqrstuvwxyz", 10)
                .chars()
                .count(),
            10
        );
    }
}

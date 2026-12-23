//! The Recycle Bin: what is in it, so that it can be shredded instead of
//! merely emptied.
//!
//! Each drive keeps deleted files in `\$Recycle.Bin\<user SID>\`. A deleted
//! item is a pair: `$R<id>` holds the data (a file or a whole folder) and
//! `$I<id>` records the original path, size and deletion time.

use crate::drives::{Topology, VolumeKind};
use crate::util::long_path;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinItem {
    /// Where the item was before it was deleted.
    pub original: String,
    pub size: u64,
    /// `2026-01-31`, when known.
    pub deleted: String,
    pub is_folder: bool,
    /// The `$R…` item holding the data, when it exists.
    pub data: Option<PathBuf>,
    /// The `$I…` record, when it exists.
    pub info: Option<PathBuf>,
}

impl BinItem {
    pub fn name(&self) -> &str {
        self.original
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&self.original)
    }
    /// What tells this item apart from the others in the bin.
    pub fn key(&self) -> Option<&PathBuf> {
        self.info.as_ref().or(self.data.as_ref())
    }
    /// The real files to shred for this item.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.data.iter().chain(self.info.iter()).cloned().collect()
    }
}

/// Parses a `$I` record: `(original path, size, deletion time as FILETIME)`.
pub fn parse_info(bytes: &[u8]) -> Option<(String, u64, u64)> {
    if bytes.len() < 24 {
        return None;
    }
    let u64_at = |at: usize| {
        let mut b = [0u8; 8];
        b.copy_from_slice(&bytes[at..at + 8]);
        u64::from_le_bytes(b)
    };
    let version = u64_at(0);
    let size = u64_at(8);
    let time = u64_at(16);
    let name_bytes = match version {
        // Windows Vista to 8.1: a fixed 260-character field.
        1 => bytes.get(24..)?,
        // Windows 10 and 11: a length in characters, then the path.
        2 => {
            let len = u32::from_le_bytes(bytes.get(24..28)?.try_into().ok()?) as usize;
            let rest = bytes.get(28..)?;
            rest.get(..(len * 2).min(rest.len()))?
        }
        _ => return None,
    };
    let units: Vec<u16> = name_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|c| *c != 0)
        .collect();
    let name = String::from_utf16_lossy(&units);
    (!name.is_empty()).then_some((name, size, time))
}

/// A FILETIME (100 ns ticks since 1601) as `YYYY-MM-DD` (UTC).
pub fn filetime_date(ft: u64) -> String {
    const TO_UNIX: u64 = 11_644_473_600;
    let secs = ft / 10_000_000;
    if secs < TO_UNIX {
        return String::new();
    }
    let days = ((secs - TO_UNIX) / 86_400) as i64;
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn tree_size(path: &Path, depth: u32) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(long_path(path)) else {
        return 0;
    };
    if m.file_type().is_symlink() || depth > 64 {
        0
    } else if m.is_dir() {
        std::fs::read_dir(long_path(path))
            .map(|rd| rd.flatten().map(|e| tree_size(&e.path(), depth + 1)).sum())
            .unwrap_or(0)
    } else {
        m.len()
    }
}

/// Lists the deleted items in one user's bin folder on one drive.
pub fn list_bin_dir(dir: &Path) -> Vec<BinItem> {
    let Ok(rd) = std::fs::read_dir(long_path(dir)) else {
        return Vec::new();
    };
    let mut infos = std::collections::BTreeMap::new();
    let mut datas = std::collections::BTreeMap::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let upper = name.to_uppercase();
        if let Some(id) = upper.strip_prefix("$I") {
            infos.insert(id.to_string(), e.path());
        } else if let Some(id) = upper.strip_prefix("$R") {
            datas.insert(id.to_string(), e.path());
        }
    }
    let mut items = Vec::new();
    for (id, info) in &infos {
        let parsed = std::fs::read(long_path(info))
            .ok()
            .and_then(|b| parse_info(&b));
        let data = datas.remove(id);
        let is_folder = data
            .as_ref()
            .map(|d| {
                std::fs::symlink_metadata(long_path(d))
                    .map(|m| m.is_dir())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        let (original, size, time) = parsed.unwrap_or_else(|| ("(unreadable record)".into(), 0, 0));
        items.push(BinItem {
            original,
            size: if size == 0 {
                data.as_ref().map(|d| tree_size(d, 0)).unwrap_or(0)
            } else {
                size
            },
            deleted: filetime_date(time),
            is_folder,
            data,
            info: Some(info.clone()),
        });
    }
    // Data without a record still has to go.
    for (_, data) in datas {
        let is_folder = std::fs::symlink_metadata(long_path(&data))
            .map(|m| m.is_dir())
            .unwrap_or(false);
        items.push(BinItem {
            original: format!(
                "(name unknown) {}",
                data.file_name().unwrap_or_default().to_string_lossy()
            ),
            size: tree_size(&data, 0),
            deleted: String::new(),
            is_folder,
            data: Some(data),
            info: None,
        });
    }
    items.sort_by_key(|a| a.original.to_lowercase());
    items
}

/// The current user's bin folder on every local drive.
pub fn user_bin_dirs(topo: &Topology) -> Vec<PathBuf> {
    let Some(sid) = crate::sys::current_user_sid() else {
        return Vec::new();
    };
    topo.volumes
        .iter()
        .filter(|v| matches!(v.kind, VolumeKind::Fixed | VolumeKind::Removable))
        .map(|v| PathBuf::from(format!("{}:\\$Recycle.Bin\\{sid}", v.letter)))
        .filter(|p| p.is_dir())
        .collect()
}

/// Everything in the current user's Recycle Bin, on all drives.
pub fn list(topo: &Topology) -> Vec<BinItem> {
    user_bin_dirs(topo)
        .iter()
        .flat_map(|d| list_bin_dir(d))
        .collect()
}

/// Tells Explorer the bin changed, so its icon shows "empty" again.
pub fn refresh_icon() {
    if !crate::core::is_demo() {
        use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) }
    }
}

/// Builds a `$I` record the way Windows 10/11 writes it (for tests and the self-test).
pub fn make_info(original: &str, size: u64, filetime: u64) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&2u64.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&filetime.to_le_bytes());
    let units: Vec<u16> = original.encode_utf16().chain(std::iter::once(0)).collect();
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2024-03-15 00:00:00 UTC
    const FT: u64 = (1_710_460_800 + 11_644_473_600) * 10_000_000;

    #[test]
    fn info_records_are_parsed() {
        let rec = make_info("C:\\Users\\Robin\\Desktop\\old plan.docx", 48_211, FT);
        let (name, size, time) = parse_info(&rec).unwrap();
        assert_eq!(name, "C:\\Users\\Robin\\Desktop\\old plan.docx");
        assert_eq!((size, time), (48_211, FT));
        assert_eq!(filetime_date(time), "2024-03-15");
        // The older fixed-width layout.
        let mut v1 = Vec::new();
        v1.extend_from_slice(&1u64.to_le_bytes());
        v1.extend_from_slice(&7u64.to_le_bytes());
        v1.extend_from_slice(&FT.to_le_bytes());
        let mut field = vec![0u8; 520];
        for (i, u) in "D:\\a.txt".encode_utf16().enumerate() {
            field[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        v1.extend_from_slice(&field);
        assert_eq!(parse_info(&v1).unwrap().0, "D:\\a.txt");
        assert!(parse_info(b"short").is_none());
        assert!(parse_info(&[9u8; 64]).is_none());
        assert_eq!(filetime_date(0), "");
        assert_eq!(
            filetime_date((951_782_400 + 11_644_473_600) * 10_000_000),
            "2000-02-29"
        );
    }

    #[test]
    fn a_bin_folder_is_listed_with_original_names() {
        let dir = std::env::temp_dir().join(format!("shredforge-bin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("$RAAAAAA.txt"), vec![7u8; 1234]).unwrap();
        std::fs::write(
            dir.join("$IAAAAAA.txt"),
            make_info("E:\\Notes\\draft.txt", 1234, FT),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("$RBBBBBB").join("inner")).unwrap();
        std::fs::write(
            dir.join("$RBBBBBB").join("inner").join("x.bin"),
            vec![1u8; 500],
        )
        .unwrap();
        std::fs::write(dir.join("$IBBBBBB"), make_info("E:\\Old Project", 0, FT)).unwrap();
        std::fs::write(dir.join("$RCCCCCC.dat"), vec![1u8; 77]).unwrap();
        std::fs::write(dir.join("desktop.ini"), b"[.ShellClassInfo]").unwrap();

        let items = list_bin_dir(&dir);
        assert_eq!(items.len(), 3);
        let draft = items.iter().find(|i| i.name() == "draft.txt").unwrap();
        assert_eq!(
            (draft.size, draft.is_folder, draft.deleted.as_str()),
            (1234, false, "2024-03-15")
        );
        assert_eq!(draft.paths().len(), 2);
        let project = items.iter().find(|i| i.name() == "Old Project").unwrap();
        assert!(project.is_folder);
        assert_eq!(project.size, 500, "measured when the record has no size");
        let orphan = items
            .iter()
            .find(|i| i.original.starts_with("(name unknown)"))
            .unwrap();
        assert_eq!((orphan.size, orphan.paths().len()), (77, 1));
        // desktop.ini is not an item and is never offered for shredding.
        assert!(items
            .iter()
            .all(|i| i.paths().iter().all(|p| !p.ends_with("desktop.ini"))));
        assert!(list_bin_dir(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

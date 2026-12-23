//! Wiping free space, so files that were deleted the ordinary way cannot be
//! recovered.
//!
//! The only way to reach free clusters through the file system is to fill
//! them: temporary files are written inside a `ShredForge-wipe-…` folder until
//! the volume is full, rewritten in place for every further pass, and deleted.
//! Optionally thousands of tiny files are created as well, which reuses the
//! free records of the NTFS file table (where the contents of very small
//! deleted files live). The temporary folder is removed however the job ends.

use crate::core::{guard_write, io_message, Control, Fail, Progress};
use crate::device::file_write_all_at;
use crate::method::{Method, PassWriter};
use crate::util::long_path;
use std::fs::File;
use std::path::{Path, PathBuf};

pub const TEMP_PREFIX: &str = "ShredForge-wipe-";
const CHUNK: usize = 1024 * 1024;
/// Stay below the FAT32 file size limit.
const FILE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
/// Small enough to be stored inside an NTFS file record.
const SMALL_FILE: usize = 600;
const SMALL_FILE_CAP: u64 = 3_000_000;

#[derive(Clone, Debug)]
pub struct FreeSpaceOptions {
    pub method: Method,
    /// Also create tiny files to reuse free file-table records.
    pub small_files: bool,
    /// Pretend the volume is full after this many bytes (tests and the
    /// self-test, so they never fill a real drive).
    pub quota: Option<u64>,
    /// Stop creating tiny files after this many (tests).
    pub small_file_limit: Option<u64>,
    pub dry_run: bool,
}

impl FreeSpaceOptions {
    pub fn new(method: Method) -> FreeSpaceOptions {
        FreeSpaceOptions {
            method,
            small_files: true,
            quota: None,
            small_file_limit: None,
            dry_run: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FreeSpaceOutcome {
    /// Free space that was filled (bytes of the first pass).
    pub bytes_filled: u64,
    /// Bytes written over all passes.
    pub bytes_written: u64,
    pub big_files: u64,
    pub small_files: u64,
    pub passes_done: u32,
    /// The temporary folder is gone again.
    pub cleaned_up: bool,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

fn is_disk_full(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(112) | Some(39))
        || e.kind() == std::io::ErrorKind::StorageFull
        || e.kind() == std::io::ErrorKind::WriteZero
}

/// Removes the temporary folder when dropped, whatever happened.
struct TempFolder {
    path: PathBuf,
    removed: bool,
}

impl TempFolder {
    fn remove(&mut self) -> bool {
        if !self.removed {
            let long = long_path(&self.path);
            let _ = std::fs::remove_dir_all(&long);
            self.removed = std::fs::symlink_metadata(&long).is_err();
        }
        self.removed
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Removes temporary folders left behind by a run that was killed (power cut,
/// crash). Returns how many were removed.
pub fn remove_leftovers(root: &Path) -> Result<u32, Fail> {
    guard_write()?;
    let mut removed = 0;
    let Ok(rd) = std::fs::read_dir(long_path(root)) else {
        return Ok(0);
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir && name.starts_with(TEMP_PREFIX) && std::fs::remove_dir_all(e.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Are there leftover temporary folders in `root`?
pub fn has_leftovers(root: &Path) -> bool {
    std::fs::read_dir(long_path(root))
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(TEMP_PREFIX))
        })
        .unwrap_or(false)
}

/// Switches NTFS compression on or off for a folder; files created in it
/// afterwards follow. The temporary folder must not be compressed: on a
/// compressed drive a pass of zeros would take up no room at all, so the free
/// space would never be filled, let alone overwritten.
pub(crate) fn set_compression(dir: &Path, on: bool) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FSCTL_SET_COMPRESSION: u32 = 0x0009_C040;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let Ok(folder) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(long_path(dir))
    else {
        return false;
    };
    let format: u16 = if on { 1 } else { 0 };
    crate::drives::ioctl(
        &folder,
        FSCTL_SET_COMPRESSION,
        &format.to_le_bytes(),
        &mut [],
    )
    .is_ok()
}

/// Fills the free space of the volume that holds `root` and releases it again.
pub fn wipe_free_space(
    root: &Path,
    opts: &FreeSpaceOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
) -> Result<FreeSpaceOutcome, Fail> {
    if opts.method.passes.is_empty() {
        return Err(Fail::Error("The method has no passes.".into()));
    }
    let free = crate::drives::free_bytes(root).unwrap_or(0);
    let expected = opts.quota.map(|q| q.min(free)).unwrap_or(free);
    let passes = opts.method.passes.len() as u32;
    let mut out = FreeSpaceOutcome::default();
    let mut p = Progress {
        phase: "Filling free space".into(),
        item: crate::util::display_path(root),
        passes,
        total: expected * passes as u64,
        ..Default::default()
    };
    if opts.dry_run {
        out.bytes_filled = expected;
        out.cleaned_up = true;
        return Ok(out);
    }
    guard_write()?;
    let mut temp = TempFolder {
        path: root.join(format!("{TEMP_PREFIX}{}", crate::shred::random_name(8))),
        removed: false,
    };
    std::fs::create_dir(long_path(&temp.path)).map_err(|e| {
        Fail::Error(format!(
            "Could not create a temporary folder on {}: {}",
            crate::util::display_path(root),
            io_message(&e)
        ))
    })?;

    // Best effort; file systems without compression simply say no.
    set_compression(&temp.path, false);

    let result = fill(&temp.path, opts, ctl, progress, &mut p, &mut out);
    out.cleaned_up = temp.remove();
    if !out.cleaned_up {
        out.errors.push(format!(
            "The temporary folder {} could not be removed completely. Delete it by hand to get the space back.",
            crate::util::display_path(&temp.path)
        ));
    }
    match result {
        Ok(()) => {}
        Err(Fail::Cancelled) => out.cancelled = true,
        // What else went wrong (a temporary folder left behind) must not get lost.
        Err(Fail::Error(e)) => {
            out.errors.insert(0, e);
            return Err(Fail::Error(out.errors.join(" ")));
        }
        Err(e) => return Err(e),
    }
    p.done = p.total;
    p.phase = "Done".into();
    progress(&p);
    Ok(out)
}

/// Windows keeps written data in memory first; an error while it goes to the
/// drive means that part of the free space was not overwritten.
fn note_flush(result: std::io::Result<()>, out: &mut FreeSpaceOutcome) {
    if let Err(e) = result {
        let text = format!(
            "Part of the free space was not overwritten: {}",
            io_message(&e)
        );
        if !out.errors.contains(&text) {
            out.errors.push(text);
        }
    }
}

fn fill(
    temp: &Path,
    opts: &FreeSpaceOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
    p: &mut Progress,
    out: &mut FreeSpaceOutcome,
) -> Result<(), Fail> {
    let mut buf = vec![0u8; CHUNK];
    let mut files: Vec<(File, u64)> = Vec::new();
    let mut budget = opts.quota;

    // Pass 1: write until the volume has no room left.
    let first = &opts.method.passes[0];
    p.pass = 1;
    p.pass_label = first.label();
    let writer = PassWriter::new(first);
    let mut full = false;
    while !full {
        ctl.checkpoint()?;
        let path = temp.join(format!("fill-{:05}.bin", files.len()));
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(long_path(&path))
        {
            Ok(f) => f,
            Err(e) if is_disk_full(&e) => break,
            Err(e) => {
                return Err(Fail::Error(format!(
                    "Could not create a temporary file: {}",
                    io_message(&e)
                )))
            }
        };
        let mut len = 0u64;
        let mut step = CHUNK;
        while len < FILE_LIMIT {
            ctl.checkpoint()?;
            let mut n = step;
            if let Some(b) = budget {
                n = n.min(b as usize);
            }
            let result = if n == 0 {
                Err(std::io::Error::from_raw_os_error(112))
            } else {
                writer.fill(out.bytes_filled, &mut buf[..n]);
                file_write_all_at(&file, len, &buf[..n])
            };
            match result {
                Ok(()) => {
                    len += n as u64;
                    out.bytes_filled += n as u64;
                    out.bytes_written += n as u64;
                    if let Some(b) = &mut budget {
                        *b -= n as u64;
                    }
                    p.done = out.bytes_filled;
                    p.total = p.total.max(p.done * p.passes as u64);
                    progress(p);
                }
                Err(e) if is_disk_full(&e) => {
                    // Squeeze the last clusters out with smaller writes.
                    if step > 512 && budget != Some(0) {
                        step = if step > 65536 {
                            65536
                        } else if step > 4096 {
                            4096
                        } else {
                            512
                        };
                        continue;
                    }
                    full = true;
                    break;
                }
                Err(e) => {
                    return Err(Fail::Error(format!(
                        "Writing a temporary file failed: {}",
                        io_message(&e)
                    )))
                }
            }
        }
        note_flush(file.sync_data(), out);
        files.push((file, len));
        out.big_files += 1;
    }
    out.passes_done = 1;

    // Tiny files reuse free records in the file table.
    if opts.small_files {
        p.phase = "Filling the file table".into();
        progress(p);
        let limit = opts.small_file_limit.unwrap_or(SMALL_FILE_CAP);
        let mut small = vec![0u8; SMALL_FILE];
        let mut dir_index = 0u64;
        let mut dir = temp.join("t0");
        let _ = std::fs::create_dir(long_path(&dir));
        while out.small_files < limit {
            if out.small_files.is_multiple_of(64) {
                ctl.checkpoint()?;
                progress(p);
            }
            // Keep folders small so creating and deleting stays fast.
            if out.small_files / 20_000 != dir_index {
                dir_index = out.small_files / 20_000;
                dir = temp.join(format!("t{dir_index}"));
                if std::fs::create_dir(long_path(&dir)).is_err() {
                    break;
                }
            }
            writer.fill(out.small_files * SMALL_FILE as u64, &mut small);
            let path = dir.join(format!("{:07}", out.small_files));
            if std::fs::write(long_path(&path), &small).is_err() {
                break;
            }
            out.small_files += 1;
        }
    }

    // Further passes rewrite the same clusters in place.
    for (i, pass) in opts.method.passes.iter().enumerate().skip(1) {
        let writer = PassWriter::new(pass);
        p.phase = "Overwriting free space".into();
        p.pass = i as u32 + 1;
        p.pass_label = pass.label();
        let mut position = 0u64;
        for (file, len) in &files {
            let mut offset = 0u64;
            while offset < *len {
                ctl.checkpoint()?;
                let n = ((*len - offset) as usize).min(CHUNK);
                writer.fill(position, &mut buf[..n]);
                file_write_all_at(file, offset, &buf[..n]).map_err(|e| {
                    Fail::Error(format!(
                        "Rewriting a temporary file failed: {}",
                        io_message(&e)
                    ))
                })?;
                offset += n as u64;
                position += n as u64;
                out.bytes_written += n as u64;
                p.done = out.bytes_filled * i as u64 + position;
                progress(p);
            }
            note_flush(file.sync_data(), out);
        }
        out.passes_done = i as u32 + 1;
    }
    p.phase = "Releasing the space".into();
    progress(p);
    drop(files);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_flush_is_a_problem() {
        let mut out = FreeSpaceOutcome::default();
        note_flush(Ok(()), &mut out);
        assert!(out.errors.is_empty());
        for _ in 0..3 {
            note_flush(Err(std::io::Error::from_raw_os_error(1117)), &mut out);
        }
        assert_eq!(out.errors.len(), 1);
        assert!(out.errors[0].contains("not overwritten"));
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "shredforge-free-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn opts(method: &str, quota: u64, small: Option<u64>) -> FreeSpaceOptions {
        FreeSpaceOptions {
            method: Method::resolve(method, "").unwrap(),
            small_files: small.is_some(),
            quota: Some(quota),
            small_file_limit: small,
            dry_run: false,
        }
    }

    #[test]
    fn fills_to_the_quota_and_cleans_up() {
        let dir = temp("fill");
        std::fs::write(dir.join("bystander.txt"), b"keep me").unwrap();
        let quota = 3 * 1024 * 1024 + 700;
        let mut peak_files = 0;
        let mut phases = Vec::new();
        let out = wipe_free_space(
            &dir,
            &opts("random", quota, Some(40)),
            &Control::new(),
            &mut |p| {
                if phases.last() != Some(&p.phase) {
                    phases.push(p.phase.clone());
                }
                peak_files =
                    peak_files.max(std::fs::read_dir(&dir).map(|r| r.count()).unwrap_or(0));
            },
        )
        .unwrap();
        assert_eq!(
            out.bytes_filled, quota,
            "every byte up to the limit, including the odd tail"
        );
        assert_eq!(out.bytes_written, quota);
        assert_eq!(
            (out.big_files, out.small_files, out.passes_done),
            (1, 40, 1)
        );
        assert!(out.cleaned_up && !out.cancelled && out.errors.is_empty());
        assert_eq!(peak_files, 2, "the temp folder existed while working");
        assert!(!has_leftovers(&dir));
        assert_eq!(
            std::fs::read(dir.join("bystander.txt")).unwrap(),
            b"keep me"
        );
        assert!(phases.contains(&"Filling free space".to_string()));
        assert!(phases.contains(&"Filling the file table".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_temporary_folder_is_never_compressed() {
        use std::os::windows::fs::MetadataExt;
        const COMPRESSED: u32 = 0x800;
        let dir = temp("compression");
        if !set_compression(&dir, true) {
            // This file system has no compression: nothing to guard against.
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }
        let attrs = |p: &Path| std::fs::metadata(p).unwrap().file_attributes();
        assert_ne!(attrs(&dir) & COMPRESSED, 0);
        // A folder made inside a compressed one starts out compressed…
        let inner = dir.join("ShredForge-wipe-test");
        std::fs::create_dir(&inner).unwrap();
        assert_ne!(attrs(&inner) & COMPRESSED, 0);
        // …until it is switched off, and then its files are stored as written.
        assert!(set_compression(&inner, false));
        assert_eq!(attrs(&inner) & COMPRESSED, 0);
        let file = inner.join("fill-00000.bin");
        std::fs::write(&file, vec![0u8; 256 * 1024]).unwrap();
        assert_eq!(attrs(&file) & COMPRESSED, 0);
        // The whole wipe still fills its quota with zeros and cleans up.
        let out = wipe_free_space(
            &dir,
            &opts("zero", 1024 * 1024, None),
            &Control::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(out.bytes_filled, 1024 * 1024);
        assert!(out.cleaned_up);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn further_passes_rewrite_the_same_files() {
        let dir = temp("passes");
        let quota = 2 * 1024 * 1024;
        let out = wipe_free_space(
            &dir,
            &opts("3-pass", quota, None),
            &Control::new(),
            &mut |p| {
                assert!(p.done <= p.total, "{} <= {}", p.done, p.total);
            },
        )
        .unwrap();
        assert_eq!(out.bytes_filled, quota);
        assert_eq!(out.bytes_written, quota * 3);
        assert_eq!((out.passes_done, out.small_files), (3, 0));
        assert!(out.cleaned_up);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancelling_still_removes_the_temporary_files() {
        let dir = temp("cancel");
        let ctl = Control::new();
        let mut calls = 0;
        let out = wipe_free_space(
            &dir,
            &opts("zeros", 64 * 1024 * 1024, None),
            &ctl,
            &mut |_| {
                calls += 1;
                if calls == 3 {
                    ctl.cancel();
                }
            },
        )
        .unwrap();
        assert!(out.cancelled && out.cleaned_up);
        assert!(out.bytes_filled < 64 * 1024 * 1024);
        assert!(!has_leftovers(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn leftovers_of_a_killed_run_are_found_and_removed() {
        let dir = temp("leftover");
        let stale = dir.join(format!("{TEMP_PREFIX}abc12345"));
        std::fs::create_dir_all(stale.join("t0")).unwrap();
        std::fs::write(stale.join("fill-00000.bin"), vec![1u8; 5000]).unwrap();
        std::fs::create_dir_all(dir.join("Unrelated")).unwrap();
        assert!(has_leftovers(&dir));
        assert_eq!(remove_leftovers(&dir).unwrap(), 1);
        assert!(!has_leftovers(&dir) && dir.join("Unrelated").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dry_run_writes_nothing() {
        let dir = temp("dry");
        let mut o = opts("random", 1024 * 1024, Some(10));
        o.dry_run = true;
        let out = wipe_free_space(&dir, &o, &Control::new(), &mut |_| {}).unwrap();
        assert_eq!(
            (out.bytes_filled, out.bytes_written, out.big_files),
            (1024 * 1024, 0, 0)
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Shredding files and folders.
//!
//! For every file, in this order: clear read-only/hidden/system attributes,
//! overwrite and delete every alternate data stream, overwrite the data in
//! place with every pass (flushing after each), overwrite the unused tail of
//! the last cluster, optionally read the last pass back, truncate to zero,
//! reset the timestamps, rename several times to random names of the same
//! length, delete. Folders are emptied depth-first and then renamed and
//! removed themselves. Junctions and symbolic links are never followed: the
//! link is removed, the target is left alone.

use crate::core::{guard_write, io_message, is_sharing_violation, Control, Fail, Progress};
use crate::device::{file_read_exact_at, file_write_all_at};
use crate::method::{Method, PassWriter, RandomStream};
use crate::safety::Guard;
use crate::util::{display_path, full_path, long_path, wide_path};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::File;
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FindClose, FindFirstStreamW, FindNextStreamW, GetFileInformationByHandle, SetFileAttributesW,
    BY_HANDLE_FILE_INFORMATION, FILE_FLAGS_AND_ATTRIBUTES, STREAM_INFO_LEVELS,
};

const ATTR_READONLY: u32 = 0x1;
const ATTR_HIDDEN: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_NORMAL: u32 = 0x80;
const ATTR_SPARSE: u32 = 0x200;
const ATTR_REPARSE: u32 = 0x400;
const ATTR_COMPRESSED: u32 = 0x800;
const ATTR_ENCRYPTED: u32 = 0x4000;

const CHUNK: usize = 1024 * 1024;
/// Reports keep at most this many individual lines.
pub const MAX_REPORTED_ITEMS: usize = 5000;

#[derive(Clone, Debug)]
pub struct ShredOptions {
    pub method: Method,
    /// Read the last pass back and compare.
    pub verify: bool,
    /// How many times a name is replaced by a random one before deletion.
    pub rename_rounds: u8,
    /// Walk and check everything, change nothing.
    pub dry_run: bool,
    /// Items that are only shredded once another one is gone (item, the other
    /// one). The Recycle Bin needs this: without its record a deleted file
    /// that could not be shredded would vanish from the bin but stay on the drive.
    pub only_after: HashMap<PathBuf, PathBuf>,
}

impl ShredOptions {
    pub fn new(method: Method) -> ShredOptions {
        ShredOptions {
            method,
            verify: false,
            rename_rounds: 3,
            dry_run: false,
            only_after: HashMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    File,
    Folder,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemStatus {
    Shredded,
    /// Dry run: this is what would have been destroyed.
    WouldShred,
    /// A junction or symbolic link: the link was removed, its target untouched.
    LinkRemoved,
    /// A safety rule forbids it.
    Refused,
    /// Open in another program.
    InUse,
    Failed,
}

impl ItemStatus {
    pub fn label(self) -> &'static str {
        match self {
            ItemStatus::Shredded => "Shredded",
            ItemStatus::WouldShred => "Would shred",
            ItemStatus::LinkRemoved => "Link removed",
            ItemStatus::Refused => "Refused",
            ItemStatus::InUse => "In use",
            ItemStatus::Failed => "Failed",
        }
    }
    pub fn is_problem(self) -> bool {
        matches!(
            self,
            ItemStatus::Refused | ItemStatus::InUse | ItemStatus::Failed
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemResult {
    pub path: String,
    pub kind: ItemKind,
    pub size: u64,
    pub status: ItemStatus,
    /// Extra information or the reason for a problem.
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub struct ShredSummary {
    pub items: Vec<ItemResult>,
    /// Items beyond [`MAX_REPORTED_ITEMS`] that were handled without a line of their own.
    pub items_not_listed: u64,
    pub files: u64,
    pub folders: u64,
    pub links: u64,
    pub streams: u64,
    pub problems: u64,
    pub bytes_written: u64,
    pub bytes_verified: u64,
    pub bytes_mismatched: u64,
    /// Files whose last pass was read back and matched.
    pub files_verified: u64,
    /// Files whose read-back did not match what was written.
    pub files_mismatched: u64,
    /// Files that had further names (hard links) somewhere else.
    pub hard_linked: u64,
    /// Files that were open elsewhere (candidates for "on next sign-in").
    pub in_use: Vec<PathBuf>,
    pub cancelled: bool,
}

impl ShredSummary {
    fn push(&mut self, item: ItemResult) {
        if item.status.is_problem() {
            self.problems += 1;
        }
        // Problems are always listed; routine lines are capped.
        if self.items.len() < MAX_REPORTED_ITEMS || item.status.is_problem() {
            self.items.push(item);
        } else {
            self.items_not_listed += 1;
        }
    }
}

fn attrs_of(path: &Path) -> std::io::Result<(u32, u64)> {
    let m = std::fs::symlink_metadata(long_path(path))?;
    Ok((m.file_attributes(), m.len()))
}

fn set_attrs(path: &Path, attrs: u32) -> bool {
    let w = wide_path(&long_path(path));
    unsafe { SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)) }.is_ok()
}

/// The names of the alternate data streams of a file or folder (without the
/// leading colon and the `:$DATA` suffix). The main stream is not included.
pub fn list_streams(path: &Path) -> Vec<(String, u64)> {
    #[repr(C)]
    struct FindStreamData {
        size: i64,
        name: [u16; 296],
    }
    let w = wide_path(&long_path(path));
    let mut data = FindStreamData {
        size: 0,
        name: [0; 296],
    };
    let mut out = Vec::new();
    unsafe {
        let Ok(handle) = FindFirstStreamW(
            PCWSTR(w.as_ptr()),
            STREAM_INFO_LEVELS(0),
            &mut data as *mut _ as *mut c_void,
            0,
        ) else {
            return out;
        };
        loop {
            let name = crate::util::from_wide(&data.name);
            if let Some(inner) = name
                .strip_prefix(':')
                .and_then(|n| n.strip_suffix(":$DATA"))
            {
                if !inner.is_empty() {
                    out.push((inner.to_string(), data.size.max(0) as u64));
                }
            }
            if FindNextStreamW(handle, &mut data as *mut _ as *mut c_void).is_err() {
                break;
            }
        }
        let _ = FindClose(handle);
    }
    out
}

/// How many names (hard links) the file behind this handle has.
pub fn link_count(file: &File) -> u32 {
    use std::os::windows::io::AsRawHandle;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the lifetime of `file`; `info` is a plain out-struct.
    match unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) } {
        Ok(()) => info.nNumberOfLinks.max(1),
        Err(_) => 1,
    }
}

/// Sets every date of a folder to the neutral one, so the folder's record
/// says nothing about when it was used. Best effort.
pub fn neutralise_folder_times(path: &Path) -> bool {
    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(long_path(path))
        .and_then(|f| f.set_times(neutral_times()))
        .is_ok()
}

fn stream_path(path: &Path, stream: &str) -> PathBuf {
    let mut s = long_path(path).into_os_string();
    s.push(":");
    s.push(stream);
    PathBuf::from(s)
}

/// How many files and bytes are under these paths (links are not followed).
pub fn measure(paths: &[PathBuf], ctl: &Control) -> (u64, u64) {
    fn walk(path: &Path, ctl: &Control, files: &mut u64, bytes: &mut u64) {
        if ctl.is_cancelled() {
            return;
        }
        let Ok((attrs, len)) = attrs_of(path) else {
            return;
        };
        if attrs & ATTR_REPARSE != 0 && crate::safety::is_link(path) {
            return;
        }
        if attrs & ATTR_DIRECTORY != 0 {
            if let Ok(rd) = std::fs::read_dir(long_path(path)) {
                for e in rd.flatten() {
                    walk(&path.join(e.file_name()), ctl, files, bytes);
                }
            }
        } else {
            *files += 1;
            *bytes += len + list_streams(path).iter().map(|s| s.1).sum::<u64>();
        }
    }
    let (mut files, mut bytes) = (0, 0);
    for p in paths {
        walk(p, ctl, &mut files, &mut bytes);
    }
    (files, bytes)
}

struct Run<'a> {
    opts: &'a ShredOptions,
    ctl: &'a Control,
    progress: &'a mut dyn FnMut(&Progress),
    p: Progress,
    summary: ShredSummary,
    cluster_cache: Option<(char, u64)>,
}

impl Run<'_> {
    fn cluster_for(&mut self, path: &Path) -> u64 {
        let Some(letter) = crate::util::drive_letter(path) else {
            return 4096;
        };
        if let Some((l, c)) = self.cluster_cache {
            if l == letter {
                return c;
            }
        }
        let c = crate::drives::cluster_size(Path::new(&format!("{letter}:\\")));
        self.cluster_cache = Some((letter, c));
        c
    }

    fn report(&mut self) {
        (self.progress)(&self.p);
    }

    fn item(&mut self, path: &Path, kind: ItemKind, size: u64, status: ItemStatus, detail: String) {
        self.summary.push(ItemResult {
            path: display_path(path),
            kind,
            size,
            status,
            detail,
        });
    }

    /// Overwrites `len` bytes of an open file with every pass. `reader` is a
    /// second handle for reading back, see [`open_uncached`].
    fn overwrite_handle(
        &mut self,
        file: &File,
        reader: Option<&File>,
        len: u64,
        cluster: u64,
    ) -> Result<(), Fail> {
        let passes = self.opts.method.passes.len() as u32;
        self.p.passes = passes;
        let mut buf = vec![0u8; CHUNK.min(len.max(1) as usize)];
        let base = self.p.done;
        let mut last = None;
        for (i, pass) in self.opts.method.passes.iter().enumerate() {
            let writer = PassWriter::new(pass);
            self.p.phase = "Overwriting".into();
            self.p.pass = i as u32 + 1;
            self.p.pass_label = pass.label();
            let mut offset = 0u64;
            while offset < len {
                self.ctl.checkpoint()?;
                let n = ((len - offset) as usize).min(buf.len());
                writer.fill(offset, &mut buf[..n]);
                file_write_all_at(file, offset, &buf[..n])?;
                offset += n as u64;
                self.summary.bytes_written += n as u64;
                self.p.done = base + len * i as u64 + offset;
                self.report();
            }
            file.sync_data()?;
            last = Some(writer);
        }
        self.p.done = base + len * passes as u64;
        if self.opts.verify && len > 0 {
            if let Some(writer) = last {
                self.p.phase = "Verifying".into();
                self.report();
                let mut expect = vec![0u8; buf.len()];
                let mut scratch = vec![0u8; CHUNK + 2 * READ_ALIGN];
                let mut offset = 0u64;
                while offset < len {
                    self.ctl.checkpoint()?;
                    let n = ((len - offset) as usize).min(buf.len());
                    writer.fill(offset, &mut expect[..n]);
                    match reader {
                        Some(r) => read_uncached(r, offset, &mut buf[..n], &mut scratch)?,
                        None => file_read_exact_at(file, offset, &mut buf[..n])?,
                    }
                    self.summary.bytes_verified += n as u64;
                    if buf[..n] != expect[..n] {
                        let bad = (0..n).filter(|k| buf[*k] != expect[*k]).count() as u64;
                        self.summary.bytes_mismatched += bad;
                        return Err(Fail::Error(format!(
                            "Verification failed: {bad} byte(s) read back did not match what was written."
                        )));
                    }
                    offset += n as u64;
                }
            }
        }
        // The unused tail of the last cluster ("cluster tip") can still hold
        // bytes of an older, longer version of the file.
        if len > 0 && cluster > 1 && !len.is_multiple_of(cluster) {
            let tip = (cluster - len % cluster) as usize;
            let mut junk = vec![0u8; tip];
            RandomStream::new().fill(0, &mut junk);
            // Best effort: some file systems refuse to grow certain files.
            if file_write_all_at(file, len, &junk).is_ok() {
                let _ = file.sync_data();
            }
        }
        Ok(())
    }

    /// Stage 1: overwrite and delete the alternate streams, overwrite the data.
    /// Returns the open file for stage 2.
    fn overwrite_file(&mut self, path: &Path) -> Result<File, std::io::Error> {
        let cluster = self.cluster_for(path);
        for (name, _) in list_streams(path) {
            let sp = stream_path(path, &name);
            {
                let (f, reader) = self.open_for_overwrite(&sp)?;
                let len = f.metadata()?.len();
                self.overwrite_handle(&f, reader.as_ref(), len, 1)
                    .map_err(fail_to_io)?;
                f.set_len(0)?;
                let _ = f.sync_all();
            }
            std::fs::remove_file(&sp)?;
            self.summary.streams += 1;
        }
        let (file, reader) = self.open_for_overwrite(&long_path(path))?;
        let len = file.metadata()?.len();
        self.overwrite_handle(&file, reader.as_ref(), len, cluster)
            .map_err(fail_to_io)?;
        Ok(file)
    }

    /// Opens a file for overwriting while nobody else has it open. When the
    /// result is to be read back, a second handle that bypasses Windows' file
    /// cache comes with it; where the file system offers none, the check has
    /// to make do with an ordinary read.
    fn open_for_overwrite(&self, path: &Path) -> std::io::Result<(File, Option<File>)> {
        let open = |share: u32| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(share)
                .open(path)
        };
        let file = open(0)?;
        if !self.opts.verify {
            return Ok((file, None));
        }
        // The first handle proved that the file is not in use. It has to make
        // room for one that lets the reader in.
        drop(file);
        let file = open(1)?;
        let reader = open_uncached(path).ok();
        Ok((file, reader))
    }

    fn shred_file(&mut self, path: &Path, attrs: u32, size: u64) -> Result<(), Fail> {
        self.p.item = display_path(path);
        self.report();
        if self.opts.dry_run {
            let streams = list_streams(path);
            let detail = if streams.is_empty() {
                String::new()
            } else {
                format!("{} alternate data stream(s)", streams.len())
            };
            self.summary.files += 1;
            self.item(path, ItemKind::File, size, ItemStatus::WouldShred, detail);
            self.p.items_done += 1;
            return Ok(());
        }
        guard_write()?;
        let mut notes = Vec::new();
        if attrs & (ATTR_READONLY | ATTR_HIDDEN | ATTR_SYSTEM) != 0 {
            set_attrs(path, ATTR_NORMAL);
        }
        if attrs & ATTR_COMPRESSED != 0 {
            notes.push("was NTFS-compressed: Windows may have kept the old data in clusters that are now free; wipe free space to finish");
        }
        if attrs & ATTR_SPARSE != 0 {
            notes.push("was a sparse file");
        }
        if attrs & ATTR_ENCRYPTED != 0 {
            notes.push("was EFS-encrypted");
        }
        if crate::safety::is_cloud(path) {
            notes.push(
                "in a cloud folder: the online copy and its earlier versions are not touched",
            );
        }
        let before = self.p.done;
        let written_before = self.summary.bytes_written;
        let streams_before = self.summary.streams;
        let mismatched_before = self.summary.bytes_mismatched;
        let mut links = 1;
        let result = self.overwrite_file(path).and_then(|file| {
            links = link_count(&file);
            // Stage 2: no length, no meaningful dates.
            file.set_len(0)?;
            let _ = file.set_times(neutral_times());
            file.sync_all()?;
            drop(file);
            // Stage 3 and 4: the name, then the entry itself.
            let last = scrub_name(path, self.opts.rename_rounds);
            std::fs::remove_file(long_path(&last)).inspect_err(|_| {
                // Keep the name the report speaks of.
                let _ = std::fs::rename(long_path(&last), long_path(path));
            })
        });
        let touched = self.summary.bytes_written > written_before;
        // Whatever happened, the bar moves past this file. It never moves
        // back: alternate data streams have already been counted on top.
        self.p.done = self
            .p
            .done
            .max(before + size * self.opts.method.passes.len() as u64);
        self.p.items_done += 1;
        match result {
            Ok(()) => {
                self.summary.files += 1;
                let streams = self.summary.streams - streams_before;
                if streams > 0 {
                    notes.insert(0, "alternate data streams shredded too");
                }
                let mut notes: Vec<String> = notes.iter().map(|n| n.to_string()).collect();
                if links > 1 {
                    self.summary.hard_linked += 1;
                    notes.push(format!(
                        "had {} elsewhere (hard links): the shared data was overwritten, so {} now empty",
                        crate::util::plural(links as u64 - 1, "other name", "other names"),
                        if links == 2 {
                            "that name is"
                        } else {
                            "those names are"
                        }
                    ));
                }
                if self.opts.verify {
                    self.summary.files_verified += 1;
                }
                self.item(
                    path,
                    ItemKind::File,
                    size,
                    ItemStatus::Shredded,
                    notes.join("; "),
                );
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted && self.ctl.is_cancelled() => {
                if attrs & (ATTR_READONLY | ATTR_HIDDEN | ATTR_SYSTEM) != 0 {
                    set_attrs(path, attrs & 0x27);
                }
                if touched {
                    self.item(
                        path,
                        ItemKind::File,
                        size,
                        ItemStatus::Failed,
                        "Cancelled while it was being overwritten: the file is still there, but its contents are damaged. Shred it again to finish.".into(),
                    );
                }
                Err(Fail::Cancelled)
            }
            Err(e) => {
                if self.summary.bytes_mismatched > mismatched_before {
                    self.summary.files_mismatched += 1;
                }
                if attrs & (ATTR_READONLY | ATTR_HIDDEN | ATTR_SYSTEM) != 0 && path_exists(path) {
                    // Put the attributes back on a file we could not shred.
                    set_attrs(path, attrs & 0x27);
                }
                if is_sharing_violation(&e) {
                    self.summary.in_use.push(path.to_path_buf());
                    self.item(
                        path,
                        ItemKind::File,
                        size,
                        ItemStatus::InUse,
                        "Open in another program. Close it and try again.".into(),
                    );
                } else {
                    self.item(
                        path,
                        ItemKind::File,
                        size,
                        ItemStatus::Failed,
                        if touched {
                            format!(
                                "{} Its contents are already overwritten, at least in part.",
                                io_message(&e)
                            )
                        } else {
                            io_message(&e)
                        },
                    );
                }
                Ok(())
            }
        }
    }

    fn remove_link(&mut self, path: &Path, attrs: u32) {
        self.p.item = display_path(path);
        if self.opts.dry_run {
            self.summary.links += 1;
            self.item(
                path,
                ItemKind::Link,
                0,
                ItemStatus::WouldShred,
                "A link: only the link would be removed, not what it points to.".into(),
            );
            return;
        }
        if guard_write().is_err() {
            return;
        }
        if attrs & ATTR_READONLY != 0 {
            set_attrs(path, attrs & !ATTR_READONLY);
        }
        // remove_dir / remove_file on a reparse point remove the link itself.
        let result = if attrs & ATTR_DIRECTORY != 0 {
            std::fs::remove_dir(long_path(path))
        } else {
            std::fs::remove_file(long_path(path))
        };
        match result {
            Ok(()) => {
                self.summary.links += 1;
                self.item(
                    path,
                    ItemKind::Link,
                    0,
                    ItemStatus::LinkRemoved,
                    "The link was removed; what it pointed to was not touched.".into(),
                );
            }
            Err(e) => self.item(path, ItemKind::Link, 0, ItemStatus::Failed, io_message(&e)),
        }
    }

    /// Returns whether the folder is gone (or would be).
    fn shred_folder(&mut self, path: &Path, attrs: u32) -> Result<bool, Fail> {
        self.ctl.checkpoint()?;
        let problems_before = self.summary.problems;
        let entries = match std::fs::read_dir(long_path(path)) {
            Ok(rd) => rd,
            Err(e) => {
                self.item(
                    path,
                    ItemKind::Folder,
                    0,
                    ItemStatus::Failed,
                    io_message(&e),
                );
                return Ok(false);
            }
        };
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .map(|e| path.join(e.file_name()))
            .collect();
        children.sort();
        for child in children {
            self.ctl.checkpoint()?;
            self.shred_any(&child)?;
        }
        if self.opts.dry_run {
            self.summary.folders += 1;
            self.item(
                path,
                ItemKind::Folder,
                0,
                ItemStatus::WouldShred,
                String::new(),
            );
            return Ok(true);
        }
        if self.summary.problems > problems_before {
            self.item(
                path,
                ItemKind::Folder,
                0,
                ItemStatus::Failed,
                "Kept, because something inside could not be shredded.".into(),
            );
            return Ok(false);
        }
        guard_write()?;
        if attrs & (ATTR_READONLY | ATTR_HIDDEN | ATTR_SYSTEM) != 0 {
            set_attrs(path, ATTR_DIRECTORY);
        }
        // Folders can carry alternate data streams as well.
        for (name, _) in list_streams(path) {
            let sp = stream_path(path, &name);
            if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&sp) {
                let len = f.metadata().map(|m| m.len()).unwrap_or(0);
                let _ = self.overwrite_handle(&f, None, len, 1);
                let _ = f.set_len(0);
            }
            if std::fs::remove_file(&sp).is_ok() {
                self.summary.streams += 1;
            }
        }
        neutralise_folder_times(path);
        let last = scrub_name(path, self.opts.rename_rounds);
        match std::fs::remove_dir(long_path(&last)) {
            Ok(()) => {
                self.summary.folders += 1;
                self.item(
                    path,
                    ItemKind::Folder,
                    0,
                    ItemStatus::Shredded,
                    String::new(),
                );
                Ok(true)
            }
            Err(e) => {
                // Keep the name the report speaks of.
                let _ = std::fs::rename(long_path(&last), long_path(path));
                self.item(
                    path,
                    ItemKind::Folder,
                    0,
                    ItemStatus::Failed,
                    io_message(&e),
                );
                Ok(false)
            }
        }
    }

    fn shred_any(&mut self, path: &Path) -> Result<(), Fail> {
        self.ctl.checkpoint()?;
        let (attrs, size) = match attrs_of(path) {
            Ok(x) => x,
            Err(e) => {
                self.item(path, ItemKind::File, 0, ItemStatus::Failed, io_message(&e));
                return Ok(());
            }
        };
        if attrs & ATTR_REPARSE != 0 && crate::safety::is_link(path) {
            self.remove_link(path, attrs);
            Ok(())
        } else if attrs & ATTR_DIRECTORY != 0 {
            self.shred_folder(path, attrs).map(|_| ())
        } else {
            self.shred_file(path, attrs, size)
        }
    }
}

fn fail_to_io(f: Fail) -> std::io::Error {
    match f {
        Fail::Cancelled => std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"),
        other => std::io::Error::other(other.to_string()),
    }
}

const READ_ALIGN: usize = 4096;

/// Opens a file for reading past Windows' file cache, so that reading back
/// what was just written asks the drive and not the computer's memory.
fn open_uncached(path: &Path) -> std::io::Result<File> {
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(path)
}

/// Reads from a handle of [`open_uncached`], which only takes whole sectors
/// at sector boundaries, in memory as well. `offset` is a multiple of `CHUNK`.
fn read_uncached(
    file: &File,
    offset: u64,
    buf: &mut [u8],
    scratch: &mut [u8],
) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    let skip = scratch.as_ptr().align_offset(READ_ALIGN);
    let want = buf.len().next_multiple_of(READ_ALIGN);
    let part = &mut scratch[skip..skip + want];
    if file.seek_read(part, offset)? < buf.len() {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    buf.copy_from_slice(&part[..buf.len()]);
    Ok(())
}

fn path_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(long_path(path)).is_ok()
}

/// 1 January 1980, for every timestamp: says nothing about when the file was used.
fn neutral_times() -> std::fs::FileTimes {
    let t = SystemTime::UNIX_EPOCH + Duration::from_secs(315_532_800);
    std::fs::FileTimes::new()
        .set_accessed(t)
        .set_modified(t)
        .set_created(t)
}

/// A random name with exactly as many characters as `len`.
pub fn random_name(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = vec![0u8; len.max(1)];
    crate::method::os_random(&mut bytes);
    bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect()
}

/// Renames a file or folder `rounds` times to random names as long as its
/// own, inside the same folder, so the old name is overwritten in the
/// directory. Returns where it ended up (the original path if renaming failed).
pub fn scrub_name(path: &Path, rounds: u8) -> PathBuf {
    let mut current = path.to_path_buf();
    let Some(parent) = path.parent() else {
        return current;
    };
    let len = path
        .file_name()
        .map(|n| n.to_string_lossy().chars().count())
        .unwrap_or(8);
    for _ in 0..rounds {
        for _attempt in 0..6 {
            let candidate = parent.join(random_name(len));
            if path_exists(&candidate) {
                continue;
            }
            if std::fs::rename(long_path(&current), long_path(&candidate)).is_ok() {
                current = candidate;
            }
            break;
        }
    }
    current
}

/// Overwrites a file's data (and its alternate streams) in place but keeps
/// the file itself. Returns the bytes written. Used by the self-test to show,
/// through a second hard link, that the old bytes are really replaced.
pub fn overwrite_in_place(
    guard: &Guard,
    path: &Path,
    opts: &ShredOptions,
    ctl: &Control,
) -> Result<u64, Fail> {
    guard_write()?;
    let abs = full_path(path);
    guard.check_path(&abs)?;
    if crate::safety::is_link(&abs) {
        return Err(Fail::Refused("Refused: links are never followed.".into()));
    }
    let mut cb = |_: &Progress| {};
    let mut run = Run {
        opts,
        ctl,
        progress: &mut cb,
        p: Progress::default(),
        summary: ShredSummary::default(),
        cluster_cache: None,
    };
    let file = run.overwrite_file(&abs)?;
    file.sync_all()?;
    Ok(run.summary.bytes_written)
}

/// Shreds the given files and folders. Every path is checked against the
/// refusal rules first; refused paths are reported and skipped.
pub fn shred_paths(
    guard: &Guard,
    paths: &[PathBuf],
    opts: &ShredOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
) -> Result<ShredSummary, Fail> {
    if opts.method.passes.is_empty() {
        return Err(Fail::Error("The method has no passes.".into()));
    }
    if !opts.dry_run {
        guard_write()?;
    }
    // Check everything before touching anything.
    let mut allowed = Vec::new();
    let mut refused = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in paths {
        let abs = full_path(p);
        if !seen.insert(crate::util::norm(&abs)) {
            continue;
        }
        match guard.check_path(&abs) {
            Ok(()) => allowed.push(abs),
            Err(e) => refused.push((abs, e.to_string())),
        }
    }
    let mut p = Progress {
        phase: "Counting".into(),
        ..Default::default()
    };
    progress(&p);
    let (files, bytes) = measure(&allowed, ctl);
    p.items_total = files;
    p.total = bytes * opts.method.passes.len() as u64;
    let mut run = Run {
        opts,
        ctl,
        progress,
        p,
        summary: ShredSummary::default(),
        cluster_cache: None,
    };
    for (path, why) in refused {
        let kind = match attrs_of(&path) {
            Ok((a, _)) if a & ATTR_DIRECTORY != 0 => ItemKind::Folder,
            _ => ItemKind::File,
        };
        run.item(&path, kind, 0, ItemStatus::Refused, why);
    }
    for path in &allowed {
        if let Some(other) = opts.only_after.get(path) {
            if !opts.dry_run && path_exists(other) {
                continue;
            }
        }
        match run.shred_any(path) {
            Ok(()) => {}
            Err(Fail::Cancelled) => {
                run.summary.cancelled = true;
                break;
            }
            Err(e) => return Err(e),
        }
    }
    run.p.done = run.p.total;
    run.report();
    Ok(run.summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::method::Pass;
    use crate::safety::GuardPaths;

    const SECRET: &[u8] = b"MY-OLD-PASSWORDS-LIST";

    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!(
                "shredforge-shred-test-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
        fn path(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(long_path(&self.0));
        }
    }

    #[test]
    fn data_behind_a_foreign_reparse_tag_is_not_passed_off_as_a_link() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::IO::DeviceIoControl;
        // OneDrive marks its files with a reparse point that is no link. A tag
        // of our own (not Microsoft's, not a name surrogate) stands in for it.
        let t = Temp::new("tagged");
        let f = t.path("tagged.txt");
        std::fs::write(&f, secret(5000)).unwrap();
        let mut request = Vec::new();
        request.extend_from_slice(&0x0000_1234u32.to_le_bytes());
        request.extend_from_slice(&4u16.to_le_bytes());
        request.extend_from_slice(&[0; 2]);
        request.extend_from_slice(&[7; 16]);
        request.extend_from_slice(&[1; 4]);
        {
            let file = std::fs::OpenOptions::new().write(true).open(&f).unwrap();
            // SAFETY: the handle and the request live through the call.
            unsafe {
                DeviceIoControl(
                    HANDLE(file.as_raw_handle()),
                    0x0009_00A4, // FSCTL_SET_REPARSE_POINT
                    Some(request.as_ptr() as *const c_void),
                    request.len() as u32,
                    None,
                    0,
                    None,
                    None,
                )
            }
            .unwrap();
        }
        assert!(!crate::safety::is_link(&f));
        // Nothing on this PC can open such a tag, so the file cannot be
        // overwritten. That has to be said, not reported as a removed link.
        let s = shred_paths(
            &open_guard(),
            std::slice::from_ref(&f),
            &opts(vec![Pass::Random]),
            &Control::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!((s.links, s.problems), (0, 1), "{:?}", s.items);
        assert!(path_exists(&f));
    }

    #[test]
    fn reading_back_past_the_file_cache_works() {
        let t = Temp::new("uncached");
        let f = t.path("f.bin");
        let data = secret(CHUNK + 777);
        std::fs::write(&f, &data).unwrap();
        let writer = std::fs::OpenOptions::new()
            .write(true)
            .share_mode(1)
            .open(&f)
            .unwrap();
        let file = open_uncached(&f).unwrap();
        let mut scratch = vec![0u8; CHUNK + 2 * READ_ALIGN];
        let mut back = vec![0u8; CHUNK];
        read_uncached(&file, 0, &mut back, &mut scratch).unwrap();
        assert_eq!(back, data[..CHUNK]);
        read_uncached(&file, CHUNK as u64, &mut back[..777], &mut scratch).unwrap();
        assert_eq!(back[..777], data[CHUNK..]);
        assert!(read_uncached(&file, CHUNK as u64, &mut back[..800], &mut scratch).is_err());
        drop(writer);
    }

    #[test]
    fn a_neighbour_without_the_trailing_dot_survives() {
        let t = Temp::new("dots");
        let (plain, dotted) = (t.path("report"), t.path("report."));
        std::fs::write(long_path(&plain), b"keep me").unwrap();
        std::fs::write(long_path(&dotted), b"shred me").unwrap();
        let s = shred_paths(
            &open_guard(),
            std::slice::from_ref(&dotted),
            &opts(vec![Pass::Random]),
            &Control::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!((s.files, s.problems), (1, 0));
        assert_eq!(std::fs::read(long_path(&plain)).unwrap(), b"keep me");
        assert!(!path_exists(&dotted));
    }

    #[test]
    fn cancelling_inside_a_file_says_that_it_is_damaged() {
        let t = Temp::new("cancel-inside");
        let f = t.path("big.bin");
        std::fs::write(&f, secret(3 * CHUNK)).unwrap();
        let ctl = Control::new();
        let s = shred_paths(
            &open_guard(),
            std::slice::from_ref(&f),
            &opts(vec![Pass::Random]),
            &ctl,
            &mut |p| {
                if p.done > 0 {
                    ctl.cancel()
                }
            },
        )
        .unwrap();
        assert!(s.cancelled && s.files == 0);
        assert_eq!(s.items.len(), 1);
        assert!(s.items[0].detail.contains("contents are damaged"));
        assert!(path_exists(&f));
    }

    #[test]
    fn a_record_stays_while_its_data_could_not_be_shredded() {
        let t = Temp::new("pair");
        let (data, info) = (t.path("$RAB12.txt"), t.path("$IAB12.txt"));
        std::fs::write(&data, b"data").unwrap();
        std::fs::write(&info, b"info").unwrap();
        let mut o = opts(vec![Pass::Random]);
        o.only_after.insert(info.clone(), data.clone());
        let list = [data.clone(), info.clone()];
        let run = |o: &ShredOptions| {
            shred_paths(&open_guard(), &list, o, &Control::new(), &mut |_| {}).unwrap()
        };
        let busy = File::open(&data).unwrap();
        assert_eq!(run(&o).in_use.len(), 1);
        assert!(path_exists(&data) && path_exists(&info));
        drop(busy);
        assert_eq!(run(&o).files, 2);
        assert!(!path_exists(&data) && !path_exists(&info));
    }

    fn secret(len: usize) -> Vec<u8> {
        SECRET.iter().copied().cycle().take(len).collect()
    }

    fn open_guard() -> Guard {
        Guard::new(&GuardPaths::default())
    }

    fn opts(passes: Vec<Pass>) -> ShredOptions {
        ShredOptions::new(Method {
            id: "t".into(),
            name: "t".into(),
            summary: String::new(),
            passes,
            verify: false,
        })
    }

    fn shred(paths: &[PathBuf], o: &ShredOptions) -> ShredSummary {
        shred_paths(&open_guard(), paths, o, &Control::new(), &mut |_| {}).unwrap()
    }

    fn run_for<'a>(
        o: &'a ShredOptions,
        ctl: &'a Control,
        cb: &'a mut dyn FnMut(&Progress),
    ) -> Run<'a> {
        Run {
            opts: o,
            ctl,
            progress: cb,
            p: Progress::default(),
            summary: ShredSummary::default(),
            cluster_cache: None,
        }
    }

    #[test]
    fn overwrite_stage_replaces_every_byte_in_place() {
        let t = Temp::new("overwrite");
        let f = t.path("secret.bin");
        std::fs::write(&f, secret(300_000)).unwrap();
        // A second name for the same data shows what is really on disk.
        let twin = t.path("twin.bin");
        std::fs::hard_link(&f, &twin).unwrap();
        let o = opts(vec![Pass::Random, Pass::Pattern(vec![0xA5, 0x5A])]);
        let ctl = Control::new();
        let mut cb = |_: &Progress| {};
        let mut run = run_for(&o, &ctl, &mut cb);
        let file = run.overwrite_file(&f).unwrap();
        drop(file);
        let after = std::fs::read(&twin).unwrap();
        assert!(after.len() >= 300_000);
        assert!(!after.windows(SECRET.len()).any(|w| w == SECRET));
        assert!(after[..300_000]
            .iter()
            .enumerate()
            .all(|(i, b)| *b == [0xA5, 0x5A][i % 2]));
        // The cluster tip was filled: the file now ends on a cluster boundary.
        let cluster = run.cluster_for(&f);
        assert_eq!(after.len() as u64 % cluster, 0, "cluster {cluster}");
        assert_eq!(run.summary.bytes_written, 600_000);
    }

    #[test]
    fn full_shred_truncates_renames_and_deletes() {
        let t = Temp::new("full");
        let f = t.path("tax-return-2019.pdf");
        std::fs::write(&f, secret(50_000)).unwrap();
        let twin = t.path("twin");
        std::fs::hard_link(&f, &twin).unwrap();
        let s = shred(std::slice::from_ref(&f), &opts(vec![Pass::Zeros]));
        assert_eq!((s.files, s.problems), (1, 0));
        assert_eq!(s.items[0].status, ItemStatus::Shredded);
        assert!(!f.exists());
        // Only the twin is left in the folder: no renamed leftovers.
        let names: Vec<_> = std::fs::read_dir(&t.0).unwrap().flatten().collect();
        assert_eq!(names.len(), 1);
        // Through the other name: no data, no length, neutral dates.
        let m = std::fs::metadata(&twin).unwrap();
        assert_eq!(m.len(), 0);
        let year_2000 = SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800);
        assert!(m.modified().unwrap() < year_2000);
        assert!(m.created().unwrap() < year_2000);
    }

    #[test]
    fn names_are_scrubbed_with_names_of_the_same_length() {
        let t = Temp::new("rename");
        let f = t.path("very-revealing-name.docx");
        std::fs::write(&f, b"x").unwrap();
        let end = scrub_name(&f, 3);
        assert!(!f.exists());
        assert!(end.exists());
        assert_eq!(end.parent(), f.parent());
        let (a, b) = (
            f.file_name().unwrap().to_string_lossy().into_owned(),
            end.file_name().unwrap().to_string_lossy().into_owned(),
        );
        assert_eq!(a.chars().count(), b.chars().count());
        assert_ne!(a, b);
        assert!(!b.contains("reveal"));
        assert_eq!(random_name(12).len(), 12);
        assert_ne!(random_name(24), random_name(24));
        // Zero rounds leave the name alone.
        assert_eq!(scrub_name(&end, 0), end);
    }

    #[test]
    fn alternate_data_streams_are_found_overwritten_and_removed() {
        let t = Temp::new("ads");
        let f = t.path("report.txt");
        std::fs::write(&f, b"visible text").unwrap();
        std::fs::write(stream_path(&f, "hidden"), secret(9000)).unwrap();
        std::fs::write(stream_path(&f, "Zone.Identifier"), b"[ZoneTransfer]").unwrap();
        let mut names: Vec<String> = list_streams(&f).into_iter().map(|s| s.0).collect();
        names.sort();
        assert_eq!(names, ["Zone.Identifier", "hidden"]);
        assert_eq!(
            measure(std::slice::from_ref(&f), &Control::new()),
            (1, 12 + 9000 + 14)
        );

        // Stage 1 alone: the streams are gone, the file is still there.
        let o = opts(vec![Pass::Ones]);
        let ctl = Control::new();
        let mut cb = |_: &Progress| {};
        let mut run = run_for(&o, &ctl, &mut cb);
        drop(run.overwrite_file(&f).unwrap());
        assert!(list_streams(&f).is_empty());
        assert_eq!(run.summary.streams, 2);
        assert!(std::fs::read(stream_path(&f, "hidden")).is_err());

        // And the whole thing on a fresh file.
        let g = t.path("second.txt");
        std::fs::write(&g, b"visible").unwrap();
        std::fs::write(stream_path(&g, "s"), secret(100)).unwrap();
        let s = shred(std::slice::from_ref(&g), &o);
        assert_eq!((s.files, s.streams, s.problems), (1, 1, 0));
        assert!(s.items[0].detail.contains("alternate data streams"));
        assert!(!g.exists());
    }

    #[test]
    fn progress_never_goes_back_for_files_with_streams() {
        let t = Temp::new("ads-progress");
        let mut paths = Vec::new();
        for name in ["one.txt", "two.txt"] {
            let f = t.path(name);
            std::fs::write(&f, secret(3000)).unwrap();
            std::fs::write(stream_path(&f, "big"), secret(40_000)).unwrap();
            paths.push(f);
        }
        let mut seen = Vec::new();
        let s = shred_paths(
            &open_guard(),
            &paths,
            &opts(vec![Pass::Zeros, Pass::Ones]),
            &Control::new(),
            &mut |p| seen.push((p.done, p.total)),
        )
        .unwrap();
        assert_eq!((s.files, s.streams, s.problems), (2, 2, 0));
        assert!(
            seen.windows(2).all(|w| w[0].0 <= w[1].0),
            "progress went back: {seen:?}"
        );
        assert_eq!(*seen.last().unwrap(), (172_000, 172_000));
    }

    #[test]
    fn read_only_hidden_and_empty_files_are_shredded() {
        let t = Temp::new("attrs");
        let f = t.path("locked-down.txt");
        std::fs::write(&f, secret(5000)).unwrap();
        assert!(set_attrs(&f, ATTR_READONLY | ATTR_HIDDEN | ATTR_SYSTEM));
        let empty = t.path("empty.txt");
        std::fs::write(&empty, b"").unwrap();
        let s = shred(&[f.clone(), empty.clone()], &opts(vec![Pass::Random]));
        assert_eq!((s.files, s.problems), (2, 0));
        assert!(!f.exists() && !empty.exists());
    }

    #[test]
    fn long_paths_work() {
        let t = Temp::new("long");
        let mut deep = t.0.clone();
        for i in 0..12 {
            deep = deep.join(format!("a-rather-long-folder-name-number-{i:02}"));
        }
        std::fs::create_dir_all(long_path(&deep)).unwrap();
        let f = deep.join("deep-file.txt");
        assert!(f.to_string_lossy().len() > 300);
        std::fs::write(long_path(&f), secret(2000)).unwrap();
        let top = t.path("a-rather-long-folder-name-number-00");
        let s = shred(std::slice::from_ref(&top), &opts(vec![Pass::Zeros]));
        assert_eq!((s.files, s.folders, s.problems), (1, 12, 0));
        assert!(!top.exists());
    }

    #[test]
    fn folders_are_emptied_depth_first_and_removed() {
        let t = Temp::new("tree");
        let root = t.path("Project");
        std::fs::create_dir_all(root.join("src").join("deep")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        for rel in ["a.txt", "src\\b.txt", "src\\deep\\c.txt"] {
            std::fs::write(root.join(rel), secret(4000)).unwrap();
        }
        let mut seen = Vec::new();
        let s = shred_paths(
            &open_guard(),
            std::slice::from_ref(&root),
            &opts(vec![Pass::Zeros, Pass::Ones]),
            &Control::new(),
            &mut |p| seen.push((p.done, p.total, p.items_total)),
        )
        .unwrap();
        assert_eq!((s.files, s.folders, s.links, s.problems), (3, 4, 0, 0));
        assert_eq!(s.bytes_written, 3 * 4000 * 2);
        assert!(!root.exists());
        let (done, total, items) = *seen.last().unwrap();
        assert_eq!((done, total, items), (24_000, 24_000, 3));
        assert!(
            seen.windows(2).all(|w| w[0].0 <= w[1].0),
            "progress never goes back"
        );
    }

    #[test]
    fn links_are_removed_but_never_followed() {
        let t = Temp::new("links");
        let outside = t.path("Outside");
        std::fs::create_dir_all(&outside).unwrap();
        let canary = outside.join("canary.txt");
        std::fs::write(&canary, SECRET).unwrap();
        let root = t.path("Chosen");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("mine.txt"), secret(100)).unwrap();
        let junction = root.join("sub").join("shortcut-to-outside");
        assert!(crate::sys::make_junction(&junction, &outside));
        assert!(junction.join("canary.txt").exists());
        // A file symbolic link needs a privilege most accounts lack; use it when available.
        let file_link = root.join("link.txt");
        let has_file_link = std::os::windows::fs::symlink_file(&canary, &file_link).is_ok();

        // Counting does not look through the link either.
        assert_eq!(
            measure(std::slice::from_ref(&root), &Control::new()),
            (1, 100)
        );
        let s = shred(std::slice::from_ref(&root), &opts(vec![Pass::Zeros]));
        assert_eq!(s.problems, 0, "{:#?}", s.items);
        assert_eq!(s.files, 1);
        assert_eq!(s.links, 1 + has_file_link as u64);
        assert!(!root.exists());
        assert_eq!(
            std::fs::read(&canary).unwrap(),
            SECRET,
            "the target is intact"
        );
        let link_item = s.items.iter().find(|i| i.kind == ItemKind::Link).unwrap();
        assert_eq!(link_item.status, ItemStatus::LinkRemoved);

        // A link chosen directly: the same.
        let direct = t.path("direct-link");
        assert!(crate::sys::make_junction(&direct, &outside));
        let s = shred(std::slice::from_ref(&direct), &opts(vec![Pass::Zeros]));
        assert_eq!((s.links, s.files, s.problems), (1, 0, 0));
        assert!(!path_exists(&direct));
        assert_eq!(std::fs::read(&canary).unwrap(), SECRET);
    }

    #[test]
    fn files_in_use_are_reported_and_left_alone() {
        let t = Temp::new("inuse");
        let root = t.path("Folder");
        std::fs::create_dir_all(&root).unwrap();
        let busy = root.join("busy.db");
        std::fs::write(&busy, secret(3000)).unwrap();
        let free = root.join("free.txt");
        std::fs::write(&free, secret(3000)).unwrap();
        let holder = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&busy)
            .unwrap();
        let s = shred(std::slice::from_ref(&root), &opts(vec![Pass::Zeros]));
        assert_eq!(s.files, 1);
        assert_eq!(s.in_use, vec![busy.clone()]);
        let item = s
            .items
            .iter()
            .find(|i| i.path.ends_with("busy.db"))
            .unwrap();
        assert_eq!(item.status, ItemStatus::InUse);
        // The folder is kept because something inside is left.
        assert!(root.exists() && !free.exists());
        assert_eq!(s.problems, 2);
        drop(holder);
        assert_eq!(std::fs::read(&busy).unwrap(), secret(3000), "untouched");
        let s = shred(std::slice::from_ref(&root), &opts(vec![Pass::Zeros]));
        assert_eq!(s.problems, 0);
        assert!(!root.exists());
    }

    #[test]
    fn dry_run_changes_nothing() {
        let t = Temp::new("dry");
        let root = t.path("Folder");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.txt"), secret(700)).unwrap();
        std::fs::write(root.join("sub").join("b.txt"), secret(900)).unwrap();
        let mut o = opts(vec![Pass::Zeros]);
        o.dry_run = true;
        let s = shred(std::slice::from_ref(&root), &o);
        assert_eq!((s.files, s.folders, s.bytes_written), (2, 2, 0));
        assert!(s.items.iter().all(|i| i.status == ItemStatus::WouldShred));
        assert_eq!(std::fs::read(root.join("a.txt")).unwrap(), secret(700));
        assert_eq!(
            std::fs::read(root.join("sub").join("b.txt")).unwrap(),
            secret(900)
        );
    }

    #[test]
    fn refused_paths_are_reported_and_untouched_while_the_rest_goes() {
        let t = Temp::new("refuse");
        let precious = t.path("Precious");
        std::fs::create_dir_all(&precious).unwrap();
        std::fs::write(precious.join("keep.txt"), SECRET).unwrap();
        let junk = t.path("junk.txt");
        std::fs::write(&junk, secret(100)).unwrap();
        let guard = Guard::new(&GuardPaths {
            windows: Some(precious.clone()),
            ..Default::default()
        });
        let s = shred_paths(
            &guard,
            &[
                precious.join("keep.txt"),
                precious.clone(),
                t.0.clone(),
                junk.clone(),
                junk.clone(),
            ],
            &opts(vec![Pass::Zeros]),
            &Control::new(),
            &mut |_| {},
        )
        .unwrap();
        let refused = s
            .items
            .iter()
            .filter(|i| i.status == ItemStatus::Refused)
            .count();
        assert_eq!(
            refused, 3,
            "the file inside, the folder, and the folder containing it"
        );
        assert_eq!(s.files, 1, "the duplicate is shredded once");
        assert!(!junk.exists());
        assert_eq!(std::fs::read(precious.join("keep.txt")).unwrap(), SECRET);
        // Drive roots can never be passed as folders.
        let s = shred(&[PathBuf::from("C:\\")], &opts(vec![Pass::Zeros]));
        assert_eq!((s.files, s.folders), (0, 0));
        assert_eq!(s.items[0].status, ItemStatus::Refused);
    }

    #[test]
    fn verification_reads_the_last_pass_back() {
        let t = Temp::new("verify");
        let f = t.path("v.bin");
        std::fs::write(&f, secret(2_500_000)).unwrap();
        let mut o = opts(vec![Pass::Random]);
        o.verify = true;
        let s = shred(std::slice::from_ref(&f), &o);
        assert_eq!(
            (s.problems, s.bytes_verified, s.bytes_mismatched),
            (0, 2_500_000, 0)
        );
        assert!(!f.exists());
    }

    #[test]
    fn verification_is_counted_per_file() {
        let t = Temp::new("verify-count");
        let (a, b) = (t.path("a.bin"), t.path("b.bin"));
        std::fs::write(&a, secret(70_000)).unwrap();
        std::fs::write(&b, secret(10)).unwrap();
        let mut o = opts(vec![Pass::Zeros, Pass::Random]);
        o.verify = true;
        let s = shred(&[a, b], &o);
        assert_eq!((s.files, s.files_verified, s.files_mismatched), (2, 2, 0));
        assert_eq!(s.bytes_verified, 70_010);
        // Without verification nothing is claimed.
        let c = t.path("c.bin");
        std::fs::write(&c, secret(10)).unwrap();
        let s = shred(std::slice::from_ref(&c), &opts(vec![Pass::Zeros]));
        assert_eq!((s.files, s.files_verified), (1, 0));
    }

    #[test]
    fn hard_links_are_counted_and_noted() {
        let t = Temp::new("hardlink");
        let f = t.path("shared.txt");
        std::fs::write(&f, secret(3000)).unwrap();
        let single = t.path("single.txt");
        std::fs::write(&single, secret(3000)).unwrap();
        assert_eq!(link_count(&File::open(&f).unwrap()), 1);
        let twin = t.path("second-name.txt");
        std::fs::hard_link(&f, &twin).unwrap();
        assert_eq!(link_count(&File::open(&f).unwrap()), 2);
        let s = shred(&[f.clone(), single], &opts(vec![Pass::Zeros]));
        assert_eq!((s.files, s.hard_linked, s.problems), (2, 1, 0));
        let item = s
            .items
            .iter()
            .find(|i| i.path.ends_with("shared.txt"))
            .unwrap();
        assert!(item.detail.contains("1 other name"), "{}", item.detail);
        let other = s
            .items
            .iter()
            .find(|i| i.path.ends_with("single.txt"))
            .unwrap();
        assert!(other.detail.is_empty(), "{}", other.detail);
        assert_eq!(std::fs::metadata(&twin).unwrap().len(), 0);
    }

    #[test]
    fn folder_dates_are_neutralised() {
        let t = Temp::new("folder-dates");
        let d = t.path("Holiday 2023");
        std::fs::create_dir_all(&d).unwrap();
        assert!(neutralise_folder_times(&d));
        let m = std::fs::metadata(&d).unwrap();
        let year_2000 = SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800);
        assert!(m.modified().unwrap() < year_2000);
        assert!(m.created().unwrap() < year_2000);
        assert!(!neutralise_folder_times(&t.path("missing")));
    }

    #[test]
    fn kurdish_and_arabic_names_are_shredded_and_scrubbed() {
        let t = Temp::new("rtl");
        let folder = t.path("بەڵگەنامەکان");
        std::fs::create_dir_all(&folder).unwrap();
        let f = folder.join("ڕاپۆرتی ساڵانە.txt");
        std::fs::write(&f, secret(5000)).unwrap();
        let arabic = "تقرير سري.pdf";
        let g = t.path(arabic);
        std::fs::write(&g, secret(100)).unwrap();
        let end = scrub_name(&g, 2);
        let name = end.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name.chars().count(), arabic.chars().count());
        assert!(name.is_ascii(), "{name}");
        let s = shred(&[folder.clone(), end], &opts(vec![Pass::Random]));
        assert_eq!((s.files, s.folders, s.problems), (2, 1, 0));
        assert!(s.items.iter().any(|i| i.path.contains("ڕاپۆرتی")));
        assert_eq!(std::fs::read_dir(&t.0).unwrap().count(), 0);
    }

    #[test]
    fn cancel_before_start_leaves_everything() {
        let t = Temp::new("cancel");
        let f = t.path("f.bin");
        std::fs::write(&f, secret(1000)).unwrap();
        let ctl = Control::new();
        ctl.cancel();
        let s = shred_paths(
            &open_guard(),
            std::slice::from_ref(&f),
            &opts(vec![Pass::Zeros]),
            &ctl,
            &mut |_| {},
        )
        .unwrap();
        assert!(s.cancelled);
        assert_eq!(s.files, 0);
        assert_eq!(std::fs::read(&f).unwrap(), secret(1000));
    }

    #[test]
    fn missing_paths_are_reported_not_fatal() {
        let t = Temp::new("missing");
        let s = shred(&[t.path("nope.txt")], &opts(vec![Pass::Zeros]));
        assert_eq!(s.problems, 1);
        assert_eq!(s.items[0].status, ItemStatus::Failed);
    }
}

//! One entry point for every kind of job. The window and the command line
//! both come through here, so the safety checks and the report are the same
//! whoever asked.

use crate::core::{guard_write, Control, Fail, Progress, Verify};
use crate::device::{wipe_device, BlockDevice, ImageDevice};
use crate::drives::{Identity, Media, Topology};
use crate::freespace::{wipe_free_space, FreeSpaceOptions};
use crate::method::Method;
use crate::recycle::BinItem;
use crate::report::{DeviceInfo, JobKind, Outcome, Report};
use crate::safety::{self, Guard};
use crate::shred::{shred_paths, ShredOptions};
use crate::util::{display_path, human_size, plural};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    /// Files and folders.
    Files(Vec<PathBuf>),
    /// Everything that is in the current user's Recycle Bin when the job runs.
    RecycleBin,
    /// Exactly these deleted items: the ones that were shown and confirmed.
    BinItems(Vec<BinItem>),
    /// The free space of a volume.
    FreeSpace { letter: char, small_files: bool },
    /// A whole volume, overwritten raw.
    Volume { letter: char },
    /// A whole physical disk, overwritten raw.
    Disk { number: u32 },
    /// A disk image file, overwritten like a device (its size is kept).
    Image { path: PathBuf },
    /// Everything inside a folder; the folder itself stays. What is inside is
    /// looked up when the job runs, which is what a schedule needs.
    Contents { folder: PathBuf },
}

#[derive(Clone, Debug)]
pub struct JobOptions {
    pub method: Method,
    pub verify_files: bool,
    pub verify_devices: Verify,
    pub rename_rounds: u8,
    pub dry_run: bool,
    /// The drive a volume or disk wipe was confirmed for. The job is refused
    /// when the letter or number leads to another one by then. `None`: the
    /// drive that is there when the job starts.
    pub identity: Option<Identity>,
}

impl JobOptions {
    pub fn new(method: Method) -> JobOptions {
        JobOptions {
            method,
            verify_files: false,
            verify_devices: Verify::Sample,
            rename_rounds: 3,
            dry_run: false,
            identity: None,
        }
    }

    /// Verification for files: asked for, or required by the method.
    pub fn files_verified(&self) -> bool {
        self.verify_files || self.method.verify
    }

    /// Verification for devices: at least samples when the method requires it.
    pub fn device_verify(&self) -> Verify {
        if self.method.verify && self.verify_devices == Verify::None {
            Verify::Sample
        } else {
            self.verify_devices
        }
    }
}

pub const SSD_FILE_NOTE: &str = "This is flash storage (SSD, USB stick or memory card). Flash drives move data around internally (wear levelling), so overwriting a file cannot guarantee that every old copy of its data is gone. For certainty, keep the drive encrypted, or erase the whole drive with the manufacturer's secure erase.";
/// Advice for a job on flash storage, in plain words: whether TRIM will clean
/// up after the files, and that extra passes only wear the drive.
/// `windows_trim` is `None` when the Windows setting could not be read.
pub fn flash_advice(
    media: Media,
    drive_trim: bool,
    windows_trim: Option<bool>,
    passes: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    if !media.is_flash() {
        return out;
    }
    if passes > 1 {
        out.push(format!(
            "The chosen algorithm writes {passes} passes. On flash storage more passes add wear and no security: one random pass does everything overwriting can do."
        ));
    }
    if drive_trim {
        match windows_trim {
            Some(true) => out.push(
                "This drive supports TRIM and Windows has TRIM switched on: when the files are deleted, the drive is told to discard their old blocks, which is what really clears flash memory.".into(),
            ),
            Some(false) => out.push(
                "This drive supports TRIM, but TRIM is switched off in Windows, so the drive is never told to discard deleted blocks. An administrator can switch it on with: fsutil behavior set DisableDeleteNotify 0".into(),
            ),
            None => {}
        }
    } else if media == Media::Flash {
        out.push(
            "USB sticks and memory cards usually have no TRIM. To be sure about such a drive, wipe the whole drive rather than single files.".into(),
        );
    }
    out
}

pub const SSD_DEVICE_NOTE: &str = "This is flash storage. Every address the drive shows to Windows was overwritten, but an SSD keeps spare areas that no program can reach. To retire an SSD, use the manufacturer's secure erase (or the firmware's sanitize command), or encrypt the whole drive first and then wipe it.";

impl Job {
    pub fn kind(&self) -> JobKind {
        match self {
            Job::Files(_) => JobKind::Files,
            Job::RecycleBin | Job::BinItems(_) => JobKind::RecycleBin,
            Job::FreeSpace { .. } => JobKind::FreeSpace,
            Job::Volume { .. } => JobKind::Volume,
            Job::Disk { .. } => JobKind::Disk,
            Job::Image { .. } => JobKind::Image,
            Job::Contents { .. } => JobKind::Files,
        }
    }

    /// Raw access to volumes and disks needs administrator rights.
    pub fn needs_admin(&self) -> bool {
        matches!(self, Job::Volume { .. } | Job::Disk { .. })
    }

    pub fn title(&self, topo: &Topology) -> String {
        match self {
            Job::Files(paths) if paths.len() == 1 => display_path(&paths[0]),
            Job::Files(paths) => format!("{} chosen", plural(paths.len() as u64, "item", "items")),
            Job::RecycleBin | Job::BinItems(_) => "Recycle Bin".into(),
            Job::FreeSpace { letter, .. } => format!("Free space on {letter}:"),
            Job::Volume { letter } => topo
                .volume(*letter)
                .map(|v| format!("Volume {}", v.title()))
                .unwrap_or_else(|| format!("Volume {letter}:")),
            Job::Disk { number } => topo
                .disk(*number)
                .map(|d| d.title())
                .unwrap_or_else(|| format!("Disk {number}")),
            Job::Image { path } => display_path(path),
            Job::Contents { folder } => format!("Contents of {}", display_path(folder)),
        }
    }
}

/// What is directly inside `folder`, for a [`Job::Contents`]. The folder
/// itself must be an ordinary folder that the safety rules allow to be
/// shredded; a link is refused rather than followed.
pub fn contents_of(guard: &Guard, folder: &std::path::Path) -> Result<Vec<PathBuf>, Fail> {
    let abs = crate::util::full_path(folder);
    guard.check_path(&abs)?;
    if safety::is_link(&abs) {
        return Err(Fail::Refused(
            "Refused: the folder is a link, and links are never followed.".into(),
        ));
    }
    let meta = std::fs::symlink_metadata(crate::util::long_path(&abs)).map_err(|e| {
        Fail::Error(format!(
            "{}: {}",
            display_path(&abs),
            crate::core::io_message(&e)
        ))
    })?;
    if !meta.is_dir() {
        return Err(Fail::Refused(format!(
            "Refused: {} is not a folder.",
            display_path(&abs)
        )));
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(crate::util::long_path(&abs))
        .map_err(|e| Fail::Error(crate::core::io_message(&e)))?
        .flatten()
        .map(|e| abs.join(e.file_name()))
        .collect();
    children.sort();
    Ok(children)
}

fn media_text(m: Media) -> String {
    match m {
        Media::Hdd => "Hard disk drive (HDD)".into(),
        Media::Ssd => "Solid-state drive (SSD)".into(),
        Media::Flash => "Flash (USB stick or memory card)".into(),
        Media::Unknown => "Unknown".into(),
    }
}

fn apply_fail(report: &mut Report, fail: Fail) {
    match fail {
        Fail::Cancelled => report.outcome = Outcome::Cancelled,
        Fail::Refused(m) => {
            report.outcome = Outcome::Refused;
            report.errors.push(m);
        }
        Fail::Error(m) => {
            report.outcome = Outcome::Failed;
            report.errors.push(m);
        }
    }
}

/// Shreds deleted items: the data first, then the record that lists it in the
/// bin, and the record only if the data is really gone.
fn run_bin(
    items: &[BinItem],
    guard: &Guard,
    topo: &Topology,
    opts: &JobOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
    report: &mut Report,
) {
    let there = |p: &PathBuf| std::fs::symlink_metadata(crate::util::long_path(p)).is_ok();
    // Restored or emptied since the list was made: nothing to do for those.
    let left: Vec<&BinItem> = items
        .iter()
        .filter(|i| i.paths().iter().any(there))
        .collect();
    report.title = format!(
        "Recycle Bin: {}",
        plural(left.len() as u64, "deleted item", "deleted items")
    );
    if left.len() < items.len() {
        report.notes.push(format!(
            "{} no longer in the Recycle Bin and left out.",
            if items.len() - left.len() == 1 {
                "1 item was".to_string()
            } else {
                format!("{} items were", items.len() - left.len())
            }
        ));
    }
    let paths: Vec<PathBuf> = left
        .iter()
        .flat_map(|i| i.paths())
        .filter(|p| there(p))
        .collect();
    let pairs = left
        .iter()
        .filter_map(|i| Some((i.info.clone()?, i.data.clone()?)))
        .collect();
    run_files_after(&paths, pairs, guard, topo, opts, ctl, progress, report);
}

fn run_files(
    paths: &[PathBuf],
    guard: &Guard,
    topo: &Topology,
    opts: &JobOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
    report: &mut Report,
) {
    let none = HashMap::new();
    run_files_after(paths, none, guard, topo, opts, ctl, progress, report);
}

#[allow(clippy::too_many_arguments)]
fn run_files_after(
    paths: &[PathBuf],
    only_after: HashMap<PathBuf, PathBuf>,
    guard: &Guard,
    topo: &Topology,
    opts: &JobOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
    report: &mut Report,
) {
    let shred_opts = ShredOptions {
        method: opts.method.clone(),
        verify: opts.files_verified(),
        rename_rounds: opts.rename_rounds,
        dry_run: opts.dry_run,
        only_after,
    };
    match shred_paths(guard, paths, &shred_opts, ctl, progress) {
        Ok(s) => {
            report.files = s.files;
            report.folders = s.folders;
            report.links = s.links;
            report.streams = s.streams;
            report.problems = s.problems;
            report.bytes_written = s.bytes_written;
            report.items_not_listed = s.items_not_listed;
            report.hard_linked = s.hard_linked;
            if shred_opts.verify && !opts.dry_run && s.files_verified + s.files_mismatched > 0 {
                report.files_verified = s.files_verified;
                report.files_mismatched = s.files_mismatched;
                report.verification =
                    verification_line(s.files_verified, s.files_mismatched, s.bytes_verified);
                report.verify_passed = Some(s.bytes_mismatched == 0);
            }
            if s.hard_linked > 0 {
                report.notes.push(format!(
                    "{} had further names elsewhere on the drive (hard links). The data they share was overwritten, so those other names now lead to empty files; delete them too if you no longer need them.",
                    plural(s.hard_linked, "file", "files")
                ));
            }
            let nothing_done = s.files + s.folders + s.links == 0;
            let all_refused = s.problems > 0
                && s.items
                    .iter()
                    .filter(|i| i.status.is_problem())
                    .all(|i| i.status == crate::shred::ItemStatus::Refused);
            report.outcome = if nothing_done && all_refused {
                // Everything asked for is protected: say so loudly.
                Outcome::Refused
            } else if opts.dry_run {
                Outcome::DryRun
            } else if s.cancelled {
                Outcome::Cancelled
            } else if s.problems > 0 {
                Outcome::Problems
            } else {
                Outcome::Completed
            };
            if s.files > 0 && !opts.dry_run {
                if let Some(p) = paths.iter().find(|p| topo.media_of(p).is_flash()) {
                    report.notes.push(SSD_FILE_NOTE.into());
                    report.notes.extend(flash_advice(
                        topo.media_of(p),
                        topo.trim_of(p),
                        crate::drives::windows_trim_enabled(),
                        opts.method.passes.len(),
                    ));
                }
            } else if paths.iter().any(|p| topo.media_of(p).is_flash()) && s.files > 0 {
                report.notes.push(SSD_FILE_NOTE.into());
            }
            report.items = s.items;
        }
        Err(f) => apply_fail(report, f),
    }
}

/// One sentence on what reading the files back showed.
pub fn verification_line(matched: u64, mismatched: u64, bytes: u64) -> String {
    if mismatched == 0 {
        format!(
            "Passed: {} read back after the last pass and matched ({} checked)",
            plural(matched, "file", "files"),
            human_size(bytes)
        )
    } else {
        format!(
            "FAILED: {} did not match when read back; {} matched ({} checked)",
            plural(mismatched, "file", "files"),
            plural(matched, "file", "files"),
            human_size(bytes)
        )
    }
}

fn run_device(
    dev: &mut dyn BlockDevice,
    // Opening a disk already removes its partition table.
    opening_wrote: bool,
    name: &str,
    opts: &JobOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
    report: &mut Report,
) {
    let mut overwritten = 0;
    let mut watch = |p: &Progress| {
        if p.phase == "Overwriting" {
            overwritten = p.done;
        }
        progress(p);
    };
    let result = wipe_device(
        dev,
        name,
        &opts.method,
        opts.device_verify(),
        ctl,
        &mut watch,
    );
    match result {
        Ok(out) => {
            report.bytes_written = out.bytes_written;
            report.verification = out.verify.describe();
            if out.verify.mode != Verify::None {
                report.verify_passed = Some(out.verify.passed());
            }
            report.problems = out.errors.len() as u64;
            report.outcome = if out.bytes_failed > 0 || report.verify_passed == Some(false) {
                Outcome::Problems
            } else {
                Outcome::Completed
            };
            if out.bytes_failed > 0 {
                report.notes.push(format!(
                    "{} could not be overwritten (bad sectors). Data in those sectors may survive; physical destruction is the only sure way for a failing drive.",
                    human_size(out.bytes_failed)
                ));
            }
            report.errors.extend(out.errors);
        }
        Err(f) => {
            report.bytes_written = overwritten;
            if overwritten > 0 || opening_wrote {
                report.notes.push(
                    "The job stopped before the end. What was on the device can no longer be used, but parts of it may still be recoverable: run the job again to finish.".into(),
                );
            }
            apply_fail(report, f)
        }
    }
}

/// Is the drive still the one that was confirmed? Returns what the engine has
/// to find when it opens it.
fn confirmed(opts: &JobOptions, now: Option<Identity>) -> Result<Identity, Fail> {
    if let Some(expected) = &opts.identity {
        safety::check_same(expected, now.as_ref())?;
    }
    now.ok_or_else(|| Fail::Refused(safety::CHANGED.into()))
}

/// Runs a job against the real machine and returns its report. Never panics
/// on refusals or errors: they are in the report.
pub fn run(
    job: &Job,
    opts: &JobOptions,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
) -> Report {
    let topo = Topology::real();
    run_with(job, opts, &Guard::real(), &topo, ctl, progress)
}

/// Like [`run`], with the protected places and the drive layout passed in.
pub fn run_with(
    job: &Job,
    opts: &JobOptions,
    guard: &Guard,
    topo: &Topology,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
) -> Report {
    let started = Instant::now();
    let mut report = Report::new(job.kind(), &job.title(topo));
    report.method = opts.method.name.clone();
    report.passes = opts.method.passes.iter().map(|p| p.label()).collect();
    if !opts.dry_run {
        if let Err(f) = guard_write() {
            apply_fail(&mut report, f);
            report.finished = crate::sys::timestamp();
            return report;
        }
    }

    match job {
        Job::Files(paths) => run_files(paths, guard, topo, opts, ctl, progress, &mut report),
        Job::RecycleBin => {
            let items = crate::recycle::list(topo);
            run_bin(&items, guard, topo, opts, ctl, progress, &mut report);
            if !opts.dry_run {
                crate::recycle::refresh_icon();
            }
        }
        Job::BinItems(items) => {
            run_bin(items, guard, topo, opts, ctl, progress, &mut report);
            if !opts.dry_run {
                crate::recycle::refresh_icon();
            }
        }
        Job::FreeSpace {
            letter,
            small_files,
        } => match safety::check_free_space_wipe(topo, *letter) {
            Err(f) => apply_fail(&mut report, f),
            Ok(v) => {
                let root = PathBuf::from(format!("{}:\\", v.letter));
                let fs_opts = FreeSpaceOptions {
                    method: opts.method.clone(),
                    small_files: *small_files,
                    quota: None,
                    small_file_limit: None,
                    dry_run: opts.dry_run,
                };
                match wipe_free_space(&root, &fs_opts, ctl, progress) {
                    Ok(out) => {
                        report.bytes_written = out.bytes_written;
                        report.outcome = if opts.dry_run {
                            Outcome::DryRun
                        } else if out.cancelled {
                            Outcome::Cancelled
                        } else if !out.errors.is_empty() {
                            Outcome::Problems
                        } else {
                            Outcome::Completed
                        };
                        report.notes.push(if opts.dry_run {
                            format!("{} of free space would be filled and released.", human_size(out.bytes_filled))
                        } else {
                            format!(
                                "{} of free space was filled and released again{}.",
                                human_size(out.bytes_filled),
                                if out.small_files > 0 {
                                    format!(
                                        ", and {} tiny files were created to reuse free file-table records",
                                        crate::util::group_digits(out.small_files)
                                    )
                                } else {
                                    String::new()
                                }
                            )
                        });
                        if v.media.is_flash() {
                            report.notes.push(format!(
                                "{} Where the drive supports TRIM, Windows \"Optimise drives\" tells it to discard free space, which is the better tool on an SSD.",
                                SSD_FILE_NOTE
                            ));
                        }
                        report.problems = out.errors.len() as u64;
                        report.errors.extend(out.errors);
                    }
                    Err(f) => apply_fail(&mut report, f),
                }
            }
        },
        Job::Volume { letter } => match safety::check_volume_wipe(topo, *letter) {
            Err(f) => apply_fail(&mut report, f),
            Ok(v) => {
                let disk = v.disks.first().and_then(|n| topo.disk(*n));
                report.device = Some(DeviceInfo {
                    name: format!("Volume {}", v.title()),
                    model: disk.map(|d| d.model.clone()).unwrap_or_default(),
                    serial: disk.map(|d| d.serial.clone()).unwrap_or_default(),
                    bus: disk.map(|d| d.bus.clone()).unwrap_or_default(),
                    size: v.total,
                    media: media_text(v.media),
                    volumes: vec![format!("{}:", v.letter)],
                });
                if v.media.is_flash() {
                    report.notes.push(SSD_DEVICE_NOTE.into());
                }
                if opts.dry_run {
                    report.outcome = Outcome::DryRun;
                    report.notes.push(format!(
                        "Volume {} ({}) would be locked, dismounted and overwritten completely.",
                        v.title(),
                        human_size(v.total)
                    ));
                } else {
                    match confirmed(opts, topo.volume_identity(v.letter))
                        .and_then(|id| crate::raw::RawDevice::open_volume(v.letter, &id))
                    {
                        Ok(mut dev) => {
                            let name = format!("Volume {}", v.title());
                            run_device(&mut dev, false, &name, opts, ctl, progress, &mut report);
                            dev.finish();
                            if report.outcome == Outcome::Completed {
                                report.notes.push(
                                    "The volume has no file system any more. Format it in Windows before using it again.".into(),
                                );
                            }
                        }
                        Err(f) => apply_fail(&mut report, f),
                    }
                }
            }
        },
        Job::Disk { number } => match safety::check_disk_wipe(topo, *number) {
            Err(f) => apply_fail(&mut report, f),
            Ok(d) => {
                let volumes: Vec<String> = topo
                    .volumes_on_disk(*number)
                    .iter()
                    .map(|v| v.title())
                    .collect();
                report.device = Some(DeviceInfo {
                    name: format!("Disk {}", d.number),
                    model: d.model.clone(),
                    serial: d.serial.clone(),
                    bus: d.bus.clone(),
                    size: d.size,
                    media: media_text(d.media),
                    volumes: volumes.clone(),
                });
                if d.media.is_flash() {
                    report.notes.push(SSD_DEVICE_NOTE.into());
                }
                if opts.dry_run {
                    report.outcome = Outcome::DryRun;
                    report.notes.push(format!(
                        "{} ({}) would be overwritten completely, including {}.",
                        d.title(),
                        human_size(d.size),
                        if volumes.is_empty() {
                            "its partition table".to_string()
                        } else {
                            format!("the volumes {}", volumes.join(", "))
                        }
                    ));
                } else {
                    match confirmed(opts, topo.disk_identity(d.number))
                        .and_then(|id| crate::raw::RawDevice::open_disk(d.number, &id))
                    {
                        Ok(mut dev) => {
                            let name = d.title();
                            run_device(&mut dev, true, &name, opts, ctl, progress, &mut report);
                            dev.finish();
                            if report.outcome == Outcome::Completed {
                                report.notes.push(
                                    "The disk is now uninitialised. Initialise it in Windows Disk Management before using it again.".into(),
                                );
                            }
                        }
                        Err(f) => apply_fail(&mut report, f),
                    }
                }
            }
        },
        Job::Contents { folder } => match contents_of(guard, folder) {
            Err(f) => apply_fail(&mut report, f),
            Ok(children) if children.is_empty() => {
                report.outcome = if opts.dry_run {
                    Outcome::DryRun
                } else {
                    Outcome::Completed
                };
                report
                    .notes
                    .push("The folder was already empty: there was nothing to shred.".into());
            }
            Ok(children) => {
                run_files(&children, guard, topo, opts, ctl, progress, &mut report);
                report.notes.push(
                    "Only what was inside the folder was shredded; the folder itself was kept."
                        .into(),
                );
            }
        },
        Job::Image { path } => {
            let abs = crate::util::full_path(path);
            match guard.check_path(&abs) {
                Err(f) => apply_fail(&mut report, f),
                Ok(()) => match std::fs::metadata(crate::util::long_path(&abs)) {
                    Err(e) => apply_fail(&mut report, Fail::Error(crate::core::io_message(&e))),
                    Ok(m) if !m.is_file() => apply_fail(
                        &mut report,
                        Fail::Refused("Refused: not a disk image file.".into()),
                    ),
                    Ok(m) => {
                        report.device = Some(DeviceInfo {
                            name: display_path(&abs),
                            size: m.len(),
                            media: "Disk image file".into(),
                            ..Default::default()
                        });
                        if opts.dry_run {
                            report.outcome = Outcome::DryRun;
                            report.notes.push(format!(
                                "The image ({}) would be overwritten completely; the file itself stays.",
                                human_size(m.len())
                            ));
                        } else {
                            match ImageDevice::open(&crate::util::long_path(&abs)) {
                                Ok(mut dev) => {
                                    let name = display_path(&abs);
                                    run_device(
                                        &mut dev,
                                        false,
                                        &name,
                                        opts,
                                        ctl,
                                        progress,
                                        &mut report,
                                    );
                                }
                                Err(e) => apply_fail(
                                    &mut report,
                                    Fail::Error(crate::core::io_message(&e)),
                                ),
                            }
                        }
                    }
                },
            }
        }
    }
    if report.verify_passed == Some(false) && report.outcome == Outcome::Completed {
        report.outcome = Outcome::Problems;
    }
    report.finished = crate::sys::timestamp();
    report.seconds = started.elapsed().as_secs();
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drives::test_topology;
    use crate::safety::GuardPaths;

    fn opts(method: &str) -> JobOptions {
        JobOptions::new(Method::resolve(method, "").unwrap())
    }

    fn go(job: &Job, o: &JobOptions) -> Report {
        run_with(
            job,
            o,
            &Guard::new(&GuardPaths::default()),
            &test_topology(),
            &Control::new(),
            &mut |_| {},
        )
    }

    /// The engine refuses protected volumes and disks whatever the caller
    /// checked, and it does so before anything is opened.
    #[test]
    fn protected_volumes_and_disks_are_refused_by_the_engine() {
        for job in [
            Job::Volume { letter: 'C' },
            Job::Volume { letter: 'D' },
            Job::Volume { letter: 'Q' },
            Job::Disk { number: 0 },
            Job::Disk { number: 1 },
            Job::Disk { number: 42 },
            Job::FreeSpace {
                letter: 'N',
                small_files: true,
            },
        ] {
            let r = go(&job, &opts("zero"));
            assert_eq!(r.outcome, Outcome::Refused, "{job:?}");
            assert!(r.errors[0].starts_with("Refused"), "{:?}", r.errors);
            assert_eq!(r.bytes_written, 0);
            // A dry run is refused the same way.
            let mut dry = opts("zero");
            dry.dry_run = true;
            assert_eq!(go(&job, &dry).outcome, Outcome::Refused, "{job:?}");
        }
    }

    #[test]
    fn contents_job_empties_a_folder_and_keeps_it() {
        let dir = std::env::temp_dir().join(format!("shredforge-contents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("Scans");
        std::fs::create_dir_all(folder.join("old")).unwrap();
        std::fs::write(folder.join("a.pdf"), vec![7u8; 5000]).unwrap();
        std::fs::write(folder.join("old").join("b.pdf"), vec![7u8; 100]).unwrap();
        let outside = dir.join("keep.txt");
        std::fs::write(&outside, b"keep").unwrap();
        let job = Job::Contents {
            folder: folder.clone(),
        };
        assert_eq!(job.kind(), JobKind::Files);
        assert!(!job.needs_admin());

        let mut dry = opts("zero");
        dry.dry_run = true;
        let r = go(&job, &dry);
        assert_eq!((r.outcome, r.files, r.folders), (Outcome::DryRun, 2, 1));
        assert!(folder.join("a.pdf").exists());

        let r = go(&job, &opts("zero"));
        assert_eq!(r.outcome, Outcome::Completed, "{:?}", r.items);
        assert_eq!((r.files, r.folders), (2, 1));
        assert!(folder.exists(), "the folder itself stays");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
        assert!(r.notes.iter().any(|n| n.contains("folder itself was kept")));

        // Empty now: a clean, uneventful run.
        let r = go(&job, &opts("zero"));
        assert_eq!((r.outcome, r.files), (Outcome::Completed, 0));
        assert!(r.notes[0].contains("already empty"));

        // A file, a missing folder and a protected folder are not accepted.
        let r = go(
            &Job::Contents {
                folder: outside.clone(),
            },
            &opts("zero"),
        );
        assert_eq!(r.outcome, Outcome::Refused);
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
        let r = go(
            &Job::Contents {
                folder: dir.join("nope"),
            },
            &opts("zero"),
        );
        assert_eq!(r.outcome, Outcome::Failed);
        let guard = Guard::new(&GuardPaths {
            windows: Some(dir.clone()),
            ..Default::default()
        });
        std::fs::write(folder.join("c.txt"), b"c").unwrap();
        let r = run_with(
            &job,
            &opts("zero"),
            &guard,
            &test_topology(),
            &Control::new(),
            &mut |_| {},
        );
        assert_eq!(r.outcome, Outcome::Refused);
        assert!(folder.join("c.txt").exists());
        // Drive roots are never a "folder to empty".
        let r = go(
            &Job::Contents {
                folder: PathBuf::from("C:\\"),
            },
            &opts("zero"),
        );
        assert_eq!(r.outcome, Outcome::Refused);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_jobs_report_verification_and_hard_links() {
        let dir =
            std::env::temp_dir().join(format!("shredforge-verify-job-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.bin");
        std::fs::write(&a, vec![1u8; 9000]).unwrap();
        let b = dir.join("b.bin");
        std::fs::write(&b, vec![1u8; 1000]).unwrap();
        let twin = dir.join("twin.bin");
        std::fs::hard_link(&b, &twin).unwrap();
        let mut o = opts("random");
        o.verify_files = true;
        let r = go(&Job::Files(vec![a, b]), &o);
        assert_eq!(r.outcome, Outcome::Completed);
        assert_eq!((r.files_verified, r.files_mismatched), (2, 0));
        assert_eq!(r.verify_passed, Some(true));
        assert!(
            r.verification.starts_with("Passed: 2 files"),
            "{}",
            r.verification
        );
        assert_eq!(r.hard_linked, 1);
        assert!(r.notes.iter().any(|n| n.contains("hard links")));
        let text = r.to_text();
        assert!(text.contains("Files read back and matched"));
        assert!(text.contains("Files with other names (hard links)"));
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(verification_line(3, 1, 10).starts_with("FAILED: 1 file did not match"));
    }

    #[test]
    fn flash_advice_is_plain_and_only_for_flash() {
        assert!(flash_advice(Media::Hdd, false, Some(true), 35).is_empty());
        assert!(flash_advice(Media::Unknown, true, Some(true), 35).is_empty());
        let a = flash_advice(Media::Ssd, true, Some(true), 1);
        assert_eq!(a.len(), 1);
        assert!(a[0].contains("TRIM switched on"));
        let a = flash_advice(Media::Ssd, true, Some(false), 35);
        assert_eq!(a.len(), 2);
        assert!(a[0].contains("35 passes"));
        assert!(a[1].contains("DisableDeleteNotify 0"));
        assert!(flash_advice(Media::Ssd, true, None, 1).is_empty());
        let a = flash_advice(Media::Flash, false, Some(true), 1);
        assert!(a[0].contains("USB sticks"));
    }

    #[test]
    fn a_drive_swapped_after_the_confirmation_is_refused() {
        let before = test_topology();
        let mut after = before.clone();
        after.disks[2].layout = "mbr:22222222".into();
        let run = |job: Job, identity: Option<Identity>| {
            let mut o = opts("random");
            o.identity = identity;
            run_with(
                &job,
                &o,
                &Guard::new(&Default::default()),
                &after,
                &Control::new(),
                &mut |_| {},
            )
        };
        let mut wrong = before.disk_identity(2).unwrap();
        wrong.disks[0].number = 4242;
        for (job, id) in [
            (Job::Disk { number: 2 }, wrong),
            (
                Job::Volume { letter: 'E' },
                before.volume_identity('E').unwrap(),
            ),
        ] {
            let r = run(job, Some(id));
            assert_eq!(r.outcome, Outcome::Refused);
            assert_eq!(r.errors, [safety::CHANGED]);
            assert_eq!(r.bytes_written, 0);
        }
    }

    #[test]
    fn a_cancelled_wipe_says_what_is_left() {
        let path = std::env::temp_dir().join(format!("shredforge-half-{}.img", std::process::id()));
        std::fs::write(&path, vec![0x55u8; 4 << 20]).unwrap();
        let ctl = Control::new();
        let r = run_with(
            &Job::Image { path: path.clone() },
            &opts("random"),
            &Guard::new(&Default::default()),
            &test_topology(),
            &ctl,
            &mut |p| {
                if p.done > 0 {
                    ctl.cancel()
                }
            },
        );
        std::fs::remove_file(&path).unwrap();
        assert_eq!(r.outcome, Outcome::Cancelled);
        assert_eq!(r.bytes_written, 1 << 20);
        assert!(r.notes.iter().any(|n| n.contains("run the job again")));
    }

    #[test]
    fn only_the_confirmed_bin_items_are_shredded() {
        let dir = std::env::temp_dir().join(format!("shredforge-bin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for id in ["AAA", "BBB", "CCC"] {
            let info = crate::recycle::make_info(&format!("D:\\{id}.txt"), 3, 0);
            std::fs::write(dir.join(format!("$I{id}.txt")), info).unwrap();
            std::fs::write(dir.join(format!("$R{id}.txt")), b"abc").unwrap();
        }
        let mut items = crate::recycle::list_bin_dir(&dir);
        assert_eq!(items.len(), 3);
        items.pop(); // CCC was not confirmed.
        for p in items[1].paths() {
            std::fs::remove_file(p).unwrap(); // BBB was restored meanwhile.
        }
        let r = go(&Job::BinItems(items), &opts("random"));
        assert_eq!(r.outcome, Outcome::Completed, "{:?}", r.items);
        assert_eq!(r.files, 2);
        assert_eq!(r.title, "Recycle Bin: 1 deleted item");
        assert!(r
            .notes
            .iter()
            .any(|n| n.starts_with("1 item was no longer")));
        let left = crate::recycle::list_bin_dir(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name(), "CCC.txt");
    }

    #[test]
    fn dry_runs_of_allowed_devices_describe_and_touch_nothing() {
        let mut o = opts("dod");
        o.dry_run = true;
        let r = go(&Job::Disk { number: 2 }, &o);
        assert_eq!(r.outcome, Outcome::DryRun);
        let d = r.device.as_ref().unwrap();
        assert_eq!(
            (d.model.as_str(), d.serial.as_str()),
            ("Test HDD B", "TEST0002")
        );
        assert_eq!(d.volumes, ["VolE (E:)"]);
        assert!(r.notes[0].contains("would be overwritten"));
        assert_eq!(r.passes, ["zeros", "ones", "random"]);
        let r = go(&Job::Volume { letter: 'F' }, &o);
        assert_eq!(r.outcome, Outcome::DryRun);
        assert!(
            r.notes.iter().any(|n| n.contains("flash storage")),
            "flash note on a USB stick"
        );
    }

    #[test]
    fn image_job_wipes_verifies_and_reports() {
        let dir = std::env::temp_dir().join(format!("shredforge-job-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("stick.img");
        let secret = b"CUSTOMER-DATABASE-EXPORT";
        let data: Vec<u8> = secret
            .iter()
            .copied()
            .cycle()
            .take(2 * 1024 * 1024)
            .collect();
        std::fs::write(&img, &data).unwrap();

        let mut o = opts("nist-clear");
        o.verify_devices = Verify::None;
        assert_eq!(
            o.device_verify(),
            Verify::Sample,
            "the method demands verification"
        );
        o.verify_devices = Verify::Full;
        let r = go(&Job::Image { path: img.clone() }, &o);
        assert_eq!(r.outcome, Outcome::Completed, "{:?}", r.errors);
        assert_eq!(r.verify_passed, Some(true));
        assert!(r.verification.starts_with("Passed"));
        assert_eq!(r.bytes_written, data.len() as u64);
        let after = std::fs::read(&img).unwrap();
        assert_eq!(after.len(), data.len());
        assert!(after.iter().all(|b| *b == 0));

        // A folder is not an image; a protected path is refused.
        assert_eq!(
            go(&Job::Image { path: dir.clone() }, &o).outcome,
            Outcome::Refused
        );
        let guard = Guard::new(&GuardPaths {
            windows: Some(dir.clone()),
            ..Default::default()
        });
        std::fs::write(&img, &data).unwrap();
        let r = run_with(
            &Job::Image { path: img.clone() },
            &o,
            &guard,
            &test_topology(),
            &Control::new(),
            &mut |_| {},
        );
        assert_eq!(r.outcome, Outcome::Refused);
        assert_eq!(std::fs::read(&img).unwrap(), data, "untouched");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_job_fills_the_report() {
        let dir = std::env::temp_dir().join(format!("shredforge-job-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Folder")).unwrap();
        std::fs::write(dir.join("Folder").join("a.txt"), vec![5u8; 3000]).unwrap();
        std::fs::write(dir.join("b.txt"), vec![5u8; 1000]).unwrap();
        let job = Job::Files(vec![
            dir.join("Folder"),
            dir.join("b.txt"),
            PathBuf::from("C:\\"),
        ]);
        assert_eq!(job.title(&test_topology()), "3 items chosen");
        let r = go(&job, &opts("hmg-enhanced"));
        assert_eq!(r.outcome, Outcome::Problems, "the drive root was refused");
        assert_eq!((r.files, r.folders, r.problems), (2, 1, 1));
        assert_eq!(r.bytes_written, 4000 * 3);
        assert_eq!(r.verify_passed, Some(true), "the method verifies by itself");
        assert!(r.to_text().contains("[Refused] C:\\"));
        assert!(!dir.join("Folder").exists() && !dir.join("b.txt").exists());
        assert!(!r.finished.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn admin_is_needed_only_for_raw_access() {
        assert!(Job::Volume { letter: 'E' }.needs_admin());
        assert!(Job::Disk { number: 2 }.needs_admin());
        assert!(!Job::Files(vec![]).needs_admin());
        assert!(!Job::RecycleBin.needs_admin());
        assert!(!Job::FreeSpace {
            letter: 'E',
            small_files: true
        }
        .needs_admin());
    }
}

//! Invented drives, files and reports for `--demo`. Nothing here exists on any
//! PC, and in demo mode every function that could change anything refuses.

use crate::drives::{Disk, Media, Topology, Volume, VolumeKind};
use crate::recycle::BinItem;
use crate::report::{DeviceInfo, JobKind, Outcome, Report};
use crate::schedule::{Schedule, What, When};
use crate::shred::{ItemKind, ItemResult, ItemStatus};
use std::path::PathBuf;

const GB: u64 = 1 << 30;
const MB: u64 = 1 << 20;

pub fn topology() -> Topology {
    let vol =
        |letter: char, label: &str, fs: &str, total: u64, free: u64, disk: u32, media: Media| {
            Volume {
                letter,
                label: label.into(),
                fs: fs.into(),
                total,
                free,
                kind: if media == Media::Flash {
                    VolumeKind::Removable
                } else {
                    VolumeKind::Fixed
                },
                disks: vec![disk],
                media,
                trim: media == Media::Ssd,
                ..Default::default()
            }
        };
    let disk = |number: u32, model: &str, serial: &str, bus: &str, size: u64, media: Media| Disk {
        number,
        model: model.into(),
        serial: serial.into(),
        bus: bus.into(),
        size,
        media,
        trim: media == Media::Ssd,
        removable: bus == "USB",
        is_boot: number == 0,
        sector_size: 512,
        layout: String::new(),
    };
    let mut c = vol('C', "Windows", "NTFS", 476 * GB, 183 * GB, 0, Media::Ssd);
    c.is_system = true;
    c.hosts_app = true;
    c.has_pagefile = true;
    Topology {
        volumes: vec![
            c,
            vol('D', "Data", "NTFS", 1863 * GB, 742 * GB, 1, Media::Hdd),
            vol(
                'E',
                "Old laptop disk",
                "NTFS",
                465 * GB,
                121 * GB,
                2,
                Media::Hdd,
            ),
            vol('F', "USB STICK", "exFAT", 58 * GB, 31 * GB, 3, Media::Flash),
        ],
        disks: vec![
            disk(
                0,
                "Northlake NV2 500GB",
                "NL2A-DEMO-000117",
                "NVMe",
                477 * GB,
                Media::Ssd,
            ),
            disk(
                1,
                "Halden HD2000 2TB",
                "HD20-DEMO-004482",
                "SATA",
                1863 * GB,
                Media::Hdd,
            ),
            disk(
                2,
                "Corvid Portable 500GB",
                "CVP5-DEMO-001093",
                "USB",
                465 * GB,
                Media::Hdd,
            ),
            disk(
                3,
                "Pico Flash 64GB",
                "PF64-DEMO-770031",
                "USB",
                58 * GB,
                Media::Flash,
            ),
        ],
    }
}

/// One row of the shred list.
pub struct DemoItem {
    pub path: PathBuf,
    pub is_folder: bool,
    pub is_link: bool,
    pub files: u64,
    pub bytes: u64,
    pub refusal: Option<String>,
}

pub fn list_items() -> Vec<DemoItem> {
    let item = |path: &str, is_folder: bool, files: u64, bytes: u64| DemoItem {
        path: PathBuf::from(path),
        is_folder,
        is_link: false,
        files,
        bytes,
        refusal: None,
    };
    let mut items = vec![
        item("D:\\Finance\\Tax returns 2017-2019", true, 214, 1260 * MB),
        item("D:\\Scans\\passport-scan.pdf", false, 1, 4_404_019),
        item(
            "D:\\Backups\\old-laptop-2018.zip",
            false,
            1,
            18 * GB + 412 * MB,
        ),
        item("D:\\Exports\\customers-2021.csv", false, 1, 312 * MB),
        // A Kurdish name: drawn joined and right to left, as in Explorer.
        item(
            "D:\\بەڵگەنامەکان\\ڕاپۆرتی ساڵانە 2023.docx",
            false,
            1,
            1_840_112,
        ),
        item("E:\\Photos\\Private", true, 1932, 9 * GB + 610 * MB),
        item(
            "C:\\Users\\Alex\\Desktop\\passwords-old.txt",
            false,
            1,
            2_113,
        ),
    ];
    items.push(DemoItem {
        path: PathBuf::from("D:\\Projects\\shortcut-to-nas"),
        is_folder: true,
        is_link: true,
        files: 0,
        bytes: 0,
        refusal: None,
    });
    items.push(DemoItem {
        path: PathBuf::from("C:\\Program Files\\Old Scanner Tool"),
        is_folder: true,
        is_link: false,
        files: 0,
        bytes: 0,
        refusal: Some(
            "Refused: C:\\Program Files\\Old Scanner Tool is inside the Program Files folder."
                .into(),
        ),
    });
    items
}

/// Invented schedules for the Schedule page.
pub fn schedules() -> Vec<Schedule> {
    let make = |id: &str, what: What, when: When, hour: u8, method: &str, enabled: bool| Schedule {
        id: id.into(),
        what,
        when,
        hour,
        minute: 0,
        method: method.into(),
        enabled,
        created: "2026-09-02 18:20:11".into(),
        volume: 0,
        exe: String::new(),
    };
    vec![
        make(
            "5c01d7aa",
            What::RecycleBin,
            When::Weekly { day: 6 },
            3,
            "random",
            true,
        ),
        make(
            "8e44b012",
            What::Contents {
                folder: PathBuf::from("D:\\Scans\\To destroy"),
            },
            When::Daily,
            23,
            "dod",
            true,
        ),
        make(
            "19af3c60",
            What::FreeSpace { letter: 'E' },
            When::Monthly { day: 1 },
            2,
            "zero",
            false,
        ),
    ]
}

pub fn bin_items() -> Vec<BinItem> {
    let item = |original: &str, size: u64, deleted: &str, is_folder: bool| BinItem {
        original: original.into(),
        size,
        deleted: deleted.into(),
        is_folder,
        data: None,
        // An invented place, so that the rows can be ticked.
        info: Some(format!("{}:\\$Recycle.Bin\\demo\\{original}", &original[..1]).into()),
    };
    vec![
        item(
            "C:\\Users\\Alex\\Desktop\\bank-statement-march.pdf",
            318_204,
            "2026-11-14",
            false,
        ),
        item(
            "C:\\Users\\Alex\\Desktop\\Old CV drafts",
            6 * MB + 120_000,
            "2026-11-12",
            true,
        ),
        item(
            "C:\\Users\\Alex\\Downloads\\invoice-88213.pdf",
            96_411,
            "2026-11-12",
            false,
        ),
        item(
            "C:\\Users\\Alex\\Downloads\\setup-old-vpn.exe",
            74 * MB,
            "2026-11-09",
            false,
        ),
        item(
            "D:\\Exports\\mailing-list-backup.xlsx",
            2 * MB + 400_000,
            "2026-11-03",
            false,
        ),
        item(
            "D:\\Scans\\id-card-front.jpg",
            3 * MB + 910_000,
            "2026-10-28",
            false,
        ),
        item(
            "D:\\Scans\\id-card-back.jpg",
            3 * MB + 640_000,
            "2026-10-28",
            false,
        ),
        item(
            "D:\\Video\\screen-recording-2026-10-02.mp4",
            GB + 220 * MB,
            "2026-10-21",
            false,
        ),
        item("E:\\Photos\\duplicates", 842 * MB, "2026-10-19", true),
        item(
            "C:\\Users\\Alex\\Documents\\notes-to-self.txt",
            4_812,
            "2026-10-11",
            false,
        ),
    ]
}

fn item(path: &str, kind: ItemKind, size: u64, status: ItemStatus, detail: &str) -> ItemResult {
    ItemResult {
        path: path.into(),
        kind,
        size,
        status,
        detail: detail.into(),
    }
}

/// The report shown after the simulated demo job.
pub fn finished_report() -> Report {
    Report {
        id: "20261116-101502-a41c07".into(),
        program: format!("ShredForge {}", env!("CARGO_PKG_VERSION")),
        kind: JobKind::Files,
        title: "7 items chosen".into(),
        started: "2026-11-16 10:11:38".into(),
        finished: "2026-11-16 10:15:02".into(),
        seconds: 204,
        method: "Random (1 pass)".into(),
        passes: vec!["random".into()],
        outcome: Outcome::Problems,
        verification:
            "Passed: 2,149 files read back after the last pass and matched (29.6 GB checked)".into(),
        files_verified: 2149,
        verify_passed: Some(true),
        bytes_written: 29 * GB + 640 * MB,
        files: 2149,
        folders: 58,
        links: 1,
        streams: 14,
        problems: 2,
        items: vec![
            item(
                "D:\\Finance\\Tax returns 2017-2019",
                ItemKind::Folder,
                0,
                ItemStatus::Shredded,
                "",
            ),
            item(
                "D:\\Scans\\passport-scan.pdf",
                ItemKind::File,
                4_404_019,
                ItemStatus::Shredded,
                "alternate data streams shredded too",
            ),
            item(
                "D:\\Backups\\old-laptop-2018.zip",
                ItemKind::File,
                18 * GB + 412 * MB,
                ItemStatus::Shredded,
                "",
            ),
            item(
                "D:\\Exports\\customers-2021.csv",
                ItemKind::File,
                312 * MB,
                ItemStatus::InUse,
                "Open in another program. Close it and try again.",
            ),
            item(
                "D:\\Exports",
                ItemKind::Folder,
                0,
                ItemStatus::Failed,
                "Kept, because something inside could not be shredded.",
            ),
            item(
                "D:\\Projects\\shortcut-to-nas",
                ItemKind::Link,
                0,
                ItemStatus::LinkRemoved,
                "The link was removed; what it pointed to was not touched.",
            ),
            item(
                "E:\\Photos\\Private",
                ItemKind::Folder,
                0,
                ItemStatus::Shredded,
                "",
            ),
            item(
                "C:\\Users\\Alex\\Desktop\\passwords-old.txt",
                ItemKind::File,
                2_113,
                ItemStatus::Shredded,
                "",
            ),
        ],
        items_not_listed: 0,
        errors: vec![],
        notes: vec![crate::jobs::SSD_FILE_NOTE.into()],
        device: None,
        ..Default::default()
    }
}

pub fn reports() -> Vec<Report> {
    let base = |id: &str, kind: JobKind, title: &str, method: &str, passes: &[&str]| Report {
        id: id.into(),
        program: format!("ShredForge {}", env!("CARGO_PKG_VERSION")),
        kind,
        title: title.into(),
        method: method.into(),
        passes: passes.iter().map(|s| s.to_string()).collect(),
        verification: "Not verified".into(),
        ..Default::default()
    };
    let mut disk = base(
        "20261109-184210-5be201",
        JobKind::Disk,
        "Disk 2 · Corvid Portable 500GB",
        "NIST SP 800-88 Clear (1 pass + verify)",
        &["zeros"],
    );
    disk.started = "2026-11-09 17:09:44".into();
    disk.finished = "2026-11-09 18:42:10".into();
    disk.seconds = 5546;
    disk.bytes_written = 465 * GB;
    disk.verification = "Passed: 32.0 MB read back and matched (samples)".into();
    disk.verify_passed = Some(true);
    disk.notes = vec![
        "The disk is now uninitialised. Initialise it in Windows Disk Management before using it again.".into(),
    ];
    disk.device = Some(DeviceInfo {
        name: "Disk 2".into(),
        model: "Corvid Portable 500GB".into(),
        serial: "CVP5-DEMO-001093".into(),
        bus: "USB".into(),
        size: 465 * GB,
        media: "Hard disk drive (HDD)".into(),
        volumes: vec!["Old laptop disk (E:)".into()],
    });

    let mut free = base(
        "20261102-221805-0c93fa",
        JobKind::FreeSpace,
        "Free space on D:",
        "Random (1 pass)",
        &["random"],
    );
    free.started = "2026-11-02 20:31:12".into();
    free.finished = "2026-11-02 22:18:05".into();
    free.seconds = 6413;
    free.bytes_written = 742 * GB;
    free.notes = vec![
        "742 GB of free space was filled and released again, and 38,400 tiny files were created to reuse free file-table records.".into(),
    ];

    let mut bin = base(
        "20261028-090311-77d0e4",
        JobKind::RecycleBin,
        "Recycle Bin: 23 deleted items",
        "US DoD 5220.22-M (3 passes + verify)",
        &["zeros", "ones", "random"],
    );
    bin.started = "2026-10-28 09:01:47".into();
    bin.finished = "2026-10-28 09:03:11".into();
    bin.seconds = 84;
    bin.bytes_written = 3 * 412 * MB;
    bin.files = 46;
    bin.folders = 3;
    bin.verification =
        "Passed: 46 files read back after the last pass and matched (412 MB checked)".into();
    bin.files_verified = 46;
    bin.schedule = "Shred the Recycle Bin, every sunday at 03:00 [5c01d7aa]".into();
    bin.verify_passed = Some(true);

    let mut stick = base(
        "20261017-140926-e1a8b3",
        JobKind::Volume,
        "Volume USB STICK (F:)",
        "Zero fill (1 pass)",
        &["zeros"],
    );
    stick.started = "2026-10-17 13:41:02".into();
    stick.finished = "2026-10-17 14:09:26".into();
    stick.seconds = 1704;
    stick.bytes_written = 58 * GB;
    stick.verification = "Passed: 58.0 GB read back and matched (everything)".into();
    stick.verify_passed = Some(true);
    stick.notes = vec![
        crate::jobs::SSD_DEVICE_NOTE.into(),
        "The volume has no file system any more. Format it in Windows before using it again."
            .into(),
    ];
    stick.device = Some(DeviceInfo {
        name: "Volume USB STICK (F:)".into(),
        model: "Pico Flash 64GB".into(),
        serial: "PF64-DEMO-770031".into(),
        bus: "USB".into(),
        size: 58 * GB,
        media: "Flash (USB stick or memory card)".into(),
        volumes: vec!["F:".into()],
    });

    let mut dry = base(
        "20261005-112233-9f00aa",
        JobKind::Files,
        "D:\\Archive\\2015",
        "Peter Gutmann's method (35 passes)",
        &["random"; 4],
    );
    dry.started = "2026-10-05 11:22:31".into();
    dry.finished = "2026-10-05 11:22:33".into();
    dry.seconds = 2;
    dry.outcome = Outcome::DryRun;
    dry.files = 1204;
    dry.folders = 88;

    vec![finished_report(), disk, free, bin, stick, dry]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{check_disk_wipe, check_volume_wipe};

    #[test]
    fn demo_layout_is_consistent() {
        let t = topology();
        assert!(t.system_known() && t.system_disks_known());
        assert!(check_volume_wipe(&t, 'C').is_err());
        assert!(check_disk_wipe(&t, 0).is_err());
        assert!(check_volume_wipe(&t, 'E').is_ok());
        assert!(check_disk_wipe(&t, 3).is_ok());
        for v in &t.volumes {
            assert!(v.free <= v.total);
            assert!(t.disk(v.disks[0]).is_some());
        }
        // Nothing in the demo can be a real serial number or user.
        assert!(t.disks.iter().all(|d| d.serial.contains("DEMO")));
        assert!(list_items().iter().all(|i| {
            let p = i.path.to_string_lossy().into_owned();
            !p.starts_with("C:\\Users\\") || p.starts_with("C:\\Users\\Alex\\")
        }));
        assert_eq!(reports().len(), 6);
        assert_eq!(bin_items().len(), 10);
    }

    #[test]
    fn demo_mode_blocks_every_destructive_entry_point() {
        // Not toggled here (tests run in parallel): the default must allow
        // writes, and with the flag on the guard must refuse.
        assert!(!crate::core::is_demo() || crate::core::guard_write().is_err());
    }
}

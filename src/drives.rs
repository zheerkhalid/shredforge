//! What drives this PC has: volumes, physical disks and how they relate.
//! Everything here only reads.

use crate::util::{from_wide, wide};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::Win32::System::IO::DeviceIoControl;

pub(crate) const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
pub(crate) const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const IOCTL_DISK_GET_DRIVE_LAYOUT_EX: u32 = 0x0007_0050;
pub(crate) const IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: u32 = 0x0007_00A0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Media {
    /// A spinning hard drive: overwriting in place works.
    Hdd,
    /// A solid-state drive: overwriting single files is not reliable.
    Ssd,
    /// A USB stick or memory card: flash, like an SSD but usually without TRIM.
    Flash,
    #[default]
    Unknown,
}

impl Media {
    pub fn label(self) -> &'static str {
        match self {
            Media::Hdd => "HDD",
            Media::Ssd => "SSD",
            Media::Flash => "Flash",
            Media::Unknown => "Unknown",
        }
    }
    /// Flash storage moves data around behind the scenes (wear levelling).
    pub fn is_flash(self) -> bool {
        matches!(self, Media::Ssd | Media::Flash)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VolumeKind {
    #[default]
    Fixed,
    Removable,
    Network,
    Optical,
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub letter: char,
    pub label: String,
    pub fs: String,
    pub total: u64,
    pub free: u64,
    pub kind: VolumeKind,
    /// The physical disks this volume lives on.
    pub disks: Vec<u32>,
    /// Windows is installed on this volume.
    pub is_system: bool,
    /// ShredForge is running from this volume.
    pub hosts_app: bool,
    pub has_pagefile: bool,
    /// The partition the firmware starts this PC from.
    pub is_boot: bool,
    /// The serial number Windows gave the volume when it was formatted.
    pub serial: u32,
    /// Where the volume lies: `(disk, first byte, length)`.
    pub extents: Vec<(u32, u64, u64)>,
    pub media: Media,
    /// The drive accepts TRIM.
    pub trim: bool,
}

impl Volume {
    pub fn title(&self) -> String {
        if self.label.is_empty() {
            format!("{}:", self.letter)
        } else {
            format!("{} ({}:)", self.label, self.letter)
        }
    }
    /// Why this volume cannot be wiped whole, if it cannot.
    pub fn protected_reason(&self) -> Option<&'static str> {
        if self.is_system {
            Some("Windows is installed here")
        } else if self.hosts_app {
            Some("ShredForge runs from here")
        } else if self.has_pagefile {
            Some("Holds a Windows paging file")
        } else if self.is_boot {
            Some("This PC starts from here")
        } else if matches!(self.kind, VolumeKind::Network | VolumeKind::Optical) {
            Some("Not a local disk volume")
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub number: u32,
    pub model: String,
    pub serial: String,
    /// `NVMe`, `SATA`, `USB`, …
    pub bus: String,
    pub size: u64,
    pub media: Media,
    pub trim: bool,
    pub removable: bool,
    /// The firmware starts this PC from this disk.
    pub is_boot: bool,
    pub sector_size: u32,
    /// The partition table in short (disk signature or GUID, and where the
    /// partitions are): tells two drives of the same model apart.
    pub layout: String,
}

impl Disk {
    pub fn title(&self) -> String {
        let model = if self.model.is_empty() {
            "Unknown model"
        } else {
            &self.model
        };
        format!("Disk {} · {model}", self.number)
    }
}

impl Disk {
    /// Is this the same drive, with the same partitions, as `other`?
    pub fn same_as(&self, other: &Disk) -> bool {
        self.number == other.number
            && self.size == other.size
            && self.model == other.model
            && self.serial == other.serial
            && self.layout == other.layout
    }
}

/// What a confirmation was given for: the disks involved and, for a volume,
/// the volume itself. Drive letters and disk numbers are handed out again
/// when a drive is unplugged, so on their own they do not say which drive the
/// user agreed to erase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub disks: Vec<Disk>,
    pub volume: Option<Volume>,
}

impl Identity {
    pub fn same_as(&self, other: &Identity) -> bool {
        let volumes = match (&self.volume, &other.volume) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.letter == b.letter
                    && a.serial == b.serial
                    && a.extents == b.extents
                    && a.total == b.total
            }
            _ => false,
        };
        volumes
            && self.disks.len() == other.disks.len()
            && self
                .disks
                .iter()
                .zip(&other.disks)
                .all(|(a, b)| a.same_as(b))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Topology {
    pub volumes: Vec<Volume>,
    pub disks: Vec<Disk>,
}

impl Topology {
    pub fn volume(&self, letter: char) -> Option<&Volume> {
        let letter = letter.to_ascii_uppercase();
        self.volumes.iter().find(|v| v.letter == letter)
    }
    pub fn disk(&self, number: u32) -> Option<&Disk> {
        self.disks.iter().find(|d| d.number == number)
    }
    /// The identity of a whole disk as listed now.
    pub fn disk_identity(&self, number: u32) -> Option<Identity> {
        Some(Identity {
            disks: vec![self.disk(number)?.clone()],
            volume: None,
        })
    }
    /// The identity of a volume and the disks it lies on.
    pub fn volume_identity(&self, letter: char) -> Option<Identity> {
        let v = self.volume(letter)?;
        Some(Identity {
            disks: v
                .disks
                .iter()
                .filter_map(|n| self.disk(*n))
                .cloned()
                .collect(),
            volume: Some(v.clone()),
        })
    }
    pub fn volumes_on_disk(&self, number: u32) -> Vec<&Volume> {
        self.volumes
            .iter()
            .filter(|v| v.disks.contains(&number))
            .collect()
    }
    /// Do we know which volume holds Windows?
    pub fn system_known(&self) -> bool {
        self.volumes.iter().any(|v| v.is_system)
    }
    /// Do we know which disk(s) the Windows volume is on?
    pub fn system_disks_known(&self) -> bool {
        self.volumes
            .iter()
            .filter(|v| v.is_system)
            .all(|v| !v.disks.is_empty())
    }
    /// Why this disk cannot be wiped, if it cannot.
    pub fn disk_protected_reason(&self, number: u32) -> Option<String> {
        crate::safety::check_disk_wipe(self, number).err().map(|_| {
            let vols = self.volumes_on_disk(number);
            if vols.iter().any(|v| v.is_system) {
                "Holds Windows".to_string()
            } else if vols.iter().any(|v| v.hosts_app) {
                "ShredForge runs from here".to_string()
            } else if vols.iter().any(|v| v.has_pagefile) {
                "Holds a Windows paging file".to_string()
            } else if self.disk(number).map(|d| d.is_boot).unwrap_or(false) {
                "This PC starts from this disk".to_string()
            } else {
                "Could not confirm it is safe".to_string()
            }
        })
    }
    /// The storage type under a path, from its drive letter.
    pub fn media_of(&self, path: &std::path::Path) -> Media {
        crate::util::drive_letter(path)
            .and_then(|l| self.volume(l))
            .map(|v| v.media)
            .unwrap_or(Media::Unknown)
    }

    /// Whether the drive under a path accepts TRIM.
    pub fn trim_of(&self, path: &std::path::Path) -> bool {
        crate::util::drive_letter(path)
            .and_then(|l| self.volume(l))
            .map(|v| v.trim)
            .unwrap_or(false)
    }

    /// Reads the real layout of this PC.
    pub fn real() -> Topology {
        let system_letter = std::env::var("SystemRoot")
            .or_else(|_| std::env::var("windir"))
            .ok()
            .and_then(|p| crate::util::drive_letter(std::path::Path::new(&p)));
        // Followed to the real place, in case the program was started through
        // a substituted drive letter or a link.
        let app_letter = std::env::current_exe()
            .ok()
            .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
            .and_then(|p| crate::util::drive_letter(&p));
        let pagefiles = pagefile_letters();
        let boot_disk = firmware_boot_disk();
        let boot_partition = system_partition_extents();

        let mut volumes = Vec::new();
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let mut v = read_volume(letter);
            v.is_system = Some(letter) == system_letter;
            v.hosts_app = Some(letter) == app_letter;
            v.has_pagefile = pagefiles.contains(&letter);
            v.is_boot = !boot_partition.is_empty() && v.extents == boot_partition;
            volumes.push(v);
        }

        let mut disks = Vec::new();
        let mut misses = 0;
        for n in 0..64u32 {
            match read_disk(n) {
                Some(mut d) => {
                    d.is_boot =
                        Some(n) == boot_disk || boot_partition.iter().any(|(disk, ..)| *disk == n);
                    disks.push(d);
                    misses = 0;
                }
                None => {
                    misses += 1;
                    if misses > 8 {
                        break;
                    }
                }
            }
        }
        // A volume's storage type is that of its disk when the direct query failed.
        for v in &mut volumes {
            if v.media == Media::Unknown {
                if let Some(d) = v
                    .disks
                    .first()
                    .and_then(|n| disks.iter().find(|d| d.number == *n))
                {
                    v.media = d.media;
                    v.trim = d.trim;
                }
            }
        }
        Topology { volumes, disks }
    }
}

fn pagefile_letters() -> Vec<char> {
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let Ok(key) =
        hklm.open_subkey("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management")
    else {
        return Vec::new();
    };
    let list: Vec<String> = key.get_value("ExistingPageFiles").unwrap_or_default();
    list.iter()
        .filter_map(|s| {
            let s = s.trim_start_matches("\\??\\");
            crate::util::drive_letter(std::path::Path::new(s))
        })
        .collect()
}

/// `multi(0)disk(0)rdisk(1)partition(2)` -> 1
fn firmware_boot_disk() -> Option<u32> {
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let key = hklm
        .open_subkey("SYSTEM\\CurrentControlSet\\Control")
        .ok()?;
    let arc: String = key.get_value("FirmwareBootDevice").ok()?;
    parse_arc_rdisk(&arc)
}

pub(crate) fn parse_arc_rdisk(arc: &str) -> Option<u32> {
    let lower = arc.to_lowercase();
    let at = lower.find("rdisk(")? + 6;
    let end = lower[at..].find(')')? + at;
    lower[at..end].parse().ok()
}

/// Where the partition the firmware starts from is. Windows Setup records it
/// as `\Device\HarddiskVolume1`; the disk number in `FirmwareBootDevice` is the
/// firmware's own count and need not be the one Windows uses.
fn system_partition_extents() -> Vec<(u32, u64, u64)> {
    let device: Option<String> = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey("SYSTEM\\Setup")
        .and_then(|k| k.get_value("SystemPartition"))
        .ok();
    device
        .filter(|d| d.starts_with("\\Device\\"))
        .and_then(|d| open_query(&format!("\\\\?\\GLOBALROOT{d}")))
        .map(|f| extents_of(&f))
        .unwrap_or_default()
}

/// The places on the physical disks behind an open volume.
pub(crate) fn extents_of(file: &File) -> Vec<(u32, u64, u64)> {
    let mut out = vec![0u8; 8 + 24 * 32];
    match ioctl(file, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut out) {
        Ok(n) => parse_extents(&out[..(n as usize).min(out.len())]),
        Err(_) => Vec::new(),
    }
}

/// `VOLUME_DISK_EXTENTS`: a count, then 24 bytes per extent.
pub(crate) fn parse_extents(b: &[u8]) -> Vec<(u32, u64, u64)> {
    if b.len() < 8 {
        return Vec::new();
    }
    (0..u32_at(b, 0) as usize)
        .map(|i| 8 + i * 24)
        .take_while(|at| at + 24 <= b.len())
        .map(|at| {
            (
                u32_at(b, at),
                i64_at(b, at + 8).max(0) as u64,
                i64_at(b, at + 16).max(0) as u64,
            )
        })
        .collect()
}

/// The partition table of an open disk, in the short form of [`Disk::layout`].
fn layout_of(file: &File) -> String {
    let mut out = vec![0u8; 48 + 144 * 256];
    match ioctl(file, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], &mut out) {
        Ok(n) => layout_text(&out[..(n as usize).min(out.len())]),
        Err(_) => String::new(),
    }
}

/// `DRIVE_LAYOUT_INFORMATION_EX`: style, partition count, the MBR signature or
/// the GPT disk GUID, then 144 bytes per partition from byte 48.
pub(crate) fn layout_text(b: &[u8]) -> String {
    if b.len() < 48 {
        return String::new();
    }
    let mut text = match u32_at(b, 0) {
        0 => format!("mbr:{:08x}", u32_at(b, 8)),
        1 => {
            let guid: String = b[8..24].iter().map(|x| format!("{x:02x}")).collect();
            format!("gpt:{guid}")
        }
        _ => return "raw".into(),
    };
    for i in 0..u32_at(b, 4) as usize {
        let at = 48 + i * 144;
        if at + 24 > b.len() {
            break;
        }
        let (start, len) = (i64_at(b, at + 8), i64_at(b, at + 16));
        if len > 0 {
            text.push_str(&format!(",{start:x}+{len:x}"));
        }
    }
    text
}

/// The serial number of the volume that holds `path`, 0 when unknown.
pub fn volume_serial(path: &std::path::Path) -> u32 {
    let Some(letter) = crate::util::drive_letter(path) else {
        return 0;
    };
    let root = wide(&format!("{letter}:\\"));
    let mut serial = 0u32;
    // SAFETY: a NUL-terminated root path and a plain out-value.
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            None,
            Some(&mut serial),
            None,
            None,
            None,
        )
    };
    if ok.is_ok() {
        serial
    } else {
        0
    }
}

/// Opens a device without asking for read or write access: enough for queries,
/// and it needs no administrator rights.
fn open_query(path: &str) -> Option<File> {
    std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .open(path)
        .ok()
}

pub(crate) fn ioctl(
    file: &File,
    code: u32,
    input: &[u8],
    output: &mut [u8],
) -> std::io::Result<u32> {
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            code,
            (!input.is_empty()).then_some(input.as_ptr() as *const c_void),
            input.len() as u32,
            (!output.is_empty()).then_some(output.as_mut_ptr() as *mut c_void),
            output.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
    Ok(returned)
}

fn u32_at(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

fn i64_at(buf: &[u8], at: usize) -> i64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&buf[at..at + 8]);
    i64::from_le_bytes(b)
}

fn property_query(id: u32) -> [u8; 12] {
    let mut q = [0u8; 12];
    q[..4].copy_from_slice(&id.to_le_bytes());
    q
}

struct DeviceFacts {
    model: String,
    serial: String,
    bus: u32,
    removable: bool,
}

fn ascii_at(buf: &[u8], offset: usize) -> String {
    if offset == 0 || offset >= buf.len() {
        return String::new();
    }
    let end = buf[offset..]
        .iter()
        .position(|b| *b == 0)
        .map(|n| offset + n)
        .unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[offset..end])
        .trim()
        .to_string()
}

fn device_facts(file: &File) -> Option<DeviceFacts> {
    let mut out = vec![0u8; 1024];
    let n = ioctl(
        file,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &property_query(0),
        &mut out,
    )
    .ok()? as usize;
    if n < 36 {
        return None;
    }
    let out = &out[..n];
    let vendor = ascii_at(out, u32_at(out, 12) as usize);
    let product = ascii_at(out, u32_at(out, 16) as usize);
    let model = if vendor.is_empty() || product.to_lowercase().starts_with(&vendor.to_lowercase()) {
        product
    } else {
        format!("{vendor} {product}")
    };
    Some(DeviceFacts {
        model: model.split_whitespace().collect::<Vec<_>>().join(" "),
        serial: ascii_at(out, u32_at(out, 24) as usize),
        bus: u32_at(out, 28),
        removable: out[10] != 0,
    })
}

fn bus_name(bus: u32) -> &'static str {
    match bus {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "FireWire",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD card",
        13 => "MMC",
        14 => "Virtual",
        15 => "Virtual disk",
        16 => "Storage Spaces",
        17 => "NVMe",
        _ => "",
    }
}

/// (storage type, TRIM supported)
fn media_facts(file: &File, facts: Option<&DeviceFacts>) -> (Media, bool) {
    let mut out = [0u8; 16];
    let seek = ioctl(
        file,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &property_query(7),
        &mut out,
    )
    .ok()
    .filter(|n| *n >= 9)
    .map(|_| out[8] != 0);
    let mut out = [0u8; 16];
    let trim = ioctl(
        file,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &property_query(8),
        &mut out,
    )
    .ok()
    .filter(|n| *n >= 9)
    .map(|_| out[8] != 0)
    .unwrap_or(false);
    let bus = facts.map(|f| f.bus).unwrap_or(0);
    let removable = facts.map(|f| f.removable).unwrap_or(false);
    let media = classify_media(seek, trim, bus, removable);
    (media, trim)
}

pub(crate) fn classify_media(
    seek_penalty: Option<bool>,
    trim: bool,
    bus: u32,
    removable: bool,
) -> Media {
    if matches!(bus, 12 | 13) || (bus == 7 && removable) {
        return Media::Flash;
    }
    if bus == 17 || trim {
        return Media::Ssd;
    }
    match seek_penalty {
        Some(true) => Media::Hdd,
        Some(false) => Media::Ssd,
        None => Media::Unknown,
    }
}

fn read_volume(letter: char) -> Volume {
    let root = wide(&format!("{letter}:\\"));
    let kind = match unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } {
        2 => VolumeKind::Removable,
        3 => VolumeKind::Fixed,
        4 => VolumeKind::Network,
        5 => VolumeKind::Optical,
        _ => VolumeKind::Other,
    };
    let mut v = Volume {
        letter,
        kind,
        ..Default::default()
    };
    if matches!(kind, VolumeKind::Network | VolumeKind::Optical) {
        return v;
    }
    let mut label = [0u16; 261];
    let mut fs = [0u16; 261];
    unsafe {
        if GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            Some(&mut label),
            Some(&mut v.serial),
            None,
            None,
            Some(&mut fs),
        )
        .is_ok()
        {
            v.label = from_wide(&label);
            v.fs = from_wide(&fs);
        }
        let (mut total, mut free) = (0u64, 0u64);
        if GetDiskFreeSpaceExW(
            PCWSTR(root.as_ptr()),
            None,
            Some(&mut total),
            Some(&mut free),
        )
        .is_ok()
        {
            v.total = total;
            v.free = free;
        }
    }
    if let Some(file) = open_query(&format!("\\\\.\\{letter}:")) {
        v.extents = extents_of(&file);
        for (disk, ..) in &v.extents {
            if !v.disks.contains(disk) {
                v.disks.push(*disk);
            }
        }
        let facts = device_facts(&file);
        let (media, trim) = media_facts(&file, facts.as_ref());
        v.media = media;
        v.trim = trim;
    }
    v
}

fn read_disk(number: u32) -> Option<Disk> {
    let file = open_query(&format!("\\\\.\\PhysicalDrive{number}"))?;
    Some(disk_facts(number, &file))
}

/// Everything known about the disk behind an open handle.
pub(crate) fn disk_facts(number: u32, file: &File) -> Disk {
    let mut d = Disk {
        number,
        sector_size: 512,
        layout: layout_of(file),
        ..Default::default()
    };
    let mut out = [0u8; 256];
    if let Ok(n) = ioctl(file, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut out) {
        if n >= 32 {
            let sector = u32_at(&out, 20);
            if sector.is_power_of_two() && sector >= 512 {
                d.sector_size = sector;
            }
            d.size = i64_at(&out, 24).max(0) as u64;
        }
    }
    let facts = device_facts(file);
    let (media, trim) = media_facts(file, facts.as_ref());
    d.media = media;
    d.trim = trim;
    if let Some(f) = facts {
        d.model = f.model;
        d.serial = f.serial;
        d.bus = bus_name(f.bus).to_string();
        d.removable = f.removable;
    }
    d
}

/// Whether Windows sends TRIM to drives when files are deleted (the
/// `DisableDeleteNotify` setting of `fsutil behavior`). `None` when the
/// setting cannot be read. Read-only.
pub fn windows_trim_enabled() -> Option<bool> {
    if crate::core::is_demo() {
        return Some(true);
    }
    let key = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(
            "SYSTEM\\CurrentControlSet\\Control\\FileSystem",
            winreg::enums::KEY_READ,
        )
        .ok()?;
    // Absent means the default, which is "TRIM on".
    Some(trim_setting_means_on(
        key.get_value::<u32, _>("DisableDeleteNotification").ok(),
    ))
}

/// `DisableDeleteNotification`: 0 or absent = TRIM on, anything else = off.
pub(crate) fn trim_setting_means_on(value: Option<u32>) -> bool {
    value.unwrap_or(0) == 0
}

/// The cluster size of the volume that holds `root` (`C:\`), or 4096.
pub fn cluster_size(root: &std::path::Path) -> u64 {
    let w = crate::util::wide_path(root);
    let (mut spc, mut bps) = (0u32, 0u32);
    let ok = unsafe {
        GetDiskFreeSpaceW(
            PCWSTR(w.as_ptr()),
            Some(&mut spc),
            Some(&mut bps),
            None,
            None,
        )
    }
    .is_ok();
    let size = spc as u64 * bps as u64;
    if ok && size.is_power_of_two() && (512..=2 * 1024 * 1024).contains(&size) {
        size
    } else {
        4096
    }
}

/// Free bytes available on the volume that holds `dir`.
pub fn free_bytes(dir: &std::path::Path) -> Option<u64> {
    let w = crate::util::wide_path(dir);
    let mut free = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), None, None) }
        .ok()
        .map(|_| free)
}

/// An invented layout for unit tests: C = Windows on disk 0, D = the program
/// on disk 1, E = data on disk 2, F = a USB stick on disk 3, N = network.
#[cfg(test)]
pub fn test_topology() -> Topology {
    let vol = |letter: char, disk: Option<u32>, kind: VolumeKind, media: Media| Volume {
        letter,
        label: format!("Vol{letter}"),
        fs: "NTFS".into(),
        total: 500 << 30,
        free: 200 << 30,
        kind,
        disks: disk.into_iter().collect(),
        media,
        ..Default::default()
    };
    let disk = |number: u32, model: &str, media: Media| Disk {
        number,
        model: model.into(),
        serial: format!("TEST{number:04}"),
        bus: "SATA".into(),
        size: 500 << 30,
        media,
        sector_size: 512,
        ..Default::default()
    };
    let mut c = vol('C', Some(0), VolumeKind::Fixed, Media::Ssd);
    c.is_system = true;
    c.has_pagefile = true;
    let mut d = vol('D', Some(1), VolumeKind::Fixed, Media::Hdd);
    d.hosts_app = true;
    Topology {
        volumes: vec![
            c,
            d,
            vol('E', Some(2), VolumeKind::Fixed, Media::Hdd),
            vol('F', Some(3), VolumeKind::Removable, Media::Flash),
            vol('N', None, VolumeKind::Network, Media::Unknown),
        ],
        disks: vec![
            disk(0, "Test SSD", Media::Ssd),
            disk(1, "Test HDD A", Media::Hdd),
            disk(2, "Test HDD B", Media::Hdd),
            disk(3, "Test Stick", Media::Flash),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_classification() {
        assert_eq!(classify_media(Some(true), false, 11, false), Media::Hdd);
        assert_eq!(classify_media(Some(false), true, 11, false), Media::Ssd);
        assert_eq!(classify_media(None, false, 17, false), Media::Ssd);
        assert_eq!(classify_media(None, false, 7, true), Media::Flash);
        assert_eq!(classify_media(Some(true), false, 7, false), Media::Hdd);
        assert_eq!(classify_media(None, false, 12, false), Media::Flash);
        assert_eq!(classify_media(None, false, 11, false), Media::Unknown);
        assert!(Media::Ssd.is_flash() && Media::Flash.is_flash() && !Media::Hdd.is_flash());
    }

    #[test]
    fn trim_setting_and_lookup() {
        assert!(trim_setting_means_on(None));
        assert!(trim_setting_means_on(Some(0)));
        assert!(!trim_setting_means_on(Some(1)));
        // Reading the real setting never fails loudly.
        let _ = windows_trim_enabled();
        let t = test_topology();
        assert!(!t.trim_of(std::path::Path::new("Q:\\nowhere")));
        for v in &t.volumes {
            let p = format!("{}:\\x", v.letter);
            assert_eq!(t.trim_of(std::path::Path::new(&p)), v.trim);
        }
    }

    #[test]
    fn a_swapped_twin_is_not_the_confirmed_drive() {
        let mut t = test_topology();
        t.disks[2].layout = "mbr:11111111,100000+1000".into();
        t.volumes[2].serial = 7;
        let disk = t.disk_identity(2).unwrap();
        let volume = t.volume_identity('e').unwrap();
        assert!(disk.same_as(&t.disk_identity(2).unwrap()));
        assert!(volume.same_as(&t.volume_identity('E').unwrap()));
        assert!(!disk.same_as(&t.disk_identity(3).unwrap()));
        // The free space changes all the time and says nothing.
        t.volumes[2].free -= 1000;
        assert!(volume.same_as(&t.volume_identity('E').unwrap()));
        // Same model, size and serial number, other partition table.
        t.disks[2].layout = "mbr:22222222,100000+1000".into();
        assert!(!disk.same_as(&t.disk_identity(2).unwrap()));
        assert!(!volume.same_as(&t.volume_identity('E').unwrap()));
        assert!(t.disk_identity(42).is_none());
    }

    #[test]
    fn layouts_and_extents_are_decoded() {
        let mut b = vec![0u8; 48 + 2 * 144];
        b[4..8].copy_from_slice(&2u32.to_le_bytes());
        b[8..12].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        b[48 + 8..48 + 16].copy_from_slice(&0x10_0000i64.to_le_bytes());
        b[48 + 16..48 + 24].copy_from_slice(&0x2000i64.to_le_bytes());
        assert_eq!(layout_text(&b), "mbr:12345678,100000+2000");
        b[0] = 1;
        assert!(layout_text(&b).starts_with("gpt:78563412"));
        b[0] = 2;
        assert_eq!(layout_text(&b), "raw");
        assert_eq!(layout_text(&b[..20]), "");

        let mut e = vec![0u8; 8 + 24];
        e[0] = 3; // More than there is room for.
        e[8..12].copy_from_slice(&5u32.to_le_bytes());
        e[16..24].copy_from_slice(&4096i64.to_le_bytes());
        e[24..32].copy_from_slice(&8192i64.to_le_bytes());
        assert_eq!(parse_extents(&e), [(5, 4096, 8192)]);
        assert!(parse_extents(&[]).is_empty());
    }

    #[test]
    fn arc_paths() {
        assert_eq!(
            parse_arc_rdisk("multi(0)disk(0)rdisk(1)partition(2)"),
            Some(1)
        );
        assert_eq!(
            parse_arc_rdisk("MULTI(0)DISK(0)RDISK(0)PARTITION(1)"),
            Some(0)
        );
        assert_eq!(parse_arc_rdisk("ramdisk"), None);
    }

    #[test]
    fn topology_lookups() {
        let t = test_topology();
        assert_eq!(t.volume('c').unwrap().letter, 'C');
        assert_eq!(t.volumes_on_disk(2).len(), 1);
        assert!(t.system_known() && t.system_disks_known());
        assert_eq!(t.media_of(std::path::Path::new("E:\\x\\y.txt")), Media::Hdd);
        assert_eq!(
            t.media_of(std::path::Path::new("\\\\nas\\x\\y.txt")),
            Media::Unknown
        );
        assert_eq!(t.disk_protected_reason(0).as_deref(), Some("Holds Windows"));
        assert_eq!(t.disk_protected_reason(2), None);
        assert_eq!(
            t.volume('C').unwrap().protected_reason(),
            Some("Windows is installed here")
        );
        assert_eq!(t.volume('E').unwrap().protected_reason(), None);
    }

    /// Reading the real layout must not fail or need administrator rights, and
    /// must always find the volume Windows is on.
    #[test]
    fn real_topology_finds_the_system_volume() {
        let t = Topology::real();
        assert!(t.system_known());
        let sys = t.volumes.iter().find(|v| v.is_system).unwrap();
        assert!(sys.total > 0);
        assert!(crate::safety::check_volume_wipe(&t, sys.letter).is_err());
        for d in &sys.disks {
            assert!(crate::safety::check_disk_wipe(&t, *d).is_err());
        }
        assert!(cluster_size(std::path::Path::new(&format!("{}:\\", sys.letter))) >= 512);
    }
}

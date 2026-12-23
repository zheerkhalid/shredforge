//! Real volumes and physical disks as [`BlockDevice`]s.
//!
//! Opening one of these is the last step before real data is destroyed, so the
//! refusal rules are checked again here against a freshly read drive layout,
//! whatever the caller already checked.
//!
//! NOTE: this file is only ever exercised on real hardware. The wipe and
//! verification logic it feeds is tested through image files in `device.rs`.

use crate::core::{guard_write, io_message, Fail};
use crate::device::{file_read_exact_at, file_write_all_at, BlockDevice};
use crate::drives::{
    disk_facts, extents_of, ioctl, Identity, Topology, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
};
use crate::safety;
use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt;

const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
const FSCTL_ALLOW_EXTENDED_DASD_IO: u32 = 0x0009_0083;
const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_405C;
const IOCTL_DISK_UPDATE_PROPERTIES: u32 = 0x0007_0140;

pub struct RawDevice {
    file: File,
    len: u64,
    sector: u32,
    /// Locked volume handles, kept open so nothing remounts during the wipe.
    _locks: Vec<File>,
    is_disk: bool,
}

fn open_rw(path: &str) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(3)
        .open(path)
}

fn lock_and_dismount(letter: char) -> Result<File, Fail> {
    let file = open_rw(&format!("\\\\.\\{letter}:")).map_err(|e| {
        if crate::core::is_access_denied(&e) {
            Fail::Error(format!(
                "Drive {letter}: could not be opened. Wiping a volume needs administrator rights."
            ))
        } else {
            Fail::Error(format!(
                "Drive {letter}: could not be opened: {}",
                io_message(&e)
            ))
        }
    })?;
    let mut locked = false;
    for _ in 0..10 {
        if ioctl(&file, FSCTL_LOCK_VOLUME, &[], &mut []).is_ok() {
            locked = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    if !locked {
        return Err(Fail::Error(format!(
            "Drive {letter}: is in use. Close every program and Explorer window that uses it, then try again."
        )));
    }
    ioctl(&file, FSCTL_DISMOUNT_VOLUME, &[], &mut []).map_err(|e| {
        Fail::Error(format!(
            "Drive {letter}: could not be dismounted: {}",
            io_message(&e)
        ))
    })?;
    let _ = ioctl(&file, FSCTL_ALLOW_EXTENDED_DASD_IO, &[], &mut []);
    Ok(file)
}

fn length_of(file: &File) -> io::Result<u64> {
    let mut out = [0u8; 8];
    ioctl(file, IOCTL_DISK_GET_LENGTH_INFO, &[], &mut out)?;
    Ok(i64::from_le_bytes(out).max(0) as u64)
}

fn sector_of(file: &File) -> u32 {
    let mut out = [0u8; 256];
    match ioctl(file, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut out) {
        Ok(n) if n >= 24 => {
            let s = u32::from_le_bytes([out[20], out[21], out[22], out[23]]);
            if s.is_power_of_two() && (512..=65536).contains(&s) {
                s
            } else {
                512
            }
        }
        _ => 512,
    }
}

impl RawDevice {
    /// Locks, dismounts and opens a volume for overwriting.
    /// `expected` is what the user agreed to erase.
    pub fn open_volume(letter: char, expected: &Identity) -> Result<RawDevice, Fail> {
        guard_write()?;
        let topo = Topology::real();
        safety::check_volume_wipe(&topo, letter)?;
        let letter = letter.to_ascii_uppercase();
        safety::check_same(expected, topo.volume_identity(letter).as_ref())?;
        let file = lock_and_dismount(letter)?;
        // The letter could have moved since: ask the locked volume itself.
        let place = extents_of(&file);
        if expected.volume.as_ref().map(|v| &v.extents) != Some(&place) {
            return Err(Fail::Refused(safety::CHANGED.into()));
        }
        let len = length_of(&file).map_err(|e| {
            Fail::Error(format!(
                "Could not read the size of {letter}: {}",
                io_message(&e)
            ))
        })?;
        let sector = sector_of(&file);
        Ok(RawDevice {
            file,
            len,
            sector,
            _locks: Vec::new(),
            is_disk: false,
        })
    }

    /// Locks and dismounts every lettered volume on the disk, then opens the
    /// disk itself for overwriting.
    /// `expected` is what the user agreed to erase.
    pub fn open_disk(number: u32, expected: &Identity) -> Result<RawDevice, Fail> {
        guard_write()?;
        let topo = Topology::real();
        safety::check_disk_wipe(&topo, number)?;
        safety::check_same(expected, topo.disk_identity(number).as_ref())?;
        let mut locks = Vec::new();
        for v in topo.volumes_on_disk(number) {
            // Each volume is checked on its own as well.
            safety::check_volume_wipe(&topo, v.letter)?;
            locks.push(lock_and_dismount(v.letter)?);
        }
        let file = open_rw(&format!("\\\\.\\PhysicalDrive{number}")).map_err(|e| {
            if crate::core::is_access_denied(&e) {
                Fail::Error(format!(
                    "Disk {number} could not be opened. Wiping a disk needs administrator rights."
                ))
            } else {
                Fail::Error(format!(
                    "Disk {number} could not be opened: {}",
                    io_message(&e)
                ))
            }
        })?;
        // The last look before the first write, on the very handle that writes.
        let now = Identity {
            disks: vec![disk_facts(number, &file)],
            volume: None,
        };
        safety::check_same(expected, Some(&now))?;
        let len = length_of(&file).map_err(|e| {
            Fail::Error(format!(
                "Could not read the size of disk {number}: {}",
                io_message(&e)
            ))
        })?;
        let sector = sector_of(&file);
        let dev = RawDevice {
            file,
            len,
            sector,
            _locks: locks,
            is_disk: true,
        };
        // Remove the partition tables first (the first and last megabyte), so
        // Windows lets go of volumes without a drive letter before the long pass.
        let zeros = vec![0u8; 1024 * 1024];
        if len >= 4 * 1024 * 1024 {
            let tail = (len - zeros.len() as u64) / sector as u64 * sector as u64;
            file_write_all_at(&dev.file, 0, &zeros)
                .and_then(|_| file_write_all_at(&dev.file, tail, &zeros[..(len - tail) as usize]))
                .map_err(|e| {
                    Fail::Error(format!(
                        "Disk {number} could not be written: {} Its partition table may already be gone.",
                        io_message(&e)
                    ))
                })?;
            let _ = dev.file.sync_all();
            let _ = ioctl(&dev.file, IOCTL_DISK_UPDATE_PROPERTIES, &[], &mut []);
        }
        Ok(dev)
    }

    /// Tells Windows to look at the device again after the wipe.
    pub fn finish(&self) {
        if self.is_disk {
            let _ = ioctl(&self.file, IOCTL_DISK_UPDATE_PROPERTIES, &[], &mut []);
        }
    }
}

impl BlockDevice for RawDevice {
    fn len(&self) -> u64 {
        self.len
    }
    fn sector_size(&self) -> u32 {
        self.sector
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        file_read_exact_at(&self.file, offset, buf)
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<()> {
        if offset + buf.len() as u64 > self.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "write past the end of the device",
            ));
        }
        file_write_all_at(&self.file, offset, buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.sync_all()
    }
}

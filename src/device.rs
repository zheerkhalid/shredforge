//! Whole-device wiping over an abstract block device.
//!
//! The engine only ever sees the [`BlockDevice`] trait. Real volumes and disks
//! implement it in `raw.rs`; tests and the self-test use [`ImageDevice`] (a
//! plain file) and [`MemDevice`], so the wipe and verification logic is
//! exercised without touching a real drive.

use crate::core::{io_message, Control, Fail, Progress, Verify};
use crate::method::{Method, PassWriter};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io;
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
/// Open the name itself. Without this, Windows follows a symbolic link and the
/// write lands on the target.
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

pub trait BlockDevice: Send {
    /// Size in bytes.
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Reads and writes must start and end on a multiple of this.
    fn sector_size(&self) -> u32;
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<()>;
    fn flush(&mut self) -> io::Result<()>;
}

/// A disk image in an ordinary file.
pub struct ImageDevice {
    file: File,
    len: u64,
    sector: u32,
}

impl ImageDevice {
    pub fn open(path: &Path) -> io::Result<ImageDevice> {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to follow a link; a disk image wipe needs the file itself",
            ));
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let len = file.metadata()?.len();
        Ok(ImageDevice {
            file,
            len,
            sector: 512,
        })
    }
}

pub(crate) fn file_read_exact_at(
    file: &File,
    mut offset: u64,
    mut buf: &mut [u8],
) -> io::Result<()> {
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "read past the end of the device",
                ))
            }
            Ok(n) => {
                offset += n as u64;
                buf = &mut buf[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub(crate) fn file_write_all_at(file: &File, mut offset: u64, mut buf: &[u8]) -> io::Result<()> {
    while !buf.is_empty() {
        match file.seek_write(buf, offset) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "the device accepted no data",
                ))
            }
            Ok(n) => {
                offset += n as u64;
                buf = &buf[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl BlockDevice for ImageDevice {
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

/// A device in memory, with optional faults, for tests and the demo.
pub struct MemDevice {
    pub data: Vec<u8>,
    pub sector: u32,
    /// Writes that touch this byte range are silently dropped (a drive that lies).
    pub ignore_writes: Option<std::ops::Range<u64>>,
    /// Writes that touch this byte range fail (a bad sector).
    pub fail_writes: Option<std::ops::Range<u64>>,
    pub flushes: u32,
}

impl MemDevice {
    pub fn new(data: Vec<u8>) -> MemDevice {
        MemDevice {
            data,
            sector: 512,
            ignore_writes: None,
            fail_writes: None,
            flushes: 0,
        }
    }
}

fn overlaps(range: &Option<std::ops::Range<u64>>, offset: u64, len: usize) -> bool {
    match range {
        Some(r) => offset < r.end && offset + len as u64 > r.start,
        None => false,
    }
}

impl BlockDevice for MemDevice {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }
    fn sector_size(&self) -> u32 {
        self.sector
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let (o, n) = (offset as usize, buf.len());
        if o + n > self.data.len() {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "past the end"));
        }
        buf.copy_from_slice(&self.data[o..o + n]);
        Ok(())
    }
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<()> {
        let (o, n) = (offset as usize, buf.len());
        let s = self.sector as u64;
        if !offset.is_multiple_of(s) || !(n as u64).is_multiple_of(s) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unaligned write",
            ));
        }
        if o + n > self.data.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "past the end"));
        }
        if overlaps(&self.fail_writes, offset, n) {
            return Err(io::Error::from_raw_os_error(1117));
        }
        if overlaps(&self.ignore_writes, offset, n) {
            return Ok(());
        }
        self.data[o..o + n].copy_from_slice(buf);
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        Ok(())
    }
}

/// The result of reading the last pass back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyOutcome {
    pub mode: Verify,
    pub bytes_checked: u64,
    /// Bytes read back that did not hold what the last pass wrote.
    pub mismatched_bytes: u64,
    /// Offset of the first difference.
    pub first_mismatch: Option<u64>,
    /// Chunks that could not be read back at all.
    pub unreadable_chunks: u64,
}

impl VerifyOutcome {
    pub fn passed(&self) -> bool {
        self.mode != Verify::None && self.mismatched_bytes == 0 && self.unreadable_chunks == 0
    }

    pub fn describe(&self) -> String {
        use crate::util::human_size;
        match self.mode {
            Verify::None => "Not verified".into(),
            _ if self.passed() => format!(
                "Passed: {} read back and matched ({})",
                human_size(self.bytes_checked),
                if self.mode == Verify::Full {
                    "everything"
                } else {
                    "samples"
                }
            ),
            _ => format!(
                "FAILED: {} of {} read back did not match{}{}",
                human_size(self.mismatched_bytes),
                human_size(self.bytes_checked),
                self.first_mismatch
                    .map(|o| format!(", first at byte {o}"))
                    .unwrap_or_default(),
                if self.unreadable_chunks > 0 {
                    format!(", {} unreadable area(s)", self.unreadable_chunks)
                } else {
                    String::new()
                }
            ),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WipeOutcome {
    pub bytes_written: u64,
    pub passes_done: u32,
    /// Bytes that could not be written (bad sectors), counted over all passes.
    pub bytes_failed: u64,
    pub verify: VerifyOutcome,
    pub errors: Vec<String>,
}

const CHUNK: usize = 1024 * 1024;
const SAMPLE: usize = 64 * 1024;
const SAMPLE_COUNT: u64 = 512;
/// Give up when this many separate areas cannot be written.
const MAX_BAD_AREAS: usize = 256;

/// Overwrites the whole device with every pass of `method`, flushing after each
/// pass, then reads the last pass back as asked.
pub fn wipe_device(
    dev: &mut dyn BlockDevice,
    name: &str,
    method: &Method,
    verify: Verify,
    ctl: &Control,
    progress: &mut dyn FnMut(&Progress),
) -> Result<WipeOutcome, Fail> {
    let len = dev.len();
    let sector = dev.sector_size().max(1) as usize;
    if len == 0 {
        return Err(Fail::Error("The device reports a size of zero.".into()));
    }
    if method.passes.is_empty() {
        return Err(Fail::Error("The method has no passes.".into()));
    }
    let chunk = CHUNK.div_ceil(sector) * sector;
    let passes = method.passes.len() as u32;
    let verify_bytes = match verify {
        Verify::None => 0,
        Verify::Full => len,
        Verify::Sample => sample_offsets(len, sector).len() as u64 * SAMPLE as u64,
    };
    let total = len * passes as u64 + verify_bytes;
    let mut out = WipeOutcome::default();
    let mut buf = vec![0u8; chunk];
    let mut p = Progress {
        item: name.to_string(),
        passes,
        total,
        items_total: 1,
        ..Default::default()
    };
    let mut last_writer = None;

    for (i, pass) in method.passes.iter().enumerate() {
        let writer = PassWriter::new(pass);
        p.phase = "Overwriting".into();
        p.pass = i as u32 + 1;
        p.pass_label = pass.label();
        let mut offset = 0u64;
        while offset < len {
            ctl.checkpoint()?;
            let n = ((len - offset) as usize).min(chunk);
            // The tail of a device is a whole number of sectors; an image file
            // might not be, so the last write is rounded down and finished below.
            let aligned = n / sector * sector;
            let n = if aligned == 0 { n } else { aligned };
            writer.fill(offset, &mut buf[..n]);
            if let Err(e) = dev.write_at(offset, &buf[..n]) {
                // Retry sector by sector so one bad sector does not hide its neighbours.
                let mut failed = 0u64;
                let step = sector.min(n);
                let mut k = 0;
                while k < n {
                    let m = step.min(n - k);
                    if dev.write_at(offset + k as u64, &buf[k..k + m]).is_err() {
                        failed += m as u64;
                    }
                    k += m;
                }
                if failed > 0 {
                    out.bytes_failed += failed;
                    out.errors.push(format!(
                        "Pass {}: {} could not be written at byte {offset}: {}",
                        i + 1,
                        crate::util::human_size(failed),
                        io_message(&e)
                    ));
                    if out.errors.len() > MAX_BAD_AREAS {
                        return Err(Fail::Error(format!(
                            "Stopped: more than {MAX_BAD_AREAS} areas of the device could not be written. Last error: {}",
                            io_message(&e)
                        )));
                    }
                }
                out.bytes_written += n as u64 - failed;
            } else {
                out.bytes_written += n as u64;
            }
            offset += n as u64;
            p.done = len * i as u64 + offset;
            progress(&p);
        }
        dev.flush()
            .map_err(|e| Fail::Error(format!("Flushing the device failed: {}", io_message(&e))))?;
        out.passes_done = i as u32 + 1;
        last_writer = Some(writer);
    }

    out.verify.mode = verify;
    if verify != Verify::None {
        let writer = last_writer.expect("at least one pass");
        p.phase = "Verifying".into();
        p.pass_label = String::new();
        let base = len * passes as u64;
        let mut expect = vec![0u8; chunk];
        let mut check = |dev: &mut dyn BlockDevice,
                         offset: u64,
                         n: usize,
                         out: &mut WipeOutcome,
                         buf: &mut [u8]| {
            writer.fill(offset, &mut expect[..n]);
            match dev.read_at(offset, &mut buf[..n]) {
                Ok(()) => {
                    out.verify.bytes_checked += n as u64;
                    if buf[..n] != expect[..n] {
                        let mut bad = 0u64;
                        for k in 0..n {
                            if buf[k] != expect[k] {
                                bad += 1;
                                if out.verify.first_mismatch.is_none() {
                                    out.verify.first_mismatch = Some(offset + k as u64);
                                }
                            }
                        }
                        out.verify.mismatched_bytes += bad;
                    }
                }
                Err(_) => out.verify.unreadable_chunks += 1,
            }
        };
        match verify {
            Verify::Full => {
                let mut offset = 0u64;
                while offset < len {
                    ctl.checkpoint()?;
                    let n = ((len - offset) as usize).min(chunk);
                    let aligned = n / sector * sector;
                    let n = if aligned == 0 { n } else { aligned };
                    check(dev, offset, n, &mut out, &mut buf);
                    offset += n as u64;
                    p.done = base + offset;
                    progress(&p);
                }
            }
            Verify::Sample => {
                for (k, offset) in sample_offsets(len, sector).into_iter().enumerate() {
                    ctl.checkpoint()?;
                    let n = ((len - offset) as usize).min(SAMPLE);
                    check(dev, offset, n, &mut out, &mut buf);
                    p.done = base + (k as u64 + 1) * SAMPLE as u64;
                    progress(&p);
                }
            }
            Verify::None => {}
        }
    }
    p.done = total;
    progress(&p);
    Ok(out)
}

/// Sector-aligned offsets of the samples to read back: the start, the end and
/// evenly spread positions in between.
fn sample_offsets(len: u64, sector: usize) -> Vec<u64> {
    let sample = SAMPLE as u64;
    let s = sector as u64;
    if len <= sample * SAMPLE_COUNT {
        // Small device: the samples would cover it anyway.
        return (0..len.div_ceil(sample)).map(|i| i * sample).collect();
    }
    let last = (len - sample) / s * s;
    let mut v: Vec<u64> = (0..SAMPLE_COUNT)
        .map(|i| {
            let pos = (last as u128 * i as u128 / (SAMPLE_COUNT - 1) as u128) as u64;
            pos / s * s
        })
        .collect();
    v.dedup();
    v
}

/// Does `needle` occur anywhere on the device? Used by tests and the self-test
/// to prove old data is gone.
pub fn device_contains(dev: &mut dyn BlockDevice, needle: &[u8]) -> io::Result<bool> {
    let len = dev.len();
    let mut buf = vec![0u8; CHUNK + needle.len()];
    let mut carry = 0usize;
    let mut offset = 0u64;
    while offset < len {
        let n = ((len - offset) as usize).min(CHUNK);
        dev.read_at(offset, &mut buf[carry..carry + n])?;
        let hay = &buf[..carry + n];
        if hay.windows(needle.len()).any(|w| w == needle) {
            return Ok(true);
        }
        let keep = needle.len().saturating_sub(1).min(hay.len());
        let start = hay.len() - keep;
        buf.copy_within(start..start + keep, 0);
        carry = keep;
        offset += n as u64;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::method::Pass;

    const SECRET: &[u8] = b"TOP-SECRET-PAYROLL-2019";

    fn secret_data(len: usize) -> Vec<u8> {
        SECRET.iter().copied().cycle().take(len).collect()
    }

    fn method(passes: Vec<Pass>) -> Method {
        Method {
            id: "t".into(),
            name: "t".into(),
            summary: String::new(),
            passes,
            verify: false,
        }
    }

    fn run(dev: &mut dyn BlockDevice, m: &Method, v: Verify) -> Result<WipeOutcome, Fail> {
        wipe_device(dev, "test", m, v, &Control::new(), &mut |_| {})
    }

    #[test]
    fn zero_pass_leaves_only_zeros_and_verifies() {
        let mut dev = MemDevice::new(secret_data(3 * 1024 * 1024 + 512 * 7));
        assert!(device_contains(&mut dev, SECRET).unwrap());
        let out = run(&mut dev, &method(vec![Pass::Zeros]), Verify::Full).unwrap();
        assert!(dev.data.iter().all(|b| *b == 0));
        assert_eq!(out.bytes_written, dev.len());
        assert_eq!(out.passes_done, 1);
        assert!(out.verify.passed());
        assert_eq!(out.verify.bytes_checked, dev.len());
        assert!(dev.flushes >= 1);
        assert!(!device_contains(&mut dev, SECRET).unwrap());
    }

    #[test]
    fn random_pass_removes_old_data_and_verifies_against_the_stream() {
        let mut dev = MemDevice::new(secret_data(2 * 1024 * 1024));
        let out = run(
            &mut dev,
            &Method::resolve("random", "").unwrap(),
            Verify::Full,
        )
        .unwrap();
        assert!(out.verify.passed(), "{:?}", out.verify);
        assert!(!device_contains(&mut dev, SECRET).unwrap());
        assert!(!device_contains(&mut dev, &[0u8; 64]).unwrap());
    }

    #[test]
    fn multi_pass_ends_with_the_last_pattern_and_flushes_every_pass() {
        let mut dev = MemDevice::new(secret_data(1024 * 1024 + 4096));
        let m = method(vec![
            Pass::Random,
            Pass::Ones,
            Pass::Pattern(vec![0x92, 0x49, 0x24]),
        ]);
        let mut seen = Vec::new();
        let out = wipe_device(
            &mut dev,
            "x",
            &m,
            Verify::Sample,
            &Control::new(),
            &mut |p| {
                if seen.last() != Some(&(p.phase.clone(), p.pass)) {
                    seen.push((p.phase.clone(), p.pass));
                }
                assert!(p.done <= p.total);
            },
        )
        .unwrap();
        assert_eq!(dev.flushes, 3);
        assert_eq!(out.bytes_written, dev.len() * 3);
        assert_eq!(&dev.data[..6], &[0x92, 0x49, 0x24, 0x92, 0x49, 0x24]);
        let n = dev.data.len();
        assert_eq!(dev.data[n - 1], [0x92, 0x49, 0x24][(n - 1) % 3]);
        assert!(out.verify.passed());
        let phases: Vec<&str> = seen.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            phases,
            ["Overwriting", "Overwriting", "Overwriting", "Verifying"]
        );
    }

    #[test]
    fn verification_catches_a_device_that_ignores_writes() {
        let mut dev = MemDevice::new(secret_data(2 * 1024 * 1024));
        dev.ignore_writes = Some(1_500_000..1_500_100);
        let out = run(&mut dev, &method(vec![Pass::Zeros]), Verify::Full).unwrap();
        assert!(!out.verify.passed());
        assert!(out.verify.mismatched_bytes > 0);
        let first = out.verify.first_mismatch.unwrap();
        assert!((1024 * 1024..2 * 1024 * 1024).contains(&first));
        assert!(out.verify.describe().starts_with("FAILED"));
        // Without verification the same fault goes unnoticed: that is why it is offered.
        let mut dev = MemDevice::new(secret_data(2 * 1024 * 1024));
        dev.ignore_writes = Some(1_500_000..1_500_100);
        let out = run(&mut dev, &method(vec![Pass::Zeros]), Verify::None).unwrap();
        assert!(!out.verify.passed());
        assert_eq!(out.verify.describe(), "Not verified");
    }

    #[test]
    fn sample_verification_covers_small_devices_fully() {
        let mut dev = MemDevice::new(secret_data(300 * 1024));
        dev.ignore_writes = Some(0..300 * 1024);
        let out = run(&mut dev, &method(vec![Pass::Ones]), Verify::Sample).unwrap();
        assert_eq!(out.verify.bytes_checked, 300 * 1024);
        assert!(!out.verify.passed());
    }

    #[test]
    fn sample_offsets_are_aligned_and_reach_both_ends() {
        let len = 500u64 * 1024 * 1024 * 1024 + 4096;
        let v = sample_offsets(len, 4096);
        assert_eq!(v.len() as u64, SAMPLE_COUNT);
        assert_eq!(v[0], 0);
        assert!(v.iter().all(|o| o % 4096 == 0 && o + SAMPLE as u64 <= len));
        assert!(len - v.last().unwrap() < 2 * SAMPLE as u64);
        assert!(v.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn bad_sectors_are_counted_and_the_rest_is_still_wiped() {
        let mut dev = MemDevice::new(secret_data(2 * 1024 * 1024));
        dev.fail_writes = Some(1024 * 1024 + 512..1024 * 1024 + 1024);
        let out = run(&mut dev, &method(vec![Pass::Zeros]), Verify::None).unwrap();
        assert_eq!(out.bytes_failed, 512);
        assert_eq!(out.errors.len(), 1);
        let untouched = &dev.data[1024 * 1024 + 512..1024 * 1024 + 1024];
        assert!(untouched.iter().any(|b| *b != 0));
        let zeros = dev.data.iter().filter(|b| **b == 0).count();
        assert_eq!(zeros, dev.data.len() - 512);
    }

    #[test]
    fn cancel_stops_before_writing() {
        let mut dev = MemDevice::new(secret_data(1024 * 1024));
        let ctl = Control::new();
        ctl.cancel();
        let r = wipe_device(
            &mut dev,
            "x",
            &method(vec![Pass::Zeros]),
            Verify::None,
            &ctl,
            &mut |_| {},
        );
        assert_eq!(r, Err(Fail::Cancelled));
        assert!(device_contains(&mut dev, SECRET).unwrap());
    }

    #[test]
    fn image_file_device_is_wiped_and_verified() {
        let dir = std::env::temp_dir().join(format!("shredforge-img-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("disk.img");
        // Not a whole number of megabytes, to exercise the tail.
        std::fs::write(&img, secret_data(5 * 1024 * 1024 + 512 * 3)).unwrap();
        {
            let mut dev = ImageDevice::open(&img).unwrap();
            assert!(device_contains(&mut dev, SECRET).unwrap());
            let out = run(
                &mut dev,
                &Method::resolve("3-pass", "").unwrap(),
                Verify::Full,
            )
            .unwrap();
            assert!(out.verify.passed());
            assert_eq!(out.passes_done, 3);
            assert!(!device_contains(&mut dev, SECRET).unwrap());
        }
        let bytes = std::fs::read(&img).unwrap();
        assert_eq!(
            bytes.len(),
            5 * 1024 * 1024 + 512 * 3,
            "the size is unchanged"
        );
        assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn image_open_refuses_a_symbolic_link() {
        let dir = std::env::temp_dir().join(format!("shredforge-img-open-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.img");
        std::fs::write(&target, secret_data(64)).unwrap();
        let link = dir.join("alias.img");
        std::os::windows::fs::symlink_file(&target, &link).expect("file symlink");
        let err = ImageDevice::open(&link).err().expect("link refused");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(std::fs::read(&target).unwrap(), secret_data(64));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn needle_across_chunk_boundary_is_found() {
        let mut data = vec![0u8; CHUNK * 2];
        let at = CHUNK - 5;
        data[at..at + SECRET.len()].copy_from_slice(SECRET);
        let mut dev = MemDevice::new(data);
        assert!(device_contains(&mut dev, SECRET).unwrap());
    }
}

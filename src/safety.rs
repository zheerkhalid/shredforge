//! The refusal rules. This program destroys data, so the things that must
//! never be destroyed are refused here, in the engine, whatever the window or
//! the command line asked for. Nothing in this file can be switched off.

use crate::core::Fail;
use crate::drives::{Disk, Topology, Volume};
use crate::util::{display_path, drive_letter, long_path, norm, wide_path};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// The folder itself (and anything that contains it) is protected.
    SelfOnly,
    /// The folder, anything that contains it, and everything inside it.
    Tree,
}

#[derive(Clone, Debug)]
struct Protected {
    path: String,
    scope: Scope,
    what: &'static str,
}

/// The protected places on one machine. Built from the real machine with
/// [`Guard::real`], or from invented paths in tests.
#[derive(Clone, Debug)]
pub struct Guard {
    protected: Vec<Protected>,
    /// The folder that holds all user profiles (`C:\Users`).
    users_dir: Option<String>,
    /// The current user's profile folder name inside `users_dir`.
    own_profile: Option<String>,
}

/// The inputs for a [`Guard`].
#[derive(Clone, Debug, Default)]
pub struct GuardPaths {
    pub windows: Option<PathBuf>,
    pub program_dirs: Vec<PathBuf>,
    pub program_data: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub users_dir: Option<PathBuf>,
    pub exe: Option<PathBuf>,
}

impl GuardPaths {
    /// The real locations on this PC.
    pub fn real() -> GuardPaths {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let windows = var("SystemRoot").or_else(|| var("windir"));
        let mut program_dirs = Vec::new();
        for name in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(p) = var(name) {
                if !program_dirs.contains(&p) {
                    program_dirs.push(p);
                }
            }
        }
        let profile = var("USERPROFILE");
        let users_dir = profiles_directory().or_else(|| {
            profile
                .as_ref()
                .and_then(|p| p.parent().map(|x| x.to_path_buf()))
        });
        GuardPaths {
            windows,
            program_dirs,
            program_data: var("ProgramData"),
            profile,
            users_dir,
            exe: std::env::current_exe().ok(),
        }
    }
}

fn profiles_directory() -> Option<PathBuf> {
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let key = hklm
        .open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList")
        .ok()?;
    let raw: String = key.get_value("ProfilesDirectory").ok()?;
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let expanded = raw
        .replace("%SystemDrive%", &drive)
        .replace("%systemdrive%", &drive);
    (!expanded.contains('%')).then(|| PathBuf::from(expanded))
}

fn is_inside(child: &str, parent: &str) -> bool {
    child.len() > parent.len()
        && child.starts_with(parent)
        && child.as_bytes()[parent.len()] == b'\\'
}

impl Guard {
    pub fn real() -> Guard {
        Guard::new(&GuardPaths::real())
    }

    pub fn new(paths: &GuardPaths) -> Guard {
        let mut protected = Vec::new();
        let mut add = |p: &Path, scope: Scope, what: &'static str| {
            // Both as written and as it really is, in case the folder is
            // itself reached through a link.
            let mut forms = vec![norm(p)];
            if let Ok(real) = std::fs::canonicalize(long_path(p)) {
                let real = norm(&real);
                if !forms.contains(&real) {
                    forms.push(real);
                }
            }
            for n in forms {
                if n.len() >= 2 {
                    protected.push(Protected {
                        path: n,
                        scope,
                        what,
                    });
                }
            }
        };
        if let Some(w) = &paths.windows {
            add(w, Scope::Tree, "the Windows folder");
        }
        for p in &paths.program_dirs {
            add(p, Scope::Tree, "the Program Files folder");
        }
        if let Some(p) = &paths.program_data {
            add(p, Scope::SelfOnly, "the ProgramData folder");
        }
        if let Some(p) = &paths.profile {
            add(p, Scope::SelfOnly, "your user profile folder");
            for (sub, what) in [
                ("AppData", "your AppData folder"),
                ("AppData\\Local", "your AppData folder"),
                ("AppData\\Roaming", "your AppData folder"),
                ("AppData\\LocalLow", "your AppData folder"),
            ] {
                add(&p.join(sub), Scope::SelfOnly, what);
            }
        }
        if let Some(p) = &paths.users_dir {
            add(
                p,
                Scope::SelfOnly,
                "the folder that holds all user profiles",
            );
        }
        if let Some(p) = &paths.exe {
            add(p, Scope::SelfOnly, "ShredForge itself");
        }
        let users_dir = paths.users_dir.as_deref().map(norm);
        let own_profile = match (&users_dir, &paths.profile) {
            (Some(u), Some(p)) => {
                let p = norm(p);
                is_inside(&p, u).then(|| {
                    p[u.len() + 1..]
                        .split('\\')
                        .next()
                        .unwrap_or("")
                        .to_string()
                })
            }
            _ => None,
        };
        Guard {
            protected,
            users_dir,
            own_profile,
        }
    }

    /// Checks one already-normalised path against the rules.
    fn check_norm(&self, n: &str, shown: &str) -> Result<(), Fail> {
        let refuse = |why: String| Err(Fail::Refused(format!("Refused: {shown} {why}")));
        if n.is_empty() {
            return refuse("is not a path.".into());
        }
        // Drive roots are wiped as volumes (with their own, stricter checks),
        // never shredded as folders.
        if n.len() == 2 && n.ends_with(':') {
            return refuse("is a whole drive. Use Drives and disks to wipe a volume.".into());
        }
        if let Some(rest) = n.strip_prefix("\\\\") {
            // \\server\share is the root of a network share.
            if rest.split('\\').filter(|s| !s.is_empty()).count() <= 2 {
                return refuse("is the root of a network share.".into());
            }
        } else if !(n.len() > 2 && n.as_bytes()[1] == b':' && n.as_bytes()[2] == b'\\') {
            return refuse("is not a full path.".into());
        }
        for prot in &self.protected {
            if n == prot.path {
                return refuse(format!("is {}.", prot.what));
            }
            if is_inside(&prot.path, n) {
                return refuse(format!("contains {}.", prot.what));
            }
            if prot.scope == Scope::Tree && is_inside(n, &prot.path) {
                return refuse(format!("is inside {}.", prot.what));
            }
        }
        if let Some(users) = &self.users_dir {
            if is_inside(n, users) {
                let rest = &n[users.len() + 1..];
                let (profile, deeper) = match rest.split_once('\\') {
                    Some((a, _)) => (a, true),
                    None => (rest, false),
                };
                let own = self.own_profile.as_deref() == Some(profile);
                if !own {
                    if !deeper {
                        return refuse("is a user profile folder.".into());
                    }
                    if profile != "public" {
                        return refuse("is inside another user's profile.".into());
                    }
                }
            }
        }
        Ok(())
    }

    /// May this file or folder be shredded? Checks the path as written and the
    /// place it really is after following every link on the way to it.
    ///
    /// When the item itself is a link (junction or symbolic link) only the link
    /// is ever deleted, so its own target is not looked at; the folders leading
    /// to it still are.
    pub fn check_path(&self, path: &Path) -> Result<(), Fail> {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::path::absolute(path).map_err(|e| Fail::Refused(format!("Refused: {e}")))?
        };
        let shown = display_path(&abs);
        if shown.split(['\\', '/']).any(|part| part == "..") {
            return Err(Fail::Refused(format!(
                "Refused: {shown} contains \"..\"; give the real path."
            )));
        }
        self.check_norm(&norm(&abs), &shown)?;
        if let Some(real) = resolve(&abs) {
            let n = norm(&real);
            if n != norm(&abs) {
                self.check_norm(
                    &n,
                    &format!("{shown} (which is really {})", display_path(&real)),
                )?;
            }
        }
        // A hard link is another name for the same bytes. The name we were
        // given can be allowed while another name is protected; overwriting
        // either name destroys both.
        self.check_other_names(&abs, &shown)?;
        Ok(())
    }

    fn check_other_names(&self, abs: &Path, shown: &str) -> Result<(), Fail> {
        if is_link(abs) || !is_regular_file(abs) {
            return Ok(());
        }
        match hard_link_names(abs) {
            Ok(names) => {
                for name in names {
                    if norm(&name) == norm(abs) {
                        continue;
                    }
                    self.check_norm(
                        &norm(&name),
                        &format!("{shown} (also named {})", display_path(&name)),
                    )?;
                }
                Ok(())
            }
            Err(()) => {
                // One name, and the list failed: nothing else to protect.
                // More than one name, and the list failed: refuse, because an
                // unseen name may be protected.
                if link_count(abs).unwrap_or(2) > 1 {
                    Err(Fail::Refused(format!(
                        "Refused: {shown} has another name that could not be checked."
                    )))
                } else {
                    Ok(())
                }
            }
        }
    }
}

fn is_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(long_path(path))
        .map(|m| m.is_file())
        .unwrap_or(false)
}

/// How many names this file has, if the file can be opened for reading.
fn link_count(path: &Path) -> Option<u32> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(7)
        .open(long_path(path))
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle stays open for the call; `info` is a plain out-struct.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    Some(info.nNumberOfLinks.max(1))
}

/// Every name of `path`, as a full path. The names Windows returns are
/// relative to the volume, without a drive letter.
fn hard_link_names(path: &Path) -> Result<Vec<PathBuf>, ()> {
    use windows::Win32::Storage::FileSystem::{FindClose, FindFirstFileNameW, FindNextFileNameW};
    let wide = wide_path(&long_path(path));
    let mut buf = vec![0u16; 512];
    let handle = loop {
        let mut len = buf.len() as u32;
        // SAFETY: `wide` is NUL-terminated; `buf` lives for the call; the handle is closed below.
        match unsafe {
            FindFirstFileNameW(
                windows::core::PCWSTR(wide.as_ptr()),
                0,
                &mut len,
                windows::core::PWSTR(buf.as_mut_ptr()),
            )
        } {
            Ok(handle) => break handle,
            Err(e) if more_data(&e) && buf.len() < 32_768 => buf.resize(buf.len() * 2, 0),
            Err(_) => return Err(()),
        }
    };
    let mut names = Vec::new();
    // The first name is already in `buf`. `len` was updated by the successful call,
    // but the buffer may have been the one that fit, so read until the NUL.
    names.push(full_link_name(path, &name_from_buf(&buf, buf.len() as u32)));
    let listed = loop {
        let mut len = buf.len() as u32;
        // SAFETY: same handle and buffer as the first call.
        match unsafe { FindNextFileNameW(handle, &mut len, windows::core::PWSTR(buf.as_mut_ptr())) }
        {
            Ok(()) => names.push(full_link_name(path, &name_from_buf(&buf, len))),
            Err(e) if more_data(&e) && buf.len() < 32_768 => buf.resize(buf.len() * 2, 0),
            Err(e) if no_more_names(&e) => break Ok(()),
            Err(_) => break Err(()),
        }
    };
    // SAFETY: `handle` came from FindFirstFileNameW and is closed once.
    let _ = unsafe { FindClose(handle) };
    listed?;
    if names.is_empty() {
        Err(())
    } else {
        Ok(names)
    }
}

fn win32(err: &windows::core::Error) -> u32 {
    (err.code().0 as u32) & 0xFFFF
}

fn more_data(err: &windows::core::Error) -> bool {
    win32(err) == 234
}

fn no_more_names(err: &windows::core::Error) -> bool {
    matches!(win32(err), 18 | 38)
}

fn name_from_buf(buf: &[u16], len: u32) -> String {
    let end = (len as usize).min(buf.len());
    let end = buf[..end].iter().position(|&c| c == 0).unwrap_or(end);
    String::from_utf16_lossy(&buf[..end])
}

fn full_link_name(original: &Path, link_name: &str) -> PathBuf {
    let trimmed = link_name.trim_start_matches('\\');
    if link_name.as_bytes().get(1) == Some(&b':') {
        return PathBuf::from(link_name);
    }
    if let Some(letter) = drive_letter(original) {
        return PathBuf::from(format!("{letter}:\\{trimmed}"));
    }
    let shown = display_path(original);
    let parts: Vec<&str> = shown.trim_start_matches('\\').split('\\').collect();
    if shown.starts_with("\\\\") && parts.len() >= 2 {
        return PathBuf::from(format!("\\\\{}\\{}\\{trimmed}", parts[0], parts[1]));
    }
    original.to_path_buf()
}

/// Is this a junction, symbolic link or other reparse point?
pub fn is_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(long_path(path))
        .map(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
        .unwrap_or(false)
}

/// Where the item really is: every link in the folders leading to it is
/// followed; the item itself is followed only when it is not a link.
fn resolve(abs: &Path) -> Option<PathBuf> {
    let long = long_path(abs);
    if is_link(abs) {
        let parent = long.parent()?;
        let name = long.file_name()?;
        Some(std::fs::canonicalize(parent).ok()?.join(name))
    } else {
        std::fs::canonicalize(&long).ok()
    }
}

// ---------------------------------------------------------------------------------------
// Volumes and disks
// ---------------------------------------------------------------------------------------

/// May this volume be wiped as a whole (raw overwrite)?
pub fn check_volume_wipe(topo: &Topology, letter: char) -> Result<&Volume, Fail> {
    let letter = letter.to_ascii_uppercase();
    let refuse = |why: &str| Err(Fail::Refused(format!("Refused: drive {letter}: {why}")));
    let Some(v) = topo.volume(letter) else {
        return refuse("was not found.");
    };
    if v.is_system {
        return refuse("holds Windows. ShredForge never wipes the system volume.");
    }
    if v.hosts_app {
        return refuse("is the drive ShredForge is running from.");
    }
    if !topo.system_known() {
        return refuse(
            "cannot be wiped because ShredForge could not work out which volume holds Windows.",
        );
    }
    if v.kind == crate::drives::VolumeKind::Network || v.kind == crate::drives::VolumeKind::Optical
    {
        return refuse("is not a local disk volume.");
    }
    if v.has_pagefile {
        return refuse("holds a Windows paging file.");
    }
    Ok(v)
}

/// May this physical disk be wiped?
pub fn check_disk_wipe(topo: &Topology, number: u32) -> Result<&Disk, Fail> {
    let refuse = |why: &str| Err(Fail::Refused(format!("Refused: disk {number} {why}")));
    let Some(d) = topo.disk(number) else {
        return refuse("was not found.");
    };
    if !topo.system_known() || !topo.system_disks_known() {
        return refuse(
            "cannot be wiped because ShredForge could not work out which disk holds Windows.",
        );
    }
    for v in topo.volumes_on_disk(number) {
        if v.is_system {
            return refuse("holds Windows. ShredForge never wipes the system disk.");
        }
        if v.hosts_app {
            return refuse("is the disk ShredForge is running from.");
        }
        if v.has_pagefile {
            return refuse("holds a Windows paging file.");
        }
    }
    if d.is_boot {
        return refuse("is the disk this PC starts from.");
    }
    Ok(d)
}

/// May free space on this volume be wiped? (This only creates and deletes
/// ShredForge's own temporary files, so the system volume is allowed.)
pub fn check_free_space_wipe(topo: &Topology, letter: char) -> Result<&Volume, Fail> {
    let letter = letter.to_ascii_uppercase();
    let refuse = |why: &str| Err(Fail::Refused(format!("Refused: drive {letter}: {why}")));
    let Some(v) = topo.volume(letter) else {
        return refuse("was not found.");
    };
    match v.kind {
        crate::drives::VolumeKind::Network => refuse("is a network drive."),
        crate::drives::VolumeKind::Optical => refuse("is an optical drive."),
        _ => Ok(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drives::test_topology;

    fn guard() -> Guard {
        Guard::new(&GuardPaths {
            windows: Some("C:\\Windows".into()),
            program_dirs: vec!["C:\\Program Files".into(), "C:\\Program Files (x86)".into()],
            program_data: Some("C:\\ProgramData".into()),
            profile: Some("C:\\Users\\Robin".into()),
            users_dir: Some("C:\\Users".into()),
            exe: Some("D:\\Tools\\ShredForge\\ShredForge.exe".into()),
        })
    }

    fn refused(g: &Guard, p: &str) -> bool {
        matches!(g.check_path(Path::new(p)), Err(Fail::Refused(_)))
    }

    #[test]
    fn drive_roots_are_never_folders() {
        let g = guard();
        for p in ["C:\\", "C:", "D:\\", "z:\\", "\\\\?\\E:\\"] {
            assert!(refused(&g, p), "{p}");
        }
        assert!(refused(&g, "\\\\nas\\share"));
        assert!(refused(&g, "\\\\nas\\share\\"));
        assert!(refused(&g, "\\\\nas"));
    }

    #[test]
    fn windows_and_program_files_are_refused_with_everything_inside() {
        let g = guard();
        for p in [
            "C:\\Windows",
            "c:\\windows\\",
            "C:\\WINDOWS\\System32",
            "C:\\Windows\\System32\\drivers\\etc\\hosts",
            "C:\\Program Files",
            "C:\\Program Files\\Some App\\app.exe",
            "C:\\Program Files (x86)\\Old App",
            "C:\\ProgramData",
            "\\\\?\\C:\\Windows\\notepad.exe",
        ] {
            assert!(refused(&g, p), "{p}");
        }
        // A look-alike name next to a protected folder is not protected.
        assert!(!refused(&g, "C:\\Windows.old-backup\\file.txt"));
        assert!(!refused(&g, "C:\\Program Files Backup\\x"));
        assert!(!refused(&g, "C:\\ProgramData\\Some App\\cache.bin"));
    }

    #[test]
    fn profile_roots_and_other_users_are_refused() {
        let g = guard();
        for p in [
            "C:\\Users",
            "C:\\Users\\Robin",
            "C:\\Users\\Robin\\AppData",
            "C:\\Users\\Robin\\AppData\\Local",
            "C:\\Users\\Sam",
            "C:\\Users\\Sam\\Documents\\diary.txt",
            "C:\\Users\\Default",
            "C:\\Users\\Public",
            "C:\\Users\\Default\\NTUSER.DAT",
        ] {
            assert!(refused(&g, p), "{p}");
        }
        for p in [
            "C:\\Users\\Robin\\Documents\\old-tax.pdf",
            "C:\\Users\\Robin\\Desktop\\Stuff",
            "C:\\Users\\Robin\\AppData\\Local\\Temp\\x.tmp",
            "C:\\Users\\Public\\Documents\\shared.txt",
            "E:\\Archive\\2019",
            "\\\\nas\\share\\folder\\file.txt",
        ] {
            assert!(!refused(&g, p), "{p}");
        }
    }

    #[test]
    fn the_program_and_the_folders_around_it_are_refused() {
        let g = guard();
        assert!(refused(&g, "D:\\Tools\\ShredForge\\ShredForge.exe"));
        assert!(refused(&g, "D:\\Tools\\ShredForge"));
        assert!(refused(&g, "D:\\Tools"));
        assert!(!refused(&g, "D:\\Tools\\Other\\file.bin"));
    }

    #[test]
    fn dot_dot_and_relative_tricks_are_refused() {
        let g = guard();
        assert!(refused(&g, "E:\\Data\\..\\..\\Windows"));
        let msg = g
            .check_path(Path::new("C:\\Windows"))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("Windows folder"), "{msg}");
    }

    /// A junction that points into a protected folder must not smuggle the
    /// protected folder's contents into a job.
    #[test]
    fn paths_that_resolve_into_protected_places_through_links_are_refused() {
        let base =
            std::env::temp_dir().join(format!("shredforge-guard-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let protected = base.join("Protected");
        let plain = base.join("Plain");
        std::fs::create_dir_all(protected.join("Inner")).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(protected.join("Inner").join("keep.txt"), b"keep").unwrap();
        let link = plain.join("Link");
        assert!(crate::sys::make_junction(&link, &protected));

        let g = Guard::new(&GuardPaths {
            windows: Some(protected.clone()),
            ..Default::default()
        });
        // The link itself may go: deleting it does not touch the target.
        assert!(g.check_path(&link).is_ok());
        // Anything reached through the link is really inside the protected folder.
        let through = link.join("Inner").join("keep.txt");
        let err = g.check_path(&through).unwrap_err();
        assert!(matches!(err, Fail::Refused(_)), "{err}");
        assert!(g.check_path(&link.join("Inner")).is_err());
        // The plain folder holding the link is fine: links inside are never followed.
        assert!(g.check_path(&plain).is_ok());
        assert!(g.check_path(&protected).is_err());

        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Another name for a protected file is still that file. Shredding the
    /// allowed name would overwrite the protected bytes.
    #[test]
    fn a_hard_link_to_a_protected_file_is_refused() {
        let base = std::env::temp_dir().join(format!(
            "shredforge-hardlink-guard-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let protected = base.join("Protected");
        let plain = base.join("Plain");
        std::fs::create_dir_all(&protected).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        let secret = protected.join("keep.txt");
        std::fs::write(&secret, b"keep-me").unwrap();
        let alias = plain.join("alias.txt");
        std::fs::hard_link(&secret, &alias).unwrap();

        let names = hard_link_names(&alias).expect("hard link names");
        assert!(
            names.iter().any(|n| norm(n) == norm(&secret)),
            "other name missing: {names:?}"
        );

        let g = Guard::new(&GuardPaths {
            windows: Some(protected.clone()),
            ..Default::default()
        });
        let err = g.check_path(&alias).unwrap_err();
        assert!(matches!(err, Fail::Refused(_)), "{err}");
        assert!(g.check_path(&secret).is_err());
        // A second name whose other names are also allowed is still fine.
        let free = plain.join("free.txt");
        std::fs::write(&free, b"free").unwrap();
        let free_alias = plain.join("free-alias.txt");
        std::fs::hard_link(&free, &free_alias).unwrap();
        assert!(g.check_path(&free_alias).is_ok());
        assert_eq!(std::fs::read(&secret).unwrap(), b"keep-me");

        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn system_volume_and_app_volume_cannot_be_wiped() {
        let t = test_topology();
        assert!(
            matches!(check_volume_wipe(&t, 'C'), Err(Fail::Refused(m)) if m.contains("holds Windows"))
        );
        assert!(
            matches!(check_volume_wipe(&t, 'D'), Err(Fail::Refused(m)) if m.contains("running from"))
        );
        assert!(
            matches!(check_volume_wipe(&t, 'Q'), Err(Fail::Refused(m)) if m.contains("not found"))
        );
        assert!(matches!(check_volume_wipe(&t, 'N'), Err(Fail::Refused(_))));
        assert_eq!(check_volume_wipe(&t, 'e').unwrap().letter, 'E');
        assert_eq!(check_volume_wipe(&t, 'F').unwrap().letter, 'F');
    }

    #[test]
    fn disks_holding_windows_or_the_program_cannot_be_wiped() {
        let t = test_topology();
        assert!(
            matches!(check_disk_wipe(&t, 0), Err(Fail::Refused(m)) if m.contains("holds Windows"))
        );
        assert!(
            matches!(check_disk_wipe(&t, 1), Err(Fail::Refused(m)) if m.contains("running from"))
        );
        assert!(matches!(check_disk_wipe(&t, 9), Err(Fail::Refused(m)) if m.contains("not found")));
        assert_eq!(check_disk_wipe(&t, 2).unwrap().number, 2);
        assert_eq!(check_disk_wipe(&t, 3).unwrap().number, 3);
    }

    #[test]
    fn unknown_layouts_fail_closed() {
        // No volume is marked as the system volume: refuse every raw wipe.
        let mut t = test_topology();
        for v in &mut t.volumes {
            v.is_system = false;
        }
        assert!(check_volume_wipe(&t, 'E').is_err());
        assert!(check_disk_wipe(&t, 2).is_err());
        // The system volume is known but not which disk it is on: refuse every disk.
        let mut t = test_topology();
        t.volumes[0].disks.clear();
        assert!(check_disk_wipe(&t, 2).is_err());
        assert!(check_volume_wipe(&t, 'E').is_ok());
        // A paging file on a data volume protects it and its disk.
        let mut t = test_topology();
        t.volumes
            .iter_mut()
            .find(|v| v.letter == 'E')
            .unwrap()
            .has_pagefile = true;
        assert!(check_volume_wipe(&t, 'E').is_err());
        assert!(check_disk_wipe(&t, 2).is_err());
        // The boot disk flag alone is enough.
        let mut t = test_topology();
        t.disks.iter_mut().find(|d| d.number == 3).unwrap().is_boot = true;
        assert!(check_disk_wipe(&t, 3).is_err());
    }

    #[test]
    fn free_space_wipe_is_allowed_on_local_volumes_only() {
        let t = test_topology();
        assert!(check_free_space_wipe(&t, 'C').is_ok());
        assert!(check_free_space_wipe(&t, 'E').is_ok());
        assert!(check_free_space_wipe(&t, 'N').is_err());
        assert!(check_free_space_wipe(&t, 'Q').is_err());
    }
}

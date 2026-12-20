<div align="center">

<img src="docs/assets/shredforge-icon.png" alt="ShredForge logo" width="128" height="128" />

# ShredForge

### Delete files so they cannot be brought back.

A secure shredder for Windows, written in **Rust**.
Shred files, folders, free space, whole partitions and whole disks, from the app or from the Explorer right-click menu, with 16 erasure algorithms to choose from.

<p>
  <img alt="Platform" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=for-the-badge&logo=windows11&logoColor=white" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-stable-B7410E?style=for-the-badge&logo=rust&logoColor=white" />
  <img alt="License" src="https://img.shields.io/badge/License-MIT-E0294A?style=for-the-badge" />
  <img alt="EXE size" src="https://img.shields.io/badge/EXE-4.6%20MB-FF7A1A?style=for-the-badge" />
</p>

<p>
  <img alt="Algorithms" src="https://img.shields.io/badge/algorithms-16%20%2B%20custom-E0294A?style=flat-square" />
  <img alt="Right-click menu" src="https://img.shields.io/badge/Explorer-right--click%20menu-FF7A1A?style=flat-square" />
  <img alt="Setup and portable" src="https://img.shields.io/badge/setup%20%2B%20portable-no%20runtimes-10C98F?style=flat-square" />
  <img alt="No telemetry" src="https://img.shields.io/badge/telemetry-none-10C98F?style=flat-square" />
  <img alt="Tests" src="https://img.shields.io/badge/tests-100%20passing-10C98F?style=flat-square" />
  <img alt="Version" src="https://img.shields.io/badge/version-1.1.1-FF7A1A?style=flat-square" />
  <img alt="Made by Zheer Khalid" src="https://img.shields.io/badge/made%20by-Zheer%20Khalid-FF5A4E?style=flat-square" />
</p>

[**Features**](#-features) ·
[**Algorithms**](#-algorithms) ·
[**Screenshots**](#%EF%B8%8F-screenshots) ·
[**Download**](#-download) ·
[**Safety**](#%EF%B8%8F-safety) ·
[**Limits**](#-what-shredding-can-and-cannot-do) ·
[**Changelog**](CHANGELOG.md) ·
[**Developer**](#-developer)

<img src="docs/screenshots/shred.png" alt="ShredForge main window" width="900" />

</div>

---

> [!WARNING]
> **Shredding cannot be undone.** There is no Recycle Bin and no recovery afterwards. Whole-partition and whole-disk wipes have been tested on disk image files only, not yet on physical drives. Check the confirmation carefully before you continue.

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### 📄 Files and folders
- Drag and drop, pick, or paste copied paths (Ctrl+V)
- A small always-on-top window to drop files on (Ctrl+M)
- Overwrites the data in place, then the file's slack space and alternate data streams
- Renames to random names, resets dates and truncates before deleting
- Folders are handled recursively; links are removed, never followed
- Read-only, hidden and long-path files are handled; files in use are reported
- Kurdish, Arabic, Persian and Hebrew names are shown correctly

</td>
<td width="50%" valign="top">

### 🖱️ Explorer right-click menu
- **Shred with ShredForge** on files, folders, drives and the Recycle Bin
- Several selected items open in one window
- Always shows a confirmation listing what will be destroyed
- Per-user, switched on or off in Settings or by the installer

</td>
</tr>
<tr>
<td valign="top">

### 💽 Partitions and disks
- Wipe a whole volume or a whole physical disk
- Shows model, size and the volumes that will be lost
- You type the drive letter or disk name to confirm
- Verification by samples or a full read-back
- Progress, speed and time remaining

</td>
<td valign="top">

### 🧹 Free space and Recycle Bin
- Wipe free space so already-deleted files cannot be recovered
- Optional fill of the small-file area of the file table
- Pause and cancel; temporary files are always cleaned up
- Shred the contents of the Recycle Bin

</td>
</tr>
<tr>
<td valign="top">

### 🧾 Reports
- An erasure report for every job: what, algorithm, passes, verification, time, errors
- Says how many files were read back and matched
- Text, HTML and JSON
- History page inside the app

</td>
<td valign="top">

### ⌨️ Command line
- `ShredForge.exe --shred <paths> --method <name>`
- `--dry-run` shows what would happen without touching anything
- `--shred-contents <folder>` empties a folder for good
- `--list-methods`, `--list-drives`, `--report`
- Exit codes for scripts

</td>
</tr>
<tr>
<td valign="top">

### ⏰ Schedule
- Let Windows shred the Recycle Bin, wipe free space or empty one folder every day, week or month
- Runs even when ShredForge is closed; a missed run starts as soon as possible
- You confirm once when you create it; every run leaves a report
- Whole drives can never be scheduled

</td>
<td valign="top">

### 💡 SSD aware
- Labels SSDs and USB sticks and says what overwriting can and cannot do there
- Tells you whether TRIM is available and switched on
- Warns when a multi-pass algorithm would only wear a flash drive
- Links to "Optimise drives" for a fresh TRIM

</td>
</tr>
</table>

## 🔀 Algorithms

Pick one per job, or set a default. One random pass is the default and is enough on modern drives; more passes only cost time.

| Algorithm | Passes |
|---|---:|
| Random | 1 |
| Zero fill | 1 |
| One fill | 1 |
| NIST SP 800-88 Clear | 1 + verify |
| British HMG IS5 Baseline | 1 + verify |
| Russian GOST R 50739-95 | 2 |
| British HMG IS5 Enhanced | 3 + verify |
| US DoD 5220.22-M | 3 |
| US Army AR 380-19 | 3 |
| US Air Force AFSSI-5020 | 3 |
| US DoD 5220.22-M ECE | 7 |
| Canadian RCMP TSSIT OPS-II | 7 |
| German VSITR | 7 |
| Bruce Schneier's method | 7 |
| Pfitzner's method | 33 |
| Peter Gutmann's method | 35 |
| Custom | your own pass list |

Each is implemented with its commonly cited pass sequence. Where published sources disagree, the choice is noted in [`docs/HOW-IT-WORKS.md`](docs/HOW-IT-WORKS.md). ShredForge is not certified against any of these standards.

## 🖼️ Screenshots

<table>
<tr>
<td width="50%" align="center"><b>Choose an algorithm</b><br><img src="docs/screenshots/algorithms.png" alt="Algorithms" /></td>
<td width="50%" align="center"><b>Confirm before anything is destroyed</b><br><img src="docs/screenshots/confirm.png" alt="Confirmation" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Drives and disks</b><br><img src="docs/screenshots/drives.png" alt="Drives and disks" /></td>
<td width="50%" align="center"><b>Typed confirmation for a disk wipe</b><br><img src="docs/screenshots/wipe-confirm.png" alt="Disk wipe confirmation" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Progress</b><br><img src="docs/screenshots/progress.png" alt="Progress" /></td>
<td width="50%" align="center"><b>Free space</b><br><img src="docs/screenshots/freespace.png" alt="Free space wipe" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Schedule</b><br><img src="docs/screenshots/schedule.png" alt="Schedule" /></td>
<td width="50%" align="center"><b>New schedule</b><br><img src="docs/screenshots/schedule-new.png" alt="New schedule" /></td>
</tr>
<tr>
<td width="50%" align="center"><b>Reports</b><br><img src="docs/screenshots/reports.png" alt="Reports" /></td>
<td width="50%" align="center"><b>Light theme</b><br><img src="docs/screenshots/light-theme.png" alt="Light theme" /></td>
</tr>
</table>

<sub>Screenshots use the built-in demo mode (<code>ShredForge.exe --demo</code>), which shows invented drives and files and cannot destroy anything.</sub>

## 📥 Download

Get it from the [**latest release**](https://github.com/zheerkhalid/shredforge/releases/latest):

| File | What it is |
|---|---|
| `ShredForge-Setup.exe` | Per-user installer with the right-click menu, shortcuts and an uninstaller |
| `ShredForge-x.y.z-portable-x64.zip` | Portable: unzip and run. The right-click menu can be added from Settings |
| `ShredForge.exe` | The bare 4.6 MB EXE |

What changed in each version is in the [**changelog**](CHANGELOG.md).

ShredForge runs without administrator rights for files and folders. It asks for them only when a job needs raw access to a volume or disk.

## 🛡️ Safety

A shredder should be hard to misuse, so these are enforced in the engine as well as in the window:

- **Nothing happens silently.** Every job, including one started from the right-click menu, shows exactly what will be destroyed and waits for you.
- **Typed confirmation** for partition and disk wipes.
- **Hard refusals:** the Windows volume and the disk it is on, the disk ShredForge runs from, the Windows folder, Program Files, user profile roots, and drive roots given as folders. This also applies when a link points into one of them.
- **If the Windows disk cannot be identified, every disk wipe is refused.**
- **Links are never followed.** A junction or symbolic link is removed; its target is left alone. A familiar folder name can itself be a junction: on some profiles `Documenti` points at `Documents`. Shredding that name removes only the junction. The real folder stays. To shred the files, choose the real folder.
- **Dry run and demo mode** let you see what would happen first.
- **Schedules cannot touch whole drives**, and a schedule you removed or switched off can no longer do anything, even if its Windows task were left behind.

## 📌 What shredding can and cannot do

- **Hard disks:** an overwritten file is gone for practical purposes.
- **SSDs and USB flash drives:** the drive moves data around internally, so overwriting a single file cannot guarantee every old copy is gone. ShredForge labels such drives and says so. For a whole SSD, the manufacturer's secure erase, or encrypting the drive and then wiping it, is more thorough.
- **Copies elsewhere** are not touched: backups, cloud-synced copies, shadow copies, and fragments in the file system journal.
- **Files in use** are reported and skipped. They can be offered again at your next sign-in.
- **Hard-linked, compressed, sparse and encrypted (EFS) files** get a warning in the report rather than special handling. A file's second name (hard link) is left behind as an empty file.
- **Scheduled jobs** run without asking each time. They are limited to the Recycle Bin, free space and the contents of one folder, and they need the PC to be on and you to be signed in.

More detail in [`docs/HOW-IT-WORKS.md`](docs/HOW-IT-WORKS.md).

## 🏗️ Build from source

Requires Rust (stable, MSVC toolchain) on Windows.

```powershell
git clone https://github.com/zheerkhalid/shredforge
cd shredforge
cargo build --release
# -> target\release\ShredForge.exe
cargo test
```

| Command | What it does |
|---|---|
| `ShredForge.exe --demo` | Invented drives and files; nothing destructive can run |
| `ShredForge.exe --shred <paths> --dry-run` | Report what would be shredded, without touching anything |
| `ShredForge.exe --shred-contents <folder> --yes` | Shred everything inside a folder; the folder stays |
| `ShredForge.exe --list-methods` | List the algorithms |
| `ShredForge.exe --selftest` | Shred generated files in a temp folder and wipe an image file, then prove the old bytes are gone |

```
src/
  method.rs        the algorithms and their pass sequences
  shred.rs         file and folder shredding
  safety.rs        the refusal rules
  device.rs/raw.rs block-device wiping and verification
  freespace.rs     free space wipe
  schedule.rs      scheduled jobs (Windows Task Scheduler)
  context_menu.rs  the Explorer menu
  report.rs        erasure reports
  ui/              the egui interface
```

The icon is drawn in code at build time (`build.rs`, using tiny-skia). The C runtime is linked statically, so the EXE runs on a clean Windows install.

## 👨‍💻 Developer

<table>
<tr>
<td align="center" width="140">
  <a href="https://zheer.dev">
    <img src="docs/assets/zheer-logo.png" alt="Zheer Khalid logo" width="110" />
  </a>
</td>
<td>

**Designed and developed by [Zheer Khalid](https://zheer.dev)**

🌐 Website: **[zheer.dev](https://zheer.dev)**  
🐙 GitHub: **[@zheerkhalid](https://github.com/zheerkhalid)**  
🧩 Also by Zheer: **[SnapForge](https://github.com/zheerkhalid/snapforge)** (screen capture), **[ReelForge](https://github.com/zheerkhalid/reelforge)** (video converter), **[UnForge](https://github.com/zheerkhalid/unforge)** (uninstaller) and **[KeepForge](https://github.com/zheerkhalid/keepforge)** (password manager)

If ShredForge is useful to you, a ⭐ on the repo is appreciated.

</td>
</tr>
</table>

## 📄 License

MIT © 2026 [Zheer Khalid](https://zheer.dev). See [`LICENSE`](LICENSE).

<div align="center">
<sub>Built with 🦀 Rust and ❤️ by <a href="https://zheer.dev">zheer.dev</a></sub>
</div>

//! Command-line parsing and the headless runner.

use crate::core::Verify;
use crate::jobs::Job;
use std::path::PathBuf;

pub const USAGE: &str = "ShredForge - secure shredder

  ShredForge.exe [paths...]          open the window with these items in the list
  ShredForge.exe --demo              invented drives and files; nothing can be destroyed

Shredding from the command line (nothing runs without --yes or a typed --confirm):
  --shred <paths...> [--yes]         shred files and folders; without --yes the window
                                     opens and asks first
  --shred-contents <folder> --yes    shred everything inside a folder; the folder stays
  --recycle-bin [--yes]              shred everything in your Recycle Bin
  --free-space <X:> --yes            wipe the free space of a volume
        [--no-small-files]           skip filling the file table with tiny files
  --wipe-volume <X:> --confirm <X:>  overwrite a whole volume (administrator)
  --wipe-disk <N> --confirm DISK<N>  overwrite a whole physical disk (administrator)
  --wipe-image <file> --yes          overwrite a disk image file in place

Options:
  --method <name>     random (default), zero, one, nist-clear, hmg-baseline, hmg-enhanced,
                      gost, dod, dod-ece, ar380-19, afssi-5020, rcmp, vsitr, schneier,
                      pfitzner, gutmann, or custom:<passes> such as custom:00,ff,random
  --verify [sample|full]   read the result back (files: always in full)
  --dry-run           report what would be done; nothing is touched
  --report <file>     also write the erasure report here (.txt, .html or .json)
  --list-methods      print every algorithm with its passes
  --list-drives       print volumes and disks and which of them are protected

Other:
  --register-menu / --unregister-menu   add or remove the Explorer right-click entry
  --run-schedule <id>  run a job from the Schedule page (this is what Windows Task
                      Scheduler starts); does nothing if that schedule was removed
  --remove-schedules  remove every ShredForge task from Windows Task Scheduler
  --selftest          shred test files in a temp folder and wipe a test disk image
  --screenshot <png> [--view <name>] [--light]   render one screen and exit (with --demo)
  --help, --version

Exit codes: 0 done, 1 done with problems, 2 bad command line, 3 refused by a safety
rule, 4 cancelled, 5 administrator rights needed, 6 failed.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuiArgs {
    pub demo: bool,
    pub screenshot: Option<PathBuf>,
    pub view: Option<String>,
    pub light: bool,
    /// Items to put in the shred list.
    pub paths: Vec<PathBuf>,
    /// Started by the Explorer menu: hand the paths to an open window if there is one.
    pub from_menu: bool,
    /// Open on the Recycle Bin page.
    pub recycle_bin: bool,
    /// Started at sign-in to offer the files that were in use last time.
    pub pending: bool,
    /// Method chosen on the command line.
    pub method: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliJob {
    pub job: Job,
    pub method: Option<String>,
    /// `None`: use the defaults.
    pub verify: Option<Verify>,
    pub dry_run: bool,
    pub report: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Selftest,
    ListDrives,
    ListMethods,
    RegisterMenu,
    UnregisterMenu,
    /// Run the schedule with this id, as Task Scheduler does.
    RunSchedule(String),
    /// Remove every scheduled task (used by the uninstaller).
    RemoveSchedules,
    Gui(GuiArgs),
    Run(CliJob),
}

/// Explorer passes a drive as `"D:\"`, which the usual argument rules turn
/// into `D:"`. Undo that, and trim stray quotes and spaces.
pub fn clean_path(arg: &str) -> PathBuf {
    let mut s = arg.trim().trim_matches('"').trim().to_string();
    if s.len() == 2 && s.ends_with(':') {
        s.push('\\');
    }
    PathBuf::from(s)
}

/// `E:`, `e`, `E:\` -> `E`
pub fn parse_letter(arg: &str) -> Option<char> {
    let s = arg.trim().trim_matches('"').trim_end_matches('\\');
    let mut chars = s.chars();
    let c = chars.next()?;
    let rest: String = chars.collect();
    (c.is_ascii_alphabetic() && (rest.is_empty() || rest == ":")).then(|| c.to_ascii_uppercase())
}

/// Is this path a drive root such as `E:\`?
pub fn drive_root_letter(path: &std::path::Path) -> Option<char> {
    let n = crate::util::norm(path);
    (n.len() == 2 && n.ends_with(':'))
        .then(|| n.chars().next().map(|c| c.to_ascii_uppercase()))
        .flatten()
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    let mut gui = GuiArgs::default();
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut action: Option<String> = None;
    let mut action_paths: Vec<PathBuf> = Vec::new();
    let mut target: Option<String> = None;
    let (mut yes, mut dry_run, mut small_files) = (false, false, true);
    let mut confirm: Option<String> = None;
    let mut verify: Option<Verify> = None;
    let mut report: Option<PathBuf> = None;
    let mut simple: Option<Command> = None;

    let set_action = |action: &mut Option<String>, name: &str| -> Result<(), String> {
        match action {
            Some(old) if old != name => Err(format!("Use only one of {old} and {name}.")),
            _ => {
                *action = Some(name.to_string());
                Ok(())
            }
        }
    };
    let mut i = 0;
    let value = |i: &mut usize, flag: &str| -> Result<String, String> {
        *i += 1;
        args.get(*i)
            .filter(|v| !v.starts_with("--"))
            .cloned()
            .ok_or_else(|| format!("{flag} needs a value."))
    };
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--help" | "-h" | "/?" => simple = Some(Command::Help),
            "--version" | "-V" => simple = Some(Command::Version),
            "--selftest" => simple = Some(Command::Selftest),
            "--list-drives" => simple = Some(Command::ListDrives),
            "--list-methods" => simple = Some(Command::ListMethods),
            "--register-menu" => simple = Some(Command::RegisterMenu),
            "--unregister-menu" => simple = Some(Command::UnregisterMenu),
            "--remove-schedules" => simple = Some(Command::RemoveSchedules),
            "--run-schedule" => simple = Some(Command::RunSchedule(value(&mut i, a)?)),
            "--demo" => gui.demo = true,
            "--light" => gui.light = true,
            "--pending" => gui.pending = true,
            "--screenshot" => gui.screenshot = Some(PathBuf::from(value(&mut i, a)?)),
            "--view" => gui.view = Some(value(&mut i, a)?),
            "--menu" => {
                gui.from_menu = true;
                positional.push(clean_path(&value(&mut i, a)?));
            }
            "--shred" => {
                set_action(&mut action, a)?;
                while let Some(next) = args
                    .get(i + 1)
                    .filter(|v| !v.starts_with("--") && *v != "-y")
                {
                    action_paths.push(clean_path(next));
                    i += 1;
                }
                if action_paths.is_empty() {
                    return Err("--shred needs at least one file or folder.".into());
                }
            }
            "--recycle-bin" => set_action(&mut action, a)?,
            "--free-space" | "--wipe-volume" | "--wipe-disk" | "--wipe-image"
            | "--shred-contents" => {
                if target.is_some() {
                    return Err(format!("{a} can only be used once."));
                }
                set_action(&mut action, a)?;
                target = Some(value(&mut i, a)?);
            }
            "--method" => gui.method = Some(value(&mut i, a)?),
            "--yes" | "-y" => yes = true,
            "--dry-run" => dry_run = true,
            "--no-small-files" => small_files = false,
            "--confirm" => confirm = Some(value(&mut i, a)?),
            "--report" => report = Some(PathBuf::from(value(&mut i, a)?)),
            "--verify" => {
                verify = Some(match args.get(i + 1).map(|s| s.as_str()) {
                    Some("sample") => {
                        i += 1;
                        Verify::Sample
                    }
                    Some("full") => {
                        i += 1;
                        Verify::Full
                    }
                    Some("none") => {
                        i += 1;
                        Verify::None
                    }
                    _ => Verify::Full,
                })
            }
            _ if a.starts_with("--") => return Err(format!("Unknown option {a}. Try --help.")),
            _ => positional.push(clean_path(a)),
        }
        i += 1;
    }
    if let Some(cmd) = simple {
        return Ok(cmd);
    }
    if let Some(m) = &gui.method {
        crate::method::Method::resolve(m, "random")?;
    }
    if let Some(action) = &action {
        if gui.demo {
            return Err(format!(
                "{action} cannot be combined with --demo: jobs on the command line are real. Use --dry-run to see what would happen."
            ));
        }
        // `--shred-contents C:\My Files` without quotes arrives as `C:\My` and
        // `Files`. Guessing would shred the wrong folder.
        if action != "--shred" && !positional.is_empty() {
            return Err(format!(
                "Unexpected argument \"{}\". Put a path that contains spaces in quotes.",
                positional[0].display()
            ));
        }
    }
    let method = gui.method.clone();
    let cli = |job: Job| {
        Ok(Command::Run(CliJob {
            job,
            method: method.clone(),
            verify,
            dry_run,
            report: report.clone(),
        }))
    };
    let target_or = |what: &str| {
        target
            .clone()
            .ok_or_else(|| format!("{what} needs a value."))
    };
    match action.as_deref() {
        None => {
            gui.paths = positional;
            Ok(Command::Gui(gui))
        }
        Some("--shred") => {
            action_paths.extend(positional);
            if yes || dry_run {
                cli(Job::Files(action_paths))
            } else {
                // No --yes: let the window show the list and ask.
                gui.paths = action_paths;
                Ok(Command::Gui(gui))
            }
        }
        Some("--recycle-bin") => {
            if yes || dry_run {
                cli(Job::RecycleBin)
            } else {
                gui.recycle_bin = true;
                Ok(Command::Gui(gui))
            }
        }
        Some("--free-space") => {
            let letter = parse_letter(&target_or("--free-space")?)
                .ok_or("--free-space needs a drive letter such as E:")?;
            if !(yes || dry_run) {
                return Err("--free-space only runs with --yes (or --dry-run).".into());
            }
            cli(Job::FreeSpace {
                letter,
                small_files,
            })
        }
        Some("--wipe-volume") => {
            let letter = parse_letter(&target_or("--wipe-volume")?)
                .ok_or("--wipe-volume needs a drive letter such as E:")?;
            if !dry_run && confirm.as_deref().and_then(parse_letter) != Some(letter) {
                return Err(format!(
                    "Wiping volume {letter}: destroys everything on it. Repeat the letter to confirm: --confirm {letter}:"
                ));
            }
            cli(Job::Volume { letter })
        }
        Some("--wipe-disk") => {
            let number: u32 = target_or("--wipe-disk")?
                .trim()
                .parse()
                .map_err(|_| "--wipe-disk needs a disk number such as 2 (see --list-drives).")?;
            let typed = confirm
                .clone()
                .unwrap_or_default()
                .replace(' ', "")
                .to_uppercase();
            if !dry_run && typed != format!("DISK{number}") {
                return Err(format!(
                    "Wiping disk {number} destroys every volume on it. Confirm with: --confirm DISK{number}"
                ));
            }
            cli(Job::Disk { number })
        }
        Some("--shred-contents") => {
            if !(yes || dry_run) {
                return Err("--shred-contents only runs with --yes (or --dry-run).".into());
            }
            cli(Job::Contents {
                folder: clean_path(&target_or("--shred-contents")?),
            })
        }
        Some("--wipe-image") => {
            if !(yes || dry_run) {
                return Err("--wipe-image only runs with --yes (or --dry-run).".into());
            }
            cli(Job::Image {
                path: clean_path(&target_or("--wipe-image")?),
            })
        }
        Some(other) => Err(format!("Unknown action {other}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, String> {
        parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn job(args: &[&str]) -> CliJob {
        match p(args) {
            Ok(Command::Run(j)) => j,
            other => panic!("expected a job, got {other:?}"),
        }
    }

    fn gui(args: &[&str]) -> GuiArgs {
        match p(args) {
            Ok(Command::Gui(g)) => g,
            other => panic!("expected the window, got {other:?}"),
        }
    }

    #[test]
    fn schedules_and_folder_contents() {
        assert_eq!(
            p(&["--run-schedule", "0a1b2c3d"]),
            Ok(Command::RunSchedule("0a1b2c3d".into()))
        );
        assert!(p(&["--run-schedule"]).is_err());
        assert_eq!(p(&["--remove-schedules"]), Ok(Command::RemoveSchedules));
        assert!(
            p(&["--shred-contents", "D:\\Scans"]).is_err(),
            "needs --yes"
        );
        let j = job(&["--shred-contents", "D:\\Scans", "--yes", "--method", "zero"]);
        assert_eq!(
            j.job,
            Job::Contents {
                folder: PathBuf::from("D:\\Scans")
            }
        );
        assert_eq!(j.method.as_deref(), Some("zero"));
        assert!(job(&["--shred-contents", "D:\\Scans", "--dry-run"]).dry_run);
        assert!(p(&["--shred-contents", "D:\\Scans", "--recycle-bin", "--yes"]).is_err());
        assert!(USAGE.contains("--shred-contents") && USAGE.contains("--run-schedule"));
    }

    #[test]
    fn plain_start_and_simple_commands() {
        assert_eq!(gui(&[]), GuiArgs::default());
        assert_eq!(p(&["--help"]), Ok(Command::Help));
        assert_eq!(p(&["--version"]), Ok(Command::Version));
        assert_eq!(p(&["--selftest"]), Ok(Command::Selftest));
        assert_eq!(p(&["--list-drives"]), Ok(Command::ListDrives));
        assert_eq!(p(&["--list-methods"]), Ok(Command::ListMethods));
        assert_eq!(p(&["--register-menu"]), Ok(Command::RegisterMenu));
        assert_eq!(p(&["--unregister-menu"]), Ok(Command::UnregisterMenu));
        assert!(p(&["--frobnicate"]).is_err());
        let g = gui(&[
            "--demo",
            "--screenshot",
            "out.png",
            "--view",
            "drives",
            "--light",
        ]);
        assert!(g.demo && g.light);
        assert_eq!(g.screenshot, Some(PathBuf::from("out.png")));
        assert_eq!(g.view.as_deref(), Some("drives"));
        assert!(gui(&["--pending"]).pending);
    }

    #[test]
    fn shred_needs_yes_to_run_headless() {
        // Without --yes the window opens with the items listed, to ask first.
        let g = gui(&["--shred", "E:\\a.txt", "E:\\Folder", "--method", "dod"]);
        assert_eq!(
            g.paths,
            [PathBuf::from("E:\\a.txt"), PathBuf::from("E:\\Folder")]
        );
        assert_eq!(g.method.as_deref(), Some("dod"));
        let j = job(&[
            "--shred",
            "E:\\a.txt",
            "E:\\b.txt",
            "--method",
            "gutmann",
            "--yes",
            "--verify",
        ]);
        assert_eq!(
            j.job,
            Job::Files(vec!["E:\\a.txt".into(), "E:\\b.txt".into()])
        );
        assert_eq!(j.method.as_deref(), Some("gutmann"));
        assert_eq!(j.verify, Some(Verify::Full));
        assert!(!j.dry_run);
        let j = job(&["--dry-run", "--shred", "E:\\a.txt", "--report", "r.html"]);
        assert!(j.dry_run);
        assert_eq!(j.report, Some(PathBuf::from("r.html")));
        assert!(p(&["--shred"]).is_err());
        assert!(p(&["--shred", "--yes"]).is_err());
        assert!(p(&["--shred", "x", "--method", "bogus", "--yes"]).is_err());
        assert!(p(&["--shred", "x", "--method"]).is_err());
        assert!(p(&["--shred", "x", "--recycle-bin"]).is_err());
    }

    #[test]
    fn mistakes_that_would_hit_the_wrong_target_are_errors() {
        for bad in [
            &["--demo", "--shred", "E:\\a", "--yes"][..],
            &["--demo", "--recycle-bin", "--yes"],
            &["--shred-contents", "E:\\My", "Files", "--yes"],
            &["--free-space", "E:", "F:", "--yes"],
            &["--free-space", "E:", "--free-space", "F:", "--yes"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            job(&["--shred", "E:\\a.txt", "-y"]).job,
            Job::Files(vec!["E:\\a.txt".into()])
        );
    }

    #[test]
    fn explorer_menu_arguments() {
        let g = gui(&["--menu", "C:\\Users\\Robin\\Desktop\\old file.txt"]);
        assert!(g.from_menu);
        assert_eq!(
            g.paths,
            [PathBuf::from("C:\\Users\\Robin\\Desktop\\old file.txt")]
        );
        // "D:\" arrives mangled as D:" because of the backslash before the quote.
        assert_eq!(gui(&["--menu", "D:\""]).paths, [PathBuf::from("D:\\")]);
        assert_eq!(clean_path("E:"), PathBuf::from("E:\\"));
        assert_eq!(drive_root_letter(&clean_path("d:\"")), Some('D'));
        assert_eq!(drive_root_letter(std::path::Path::new("D:\\x")), None);
        assert!(gui(&["--recycle-bin"]).recycle_bin);
        assert_eq!(gui(&["a.txt", "b.txt"]).paths.len(), 2);
    }

    #[test]
    fn destructive_device_jobs_need_typed_confirmation() {
        assert!(p(&["--wipe-volume", "E:"])
            .unwrap_err()
            .contains("--confirm E:"));
        assert!(
            p(&["--wipe-volume", "E:", "--yes"]).is_err(),
            "--yes is not enough"
        );
        assert!(p(&["--wipe-volume", "E:", "--confirm", "F:"]).is_err());
        assert_eq!(
            job(&["--wipe-volume", "e:", "--confirm", "E"]).job,
            Job::Volume { letter: 'E' }
        );
        assert!(job(&["--wipe-volume", "E:", "--dry-run"]).dry_run);
        assert!(p(&["--wipe-disk", "2"]).unwrap_err().contains("DISK2"));
        assert!(p(&["--wipe-disk", "2", "--confirm", "DISK3"]).is_err());
        assert!(p(&["--wipe-disk", "2", "--yes"]).is_err());
        assert_eq!(
            job(&["--wipe-disk", "2", "--confirm", "disk 2"]).job,
            Job::Disk { number: 2 }
        );
        assert!(p(&["--wipe-disk", "two", "--confirm", "DISK2"]).is_err());
        assert!(p(&["--wipe-volume", "nonsense", "--confirm", "nonsense"]).is_err());
    }

    #[test]
    fn free_space_recycle_bin_and_image() {
        assert!(p(&["--free-space", "E:"]).is_err());
        assert_eq!(
            job(&["--free-space", "E:", "--yes"]).job,
            Job::FreeSpace {
                letter: 'E',
                small_files: true
            }
        );
        assert_eq!(
            job(&["--free-space", "E:\\", "--yes", "--no-small-files"]).job,
            Job::FreeSpace {
                letter: 'E',
                small_files: false
            }
        );
        assert_eq!(job(&["--recycle-bin", "--yes"]).job, Job::RecycleBin);
        assert!(p(&["--wipe-image", "disk.img"]).is_err());
        let j = job(&[
            "--wipe-image",
            "disk.img",
            "--yes",
            "--verify",
            "sample",
            "--method",
            "custom:00,ff",
        ]);
        assert_eq!(
            j.job,
            Job::Image {
                path: "disk.img".into()
            }
        );
        assert_eq!(j.verify, Some(Verify::Sample));
        assert_eq!(parse_letter("e:\\"), Some('E'));
        assert_eq!(parse_letter("12"), None);
    }
}

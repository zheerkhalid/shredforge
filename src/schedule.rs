//! Schedules: jobs that Windows starts by itself, through Task Scheduler.
//!
//! A schedule is a line in `schedules.json` plus one task in the current
//! user's Task Scheduler that runs `ShredForge.exe --run-schedule <id>`.
//! What the job does is read from the list when it runs, never from the
//! task's command line, so a schedule that was removed or switched off in
//! ShredForge can no longer do anything even if its task were left behind.
//!
//! Only three kinds of job can be scheduled: the Recycle Bin, the free space
//! of a volume, and everything inside one folder. Whole volumes and disks
//! cannot. Every safety rule of the engine applies to a scheduled run exactly
//! as it does to a job started by hand.

use crate::jobs::Job;
use crate::util::display_path;
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Tasks are named `<prefix><id>` in the root of the user's task list.
pub const TASK_PREFIX: &str = "ShredForge schedule ";
const FILE: &str = "schedules.json";
pub const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    /// Shred whatever is in the Recycle Bin at that moment.
    RecycleBin,
    /// Wipe the free space of a volume.
    FreeSpace { letter: char },
    /// Shred everything inside a folder; the folder itself stays.
    Contents { folder: PathBuf },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum When {
    Daily,
    /// 0 = Monday … 6 = Sunday.
    Weekly {
        day: u8,
    },
    /// Day of the month, 1 to 28 (so it exists in every month).
    Monthly {
        day: u8,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub what: What,
    pub when: When,
    pub hour: u8,
    pub minute: u8,
    /// Algorithm id (`random`, `dod`, …).
    pub method: String,
    pub enabled: bool,
    pub created: String,
    /// The copy of ShredForge the Windows task starts.
    #[serde(default)]
    pub exe: String,
    /// The serial number of the volume the folder was on when the schedule was
    /// made (0: unknown). A drive letter can belong to another drive later.
    #[serde(default)]
    pub volume: u32,
}

impl Schedule {
    pub fn new(what: What, when: When, hour: u8, minute: u8, method: &str) -> Schedule {
        let mut id = [0u8; 4];
        crate::method::os_random(&mut id);
        let volume = match &what {
            What::Contents { folder } => crate::drives::volume_serial(folder),
            _ => 0,
        };
        Schedule {
            volume,
            id: id.iter().map(|b| format!("{b:02x}")).collect(),
            what,
            when,
            hour,
            minute,
            method: method.to_string(),
            enabled: true,
            created: crate::sys::timestamp(),
            exe: String::new(),
        }
    }

    /// `Shred the Recycle Bin`, `Wipe free space on E:`, …
    pub fn what_label(&self) -> String {
        match &self.what {
            What::RecycleBin => "Shred the Recycle Bin".into(),
            What::FreeSpace { letter } => format!("Wipe free space on {letter}:"),
            What::Contents { folder } => {
                format!("Shred everything inside {}", display_path(folder))
            }
        }
    }

    /// `Every day at 03:00`, `Every Monday at 03:00`, `On day 1 of every month at 03:00`
    pub fn when_label(&self) -> String {
        let time = format!("{:02}:{:02}", self.hour, self.minute);
        match self.when {
            When::Daily => format!("Every day at {time}"),
            When::Weekly { day } => {
                format!("Every {} at {time}", DAYS[day.min(6) as usize])
            }
            When::Monthly { day } => format!("On day {day} of every month at {time}"),
        }
    }

    /// How the schedule is named in reports; ends with the id in brackets.
    pub fn report_label(&self) -> String {
        format!(
            "{}, {} [{}]",
            self.what_label(),
            self.when_label().to_lowercase(),
            self.id
        )
    }

    /// Why this schedule must not run now, if it must not: the drive that has
    /// the letter today is not the one the folder was chosen on.
    pub fn other_drive(&self) -> Option<String> {
        let What::Contents { folder } = &self.what else {
            return None;
        };
        let now = crate::drives::volume_serial(folder);
        (self.volume != 0 && now != self.volume).then(|| {
            format!(
                "Refused: {} is not on the drive this schedule was made for (another drive may have its letter now, or it is not connected). Nothing was shredded. If this is intended, remove the schedule and create it again.",
                display_path(folder)
            )
        })
    }

    /// The job this schedule runs.
    pub fn job(&self, small_files: bool) -> Job {
        match &self.what {
            What::RecycleBin => Job::RecycleBin,
            What::FreeSpace { letter } => Job::FreeSpace {
                letter: *letter,
                small_files,
            },
            What::Contents { folder } => Job::Contents {
                folder: folder.clone(),
            },
        }
    }

    /// Checks the numbers and the id before anything is registered.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 16
            || !self.id.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Err("The schedule has no valid id.".into());
        }
        if self.hour > 23 || self.minute > 59 {
            return Err("The time must be between 00:00 and 23:59.".into());
        }
        match self.when {
            When::Weekly { day } if day > 6 => return Err("Choose a day of the week.".into()),
            When::Monthly { day } if !(1..=28).contains(&day) => {
                return Err("Choose a day of the month between 1 and 28.".into())
            }
            _ => {}
        }
        match &self.what {
            What::FreeSpace { letter } if !letter.is_ascii_alphabetic() => {
                Err("Choose a volume.".into())
            }
            What::Contents { folder } if !folder.is_absolute() => Err("Choose a folder.".into()),
            _ => Ok(()),
        }
    }

    pub fn task_name(&self, prefix: &str) -> String {
        format!("{prefix}{}", self.id)
    }

    /// The Task Scheduler definition. `today` is `(year, month, day)`: the
    /// first day the schedule counts from.
    pub fn task_xml(&self, exe: &Path, today: (u32, u32, u32)) -> String {
        let rule = match self.when {
            When::Daily => "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>".into(),
            When::Weekly { day } => format!(
                "<ScheduleByWeek><DaysOfWeek><{} /></DaysOfWeek><WeeksInterval>1</WeeksInterval></ScheduleByWeek>",
                DAYS[day.min(6) as usize]
            ),
            When::Monthly { day } => format!(
                "<ScheduleByMonth><DaysOfMonth><Day>{}</Day></DaysOfMonth><Months>{}</Months></ScheduleByMonth>",
                day.clamp(1, 28),
                MONTHS.iter().map(|m| format!("<{m} />")).collect::<String>()
            ),
        };
        format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>ShredForge</Author>
    <Description>{description}</Description>
  </RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:00</StartBoundary>
      <Enabled>true</Enabled>
      {rule}
    </CalendarTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT72H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>--run-schedule {id}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
            description = xml_escape(&format!(
                "{}, {}. Managed on the Schedule page of ShredForge.",
                self.what_label(),
                self.when_label().to_lowercase()
            )),
            y = today.0,
            mo = today.1,
            d = today.2,
            h = self.hour.min(23),
            mi = self.minute.min(59),
            command = xml_escape(&exe.to_string_lossy()),
            id = self.id,
        )
    }
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The schedules kept in `dir` (the ShredForge data folder).
pub fn load(dir: &Path) -> Vec<Schedule> {
    let Ok(text) = std::fs::read_to_string(dir.join(FILE)) else {
        return Vec::new();
    };
    if let Ok(list) = serde_json::from_str(&text) {
        return list;
    }
    // Damaged: keep a copy, and every schedule that can still be read.
    let _ = std::fs::write(dir.join("schedules.damaged.json"), &text);
    serde_json::from_str::<Vec<serde_json::Value>>(&text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect()
}

pub fn save(dir: &Path, list: &[Schedule]) -> Result<(), String> {
    if crate::core::is_demo() {
        return Err("Demo mode: schedules are not saved.".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&dir.join(FILE), &json)
        .map_err(|e| format!("Could not save the schedules: {e}"))
}

fn schtasks_exe() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("System32")
        .join("schtasks.exe")
}

fn schtasks(args: &[&str]) -> Result<String, String> {
    if crate::core::is_demo() {
        return Err("Demo mode: nothing is changed on this PC.".into());
    }
    let out = Command::new(schtasks_exe())
        .args(args)
        .creation_flags(crate::sys::CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Windows Task Scheduler could not be reached: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if text.is_empty() {
            "Windows Task Scheduler refused the request.".to_string()
        } else {
            format!("Windows Task Scheduler said: {text}")
        })
    }
}

/// Creates (or replaces) the Windows task of a schedule.
pub fn register(prefix: &str, schedule: &Schedule, exe: &Path) -> Result<(), String> {
    schedule.validate()?;
    let (y, mo, d, ..) = crate::sys::local_now();
    let xml = schedule.task_xml(exe, (y, mo, d));
    // Task Scheduler wants the definition as UTF-16 with a byte-order mark.
    let mut bytes = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let file = std::env::temp_dir().join(format!(
        "shredforge-task-{}-{}.xml",
        std::process::id(),
        schedule.id
    ));
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    let result = schtasks(&[
        "/Create",
        "/TN",
        &schedule.task_name(prefix),
        "/XML",
        &file.to_string_lossy(),
        "/F",
    ]);
    let _ = std::fs::remove_file(&file);
    result.map(|_| ())
}

/// Removes the Windows task of a schedule. A task that is already gone is fine.
pub fn unregister(prefix: &str, id: &str) -> Result<(), String> {
    let name = format!("{prefix}{id}");
    if !is_registered(prefix, id) {
        return Ok(());
    }
    schtasks(&["/Delete", "/TN", &name, "/F"]).map(|_| ())
}

pub fn is_registered(prefix: &str, id: &str) -> bool {
    schtasks(&["/Query", "/TN", &format!("{prefix}{id}")]).is_ok()
}

/// Removes the tasks of every schedule in the list (used when uninstalling).
pub fn unregister_all(prefix: &str, dir: &Path) -> usize {
    load(dir)
        .iter()
        .filter(|s| unregister(prefix, &s.id).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(what: What, when: When) -> Schedule {
        Schedule {
            id: "0a1b2c3d".into(),
            what,
            when,
            hour: 3,
            minute: 5,
            method: "random".into(),
            enabled: true,
            created: "2026-11-24 10:00:00".into(),
            exe: String::new(),
            volume: 0,
        }
    }

    #[test]
    fn a_folder_on_another_drive_is_refused() {
        let folder = std::env::temp_dir();
        let mut s = Schedule::new(
            What::Contents {
                folder: folder.clone(),
            },
            When::Daily,
            3,
            0,
            "random",
        );
        assert_ne!(s.volume, 0);
        assert_eq!(s.other_drive(), None);
        s.volume ^= 1;
        assert!(s.other_drive().unwrap().contains("Nothing was shredded"));
        // Schedules from before this check, and the other kinds of job.
        s.volume = 0;
        assert_eq!(s.other_drive(), None);
        let bin = Schedule::new(What::RecycleBin, When::Daily, 3, 0, "random");
        assert_eq!((bin.volume, bin.other_drive()), (0, None));
    }

    #[test]
    fn a_damaged_list_keeps_what_can_be_read() {
        let dir = std::env::temp_dir().join(format!("shredforge-sched-dmg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = sample(What::RecycleBin, When::Daily);
        let text = format!("[{},{{\"id\":5}}]", serde_json::to_string(&good).unwrap());
        std::fs::write(dir.join(FILE), &text).unwrap();
        assert_eq!(load(&dir), [good]);
        let kept = std::fs::read_to_string(dir.join("schedules.damaged.json")).unwrap();
        assert_eq!(kept, text);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn labels_say_what_and_when() {
        let s = sample(What::RecycleBin, When::Daily);
        assert_eq!(s.what_label(), "Shred the Recycle Bin");
        assert_eq!(s.when_label(), "Every day at 03:05");
        assert_eq!(
            s.report_label(),
            "Shred the Recycle Bin, every day at 03:05 [0a1b2c3d]"
        );
        let s = sample(What::FreeSpace { letter: 'E' }, When::Weekly { day: 6 });
        assert_eq!(s.what_label(), "Wipe free space on E:");
        assert_eq!(s.when_label(), "Every Sunday at 03:05");
        let s = sample(
            What::Contents {
                folder: "D:\\Scans".into(),
            },
            When::Monthly { day: 1 },
        );
        assert_eq!(s.what_label(), "Shred everything inside D:\\Scans");
        assert_eq!(s.when_label(), "On day 1 of every month at 03:05");
    }

    #[test]
    fn jobs_are_only_the_three_allowed_kinds() {
        assert_eq!(
            sample(What::RecycleBin, When::Daily).job(true),
            Job::RecycleBin
        );
        assert_eq!(
            sample(What::FreeSpace { letter: 'E' }, When::Daily).job(false),
            Job::FreeSpace {
                letter: 'E',
                small_files: false
            }
        );
        let j = sample(
            What::Contents {
                folder: "D:\\Scans".into(),
            },
            When::Daily,
        )
        .job(true);
        assert_eq!(
            j,
            Job::Contents {
                folder: "D:\\Scans".into()
            }
        );
        assert!(!j.needs_admin());
    }

    #[test]
    fn validation_catches_bad_numbers() {
        assert!(sample(What::RecycleBin, When::Daily).validate().is_ok());
        let mut s = sample(What::RecycleBin, When::Daily);
        s.hour = 24;
        assert!(s.validate().is_err());
        assert!(sample(What::RecycleBin, When::Weekly { day: 7 })
            .validate()
            .is_err());
        assert!(sample(What::RecycleBin, When::Monthly { day: 0 })
            .validate()
            .is_err());
        assert!(sample(What::RecycleBin, When::Monthly { day: 29 })
            .validate()
            .is_err());
        assert!(sample(
            What::Contents {
                folder: "relative".into()
            },
            When::Daily
        )
        .validate()
        .is_err());
        let mut s = sample(What::RecycleBin, When::Daily);
        s.id = "x\" /RU SYSTEM".into();
        assert!(s.validate().is_err(), "ids cannot smuggle arguments");
        assert_eq!(
            Schedule::new(What::RecycleBin, When::Daily, 1, 2, "zero")
                .id
                .len(),
            8
        );
    }

    #[test]
    fn task_definition_is_well_formed() {
        let exe = Path::new("C:\\Tools & Apps\\ShredForge.exe");
        let s = sample(What::RecycleBin, When::Daily);
        let xml = s.task_xml(exe, (2026, 11, 24));
        assert!(xml.contains("<StartBoundary>2026-11-24T03:05:00</StartBoundary>"));
        assert!(xml.contains("<DaysInterval>1</DaysInterval>"));
        assert!(xml.contains("<Command>C:\\Tools &amp; Apps\\ShredForge.exe</Command>"));
        assert!(xml.contains("<Arguments>--run-schedule 0a1b2c3d</Arguments>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains("<StartWhenAvailable>true</StartWhenAvailable>"));
        // What the job does is never on the command line.
        assert!(!xml.contains("--yes") && !xml.contains("--shred"));
        let xml = sample(What::RecycleBin, When::Weekly { day: 2 }).task_xml(exe, (2026, 1, 2));
        assert!(xml.contains("<DaysOfWeek><Wednesday /></DaysOfWeek>"));
        let xml = sample(
            What::Contents {
                folder: "D:\\A<B>".into(),
            },
            When::Monthly { day: 15 },
        )
        .task_xml(exe, (2026, 1, 2));
        assert!(xml.contains("<Day>15</Day>"));
        assert!(xml.contains("<January /><February />"));
        assert!(xml.contains("D:\\A&lt;B&gt;"));
        assert_eq!(xml.matches("<Task ").count(), 1);
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
    }

    #[test]
    fn list_round_trip_and_tolerant_loading() {
        let dir =
            std::env::temp_dir().join(format!("shredforge-sched-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load(&dir).is_empty());
        let list = vec![
            sample(What::RecycleBin, When::Daily),
            sample(
                What::Contents {
                    folder: "D:\\Scans".into(),
                },
                When::Weekly { day: 0 },
            ),
        ];
        save(&dir, &list).unwrap();
        assert_eq!(load(&dir), list);
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert!(load(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Registers a real task with Windows under a throwaway name, checks it
    /// and removes it again. The task is harmless whatever happens: its id is
    /// in no schedule list, so `--run-schedule` would refuse to do anything.
    #[test]
    fn a_task_is_registered_found_and_removed() {
        let prefix = format!("ShredForge test {} ", std::process::id());
        let s = sample(What::RecycleBin, When::Monthly { day: 28 });
        // Not a program at all: even a task left behind could start nothing.
        let exe = std::env::temp_dir().join("shredforge-test-not-a-program.exe");
        assert!(!is_registered(&prefix, &s.id));
        register(&prefix, &s, &exe).expect("task created");
        assert!(is_registered(&prefix, &s.id));
        // Registering again replaces it rather than failing.
        register(&prefix, &s, &exe).expect("task replaced");
        unregister(&prefix, &s.id).expect("task removed");
        assert!(!is_registered(&prefix, &s.id));
        // Removing what is not there is not an error.
        unregister(&prefix, &s.id).unwrap();
    }
}

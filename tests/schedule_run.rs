//! `--run-schedule` must refuse a saved schedule that no longer validates,
//! even when that schedule is switched on.

use std::process::Command;

#[test]
fn run_schedule_refuses_a_schedule_that_is_no_longer_valid() {
    let root = std::env::temp_dir().join(format!("shredforge-schedule-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let folder = root.join("keep");
    let data = root.join("ShredForge");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let canary = folder.join("canary.txt");
    std::fs::write(&canary, b"leave me").unwrap();

    // hour 24 is rejected by Schedule::validate. The folder is absolute, so
    // without that check the run would shred the canary.
    let folder_json = folder.to_string_lossy().replace('\\', "\\\\");
    let json = format!(
        r#"[{{"id":"abcd1234","what":{{"Contents":{{"folder":"{folder_json}"}}}},"when":"Daily","hour":24,"minute":0,"method":"zero","enabled":true,"created":"test","exe":""}}]"#
    );
    std::fs::write(data.join("schedules.json"), json).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_ShredForge"))
        .args(["--run-schedule", "abcd1234"])
        .env("LOCALAPPDATA", &root)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "stderr: {err}");
    assert!(err.contains("not valid any more"), "stderr: {err}");
    assert_eq!(std::fs::read(&canary).unwrap(), b"leave me");

    let _ = std::fs::remove_dir_all(&root);
}

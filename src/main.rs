#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use shredforge::cli::{self, CliJob, Command, GuiArgs};
use shredforge::core::Control;
use shredforge::drives::Topology;
use shredforge::jobs::{self, JobOptions};
use shredforge::method::Method;
use shredforge::report::{JobKind, Outcome, Report};
use shredforge::settings::Settings;
use shredforge::ui::{self, Options};
use shredforge::util::human_size;
use shredforge::{context_menu, handoff, schedule, sys};
use std::time::{Duration, Instant};

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match cli::parse(&args) {
        Ok(c) => c,
        Err(e) => {
            sys::attach_parent_console();
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    match command {
        Command::Gui(gui) => open_window(gui),
        other => {
            sys::attach_parent_console();
            std::process::exit(headless(other));
        }
    }
}

fn open_window(gui: GuiArgs) -> eframe::Result<()> {
    let mut lock = None;
    if !gui.demo && gui.screenshot.is_none() {
        lock = sys::first_instance();
        if lock.is_none() && gui.from_menu && !gui.paths.is_empty() {
            // Another window is already collecting: hand the path over and leave.
            if handoff::send(&sys::app_dir(), &gui.paths).is_ok() {
                return Ok(());
            }
        }
    }
    let options = Options {
        demo: gui.demo,
        screenshot: gui.screenshot,
        view: gui.view.or_else(|| std::env::var("SHREDFORGE_VIEW").ok()),
        light: gui.light,
        paths: gui.paths,
        recycle_bin: gui.recycle_bin,
        pending: gui.pending,
        method: gui.method,
        lock,
    };
    ui::run(options, window_icon())
}

fn headless(command: Command) -> i32 {
    match command {
        Command::Help => {
            println!("{}", cli::USAGE);
            0
        }
        Command::Version => {
            println!("ShredForge {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Command::Selftest => match shredforge::selftest::run() {
            Ok(log) => {
                for line in log {
                    println!("{line}");
                }
                println!("SELFTEST PASSED");
                0
            }
            Err(e) => {
                println!("{e}");
                println!("SELFTEST FAILED");
                1
            }
        },
        Command::ListMethods => {
            for m in Method::builtin() {
                println!("{:<13} {}", m.id, m.name);
                println!(
                    "{:<13}   {} - {}",
                    "",
                    m.pass_list(),
                    m.speed().to_lowercase()
                );
            }
            println!(
                "{:<13} your own passes, for example custom:random,00,ff",
                "custom:<...>"
            );
            println!("\n{}", shredforge::method::HONEST_NOTE);
            0
        }
        Command::ListDrives => {
            let t = Topology::real();
            println!("Volumes");
            for v in &t.volumes {
                println!(
                    "  {}:  {:<24} {:<6} {:>10}  {:<7} {}",
                    v.letter,
                    v.label,
                    v.fs,
                    human_size(v.total),
                    v.media.label(),
                    v.protected_reason()
                        .map(|r| format!("PROTECTED ({r})"))
                        .unwrap_or_default()
                );
            }
            println!("Physical disks");
            for d in &t.disks {
                let vols: Vec<String> = t
                    .volumes_on_disk(d.number)
                    .iter()
                    .map(|v| format!("{}:", v.letter))
                    .collect();
                println!(
                    "  {}   {:<32} {:<6} {:>10}  {:<7} [{}] {}",
                    d.number,
                    d.model,
                    d.bus,
                    human_size(d.size),
                    d.media.label(),
                    vols.join(" "),
                    t.disk_protected_reason(d.number)
                        .map(|r| format!("PROTECTED ({r})"))
                        .unwrap_or_default()
                );
            }
            0
        }
        Command::RegisterMenu => {
            let exe = std::env::current_exe().unwrap_or_default();
            report_result(
                context_menu::register(context_menu::CLASSES, &exe),
                "Explorer menu entry added.",
            )
        }
        Command::UnregisterMenu => report_result(
            context_menu::unregister(context_menu::CLASSES),
            "Explorer menu entry removed.",
        ),
        Command::RunSchedule(id) => run_schedule(&id),
        Command::RemoveSchedules => {
            let n = schedule::unregister_all(schedule::TASK_PREFIX, &sys::app_dir());
            println!("Removed {n} scheduled task(s) from Windows Task Scheduler.");
            0
        }
        Command::Run(job) => run_job(job, None),
        Command::Gui(_) => 0,
    }
}

fn report_result(result: Result<(), String>, ok: &str) -> i32 {
    match result {
        Ok(()) => {
            println!("{ok}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            6
        }
    }
}

/// What Windows Task Scheduler starts. The job comes from the list kept by
/// the Schedule page: an id that is not in it (removed, or never there) or a
/// schedule that is switched off does nothing.
fn run_schedule(id: &str) -> i32 {
    let dir = sys::app_dir();
    let Some(s) = schedule::load(&dir).into_iter().find(|s| s.id == id) else {
        eprintln!("There is no schedule {id} any more. Nothing was done.");
        // (A task cannot remove itself: Windows waits for it to end first.)
        return 3;
    };
    if !s.enabled {
        println!("This schedule is switched off. Nothing was done.");
        return 0;
    }
    let settings = Settings::load(&dir);
    if let Some(why) = s.other_drive() {
        eprintln!("{why}");
        let mut report = Report::new(JobKind::Files, &s.what_label());
        report.outcome = Outcome::Refused;
        report.errors.push(why);
        report.schedule = s.report_label();
        report.finished = sys::timestamp();
        if let Err(e) = report.save(&dir.join("reports"), settings.html_reports) {
            eprintln!("The report could not be saved: {e}");
        }
        return report.outcome.exit_code();
    }
    run_job(
        CliJob {
            job: s.job(settings.small_files),
            method: Some(s.method.clone()),
            verify: None,
            dry_run: false,
            report: None,
        },
        Some(s.report_label()),
    )
}

fn run_job(cli: CliJob, schedule: Option<String>) -> i32 {
    let settings = Settings::load(&sys::app_dir());
    let method = match &cli.method {
        Some(id) => match Method::resolve(id, &settings.custom_passes) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        },
        None => settings.default_method(),
    };
    // A job a safety rule forbids is reported as refused, with or without rights.
    let allowed = match &cli.job {
        jobs::Job::Volume { letter } => {
            shredforge::safety::check_volume_wipe(&Topology::real(), *letter).is_ok()
        }
        jobs::Job::Disk { number } => {
            shredforge::safety::check_disk_wipe(&Topology::real(), *number).is_ok()
        }
        _ => true,
    };
    if allowed && cli.job.needs_admin() && !cli.dry_run && !sys::is_elevated() {
        eprintln!("Wiping a volume or disk needs administrator rights. Run this from an elevated terminal.");
        return 5;
    }
    let opts = JobOptions {
        method,
        verify_files: cli
            .verify
            .map(|v| v != shredforge::core::Verify::None)
            .unwrap_or(settings.verify_files),
        verify_devices: cli.verify.unwrap_or(settings.verify_devices),
        rename_rounds: settings.rename_rounds,
        dry_run: cli.dry_run,
        identity: None,
    };
    println!(
        "ShredForge: {} with {}",
        cli.job.title(&Topology::real()),
        opts.method.name
    );
    let ctl = Control::new();
    let mut last = Instant::now();
    let mut report = jobs::run(&cli.job, &opts, &ctl, &mut |p| {
        if last.elapsed() >= Duration::from_secs(2) && p.total > 0 {
            last = Instant::now();
            println!(
                "  {:5.1} %  {} of {}  pass {}/{}  {}",
                p.done as f64 * 100.0 / p.total as f64,
                human_size(p.done),
                human_size(p.total),
                p.pass.max(1),
                p.passes.max(1),
                p.phase
            );
        }
    });
    report.schedule = schedule.unwrap_or_default();
    println!();
    print!("{}", report.to_text());
    if !cli.dry_run {
        match report.save(&sys::app_dir().join("reports"), settings.html_reports) {
            Ok(path) => println!("\nReport saved: {}", path.display()),
            Err(e) => eprintln!("\nThe report could not be saved: {e}"),
        }
    }
    if let Some(path) = &cli.report {
        if let Err(e) = report.export(path) {
            eprintln!("{e}");
        }
    }
    report.outcome.exit_code()
}

fn window_icon() -> egui::IconData {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/icon-256.png"));
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.into_rgba8();
            let (width, height) = rgba.dimensions();
            egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        }
        Err(_) => egui::IconData::default(),
    }
}

//! Application state, background work plumbing and the window frame
//! (header, navigation rail, dialogs, toasts).

use super::pages3::ScheduleDraft;
use super::theme::{self, pal, pal_ctx, regular, semibold, Icon};
use super::widgets;
use crate::cli::drive_root_letter;
use crate::core::{Control, Progress};
use crate::drives::{Identity, Media, Topology};
use crate::jobs::{Job, JobOptions};
use crate::method::{Method, HONEST_NOTE};
use crate::recycle::BinItem;
use crate::report::{JobKind, Report};
use crate::safety::{self, Guard, GuardPaths};
use crate::schedule::{self, Schedule};
use crate::settings::Settings;
use crate::sys::{self, InstanceLock};
use crate::util::{display_path, group_digits, human_size, plural};
use crate::{context_menu, demo, handoff};
use eframe::egui::{
    self, vec2, Align, Align2, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, RichText,
    Sense, Stroke, TextureHandle, Ui,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How the app was started.
#[derive(Default)]
pub struct Options {
    /// Show invented data and never change the system.
    pub demo: bool,
    /// Render one frame of the chosen view to this PNG, then exit.
    pub screenshot: Option<PathBuf>,
    /// Which page or dialog to open first.
    pub view: Option<String>,
    /// Force the light theme (for screenshots).
    pub light: bool,
    /// Items to put in the shred list.
    pub paths: Vec<PathBuf>,
    pub recycle_bin: bool,
    /// Offer the files remembered for this sign-in.
    pub pending: bool,
    /// Algorithm chosen on the command line.
    pub method: Option<String>,
    /// This copy collects the paths other copies hand over.
    pub lock: Option<InstanceLock>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Shred,
    FreeSpace,
    Drives,
    Recycle,
    Schedule,
    Reports,
    Methods,
    Settings,
}

/// One row of the shred list.
pub struct ListItem {
    pub path: PathBuf,
    pub is_folder: bool,
    pub is_link: bool,
    pub files: Option<u64>,
    pub bytes: Option<u64>,
    /// Why a safety rule keeps this item out of the job.
    pub refusal: Option<String>,
    pub media: Media,
}

pub enum Msg {
    Sized(PathBuf, u64, u64),
    Topology(Box<Topology>),
    Bin(Vec<BinItem>),
    Progress(Progress),
    Finished(Box<Report>),
}

/// A job in progress.
pub struct Running {
    pub title: String,
    pub kind: JobKind,
    pub ctl: Arc<Control>,
    pub progress: Progress,
    pub started: Instant,
    /// Bytes per second, smoothed.
    pub speed: f64,
    last: (Instant, u64),
    /// Screenshots show fixed numbers.
    pub fixed_elapsed: Option<u64>,
}

/// Which algorithm the picker is choosing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickTarget {
    /// For the jobs started from now on.
    Session,
    /// The default kept in Settings.
    Default,
}

/// The "are you sure" dialog. Every job goes through it.
pub struct Confirm {
    pub job: Job,
    pub title: String,
    pub intro: String,
    /// What will be destroyed.
    pub lines: Vec<String>,
    pub facts: Vec<(String, String)>,
    pub notes: Vec<String>,
    /// Text that must be typed before the button unlocks.
    pub expect: Option<String>,
    pub prompt: String,
    pub typed: String,
    pub button: String,
    /// The job is on flash storage: `(type, the drive accepts TRIM)`.
    pub flash: Option<(Media, bool)>,
    /// Which drive the dialog is about, for jobs that erase a whole one.
    pub identity: Option<Identity>,
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub born: Instant,
}

struct Shot {
    path: PathBuf,
    frames: u32,
    requested: bool,
}

pub struct App {
    pub(super) app_dir: PathBuf,
    pub(super) demo: bool,
    pub(super) elevated: bool,
    pub(super) settings: Settings,
    pub(super) guard: Guard,
    pub(super) tab: Tab,

    pub(super) topo: Topology,
    pub(super) topo_loading: bool,
    pub(super) items: Vec<ListItem>,
    pub(super) selected: Option<usize>,
    /// The algorithm for the jobs of this session.
    pub(super) method_id: String,
    pub(super) verify_files: bool,
    pub(super) free_letter: Option<char>,
    pub(super) bin: Vec<BinItem>,
    pub(super) bin_loaded: bool,
    /// The deleted items that are ticked (by the place of their record or data).
    pub(super) bin_picked: HashSet<PathBuf>,
    /// The window was closed while a job runs: ask first.
    close_open: bool,
    /// Close the window as soon as the cancelled job has ended.
    closing: bool,
    pub(super) reports: Vec<Report>,
    pub(super) report_open: usize,
    pub(super) custom_draft: String,
    pub(super) menu_status: context_menu::MenuStatus,
    pub(super) schedules: Vec<Schedule>,
    pub(super) schedule_draft: Option<ScheduleDraft>,
    /// The window is in its small "drop files here" form.
    pub(super) mini: bool,
    /// Size and maximised state of the full window while it is small.
    pub(super) full_window: Option<(egui::Vec2, bool)>,
    /// Whether Windows sends TRIM when files are deleted, if known.
    pub(super) windows_trim: Option<bool>,

    pub(super) running: Option<Running>,
    pub(super) done: Option<Report>,
    pub(super) confirm: Option<Confirm>,
    pub(super) picker: Option<PickTarget>,
    pub(super) about_open: bool,
    pub(super) welcome_open: bool,
    pub(super) welcome_checked: bool,
    pub(super) toasts: Vec<Toast>,

    pub(super) tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub(super) logo: Option<TextureHandle>,
    shot: Option<Shot>,
    lock: Option<InstanceLock>,
    last_inbox: Instant,
    measure_ctl: Arc<Control>,
}

/// Starts the window.
pub fn run(options: Options, icon: egui::IconData) -> eframe::Result<()> {
    crate::core::set_demo(options.demo);
    let viewport = egui::ViewportBuilder::default()
        .with_title(if options.demo {
            "ShredForge (demo)"
        } else {
            "ShredForge"
        })
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([1000.0, 640.0])
        .with_drag_and_drop(true)
        .with_icon(icon.clone());
    let native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "ShredForge",
        native,
        Box::new(move |cc| Ok(Box::new(App::new(cc, options, icon)))),
    )
}

/// Upper case without spaces or colons: how typed confirmations are compared.
pub(super) fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .flat_map(|c| c.to_uppercase())
        .collect()
}

pub(super) fn modal_frame(ctx: &egui::Context, margin: i8) -> Frame {
    let p = pal_ctx(ctx);
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(margin))
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, mut options: Options, icon: egui::IconData) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        let demo = options.demo;
        // Nothing is read from or written to this folder in demo mode; an
        // invented path keeps the real user name out of screenshots.
        let app_dir = if demo {
            PathBuf::from("C:\\Users\\Alex\\AppData\\Local\\ShredForge")
        } else {
            sys::app_dir()
        };
        let (mut settings, damaged) = if demo {
            let s = Settings {
                welcomed: true,
                ..Default::default()
            };
            (s, None)
        } else {
            Settings::load_reporting(&app_dir)
        };
        if options.light {
            settings.theme = crate::settings::ThemeChoice::Light;
        }
        theme::apply_choice(ctx, settings.theme);
        let logo = (icon.width > 0).then(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            ctx.load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        let method_id = options
            .method
            .clone()
            .filter(|m| Method::resolve(m, &settings.custom_passes).is_ok())
            .map(|m| {
                Method::resolve(&m, &settings.custom_passes)
                    .map(|x| x.id)
                    .unwrap_or(m)
            })
            .unwrap_or_else(|| settings.default_method().id);
        let (tx, rx) = channel();
        let exe = std::env::current_exe().unwrap_or_default();
        let mut app = App {
            guard: if demo {
                Guard::new(&GuardPaths {
                    windows: Some("C:\\Windows".into()),
                    program_dirs: vec!["C:\\Program Files".into()],
                    profile: Some("C:\\Users\\Alex".into()),
                    users_dir: Some("C:\\Users".into()),
                    ..Default::default()
                })
            } else {
                Guard::real()
            },
            elevated: if demo { false } else { sys::is_elevated() },
            verify_files: settings.verify_files,
            welcome_open: !settings.welcomed,
            custom_draft: settings.custom_passes.clone(),
            menu_status: if demo {
                context_menu::MenuStatus::On
            } else {
                context_menu::status(context_menu::CLASSES, &exe)
            },
            reports: if demo {
                demo::reports()
            } else {
                crate::report::load_all(&app_dir.join("reports"))
            },
            schedules: if demo {
                demo::schedules()
            } else {
                schedule::load(&app_dir)
            },
            schedule_draft: None,
            mini: false,
            full_window: None,
            windows_trim: crate::drives::windows_trim_enabled(),
            app_dir,
            demo,
            settings,
            tab: Tab::Shred,
            topo: if demo {
                demo::topology()
            } else {
                Topology::default()
            },
            topo_loading: false,
            items: Vec::new(),
            selected: None,
            method_id,
            free_letter: None,
            bin: Vec::new(),
            bin_loaded: false,
            bin_picked: HashSet::new(),
            close_open: false,
            closing: false,
            report_open: 0,
            running: None,
            done: None,
            confirm: None,
            picker: None,
            about_open: false,
            welcome_checked: false,
            toasts: Vec::new(),
            tx,
            rx,
            logo,
            shot: options.screenshot.clone().map(|path| Shot {
                path,
                frames: 0,
                requested: false,
            }),
            lock: options.lock.take(),
            last_inbox: Instant::now(),
            measure_ctl: Arc::new(Control::new()),
        };
        if demo {
            for d in demo::list_items() {
                let media = app.topo.media_of(&d.path);
                app.items.push(ListItem {
                    path: d.path,
                    is_folder: d.is_folder,
                    is_link: d.is_link,
                    files: Some(d.files),
                    bytes: Some(d.bytes),
                    refusal: d.refusal,
                    media,
                });
            }
            app.bin = demo::bin_items();
            app.bin_loaded = true;
        } else {
            app.reload_topology(ctx);
            let mut paths = std::mem::take(&mut options.paths);
            if options.pending {
                paths.extend(handoff::take_pending(&app.app_dir, handoff::RUN_ONCE));
            }
            app.add_paths(ctx, paths);
            if options.recycle_bin {
                app.tab = Tab::Recycle;
            }
            if options.screenshot.is_none() {
                app.repoint_schedules(&exe);
            }
        }
        if let Some(text) = damaged {
            app.toast(text, true);
        }
        app.apply_view(options.view.as_deref().unwrap_or(""));
        app
    }

    /// Scheduled tasks start a particular copy of ShredForge. If this copy
    /// lives somewhere else (a portable folder that was moved), point the
    /// tasks of the schedules that are switched on at this one.
    fn repoint_schedules(&mut self, exe: &std::path::Path) {
        let here = exe.to_string_lossy().into_owned();
        let stale: Vec<Schedule> = self
            .schedules
            .iter()
            .filter(|s| s.enabled && s.exe != here)
            .cloned()
            .collect();
        if stale.is_empty() || here.is_empty() {
            return;
        }
        for s in self.schedules.iter_mut().filter(|s| s.enabled) {
            s.exe = here.clone();
        }
        let _ = schedule::save(&self.app_dir, &self.schedules);
        let exe = exe.to_path_buf();
        std::thread::spawn(move || {
            for s in stale {
                let _ = schedule::register(schedule::TASK_PREFIX, &s, &exe);
            }
        });
    }

    /// Opens the page or dialog named on the command line.
    fn apply_view(&mut self, view: &str) {
        match view {
            "schedule" => self.tab = Tab::Schedule,
            "schedule-new" => {
                self.tab = Tab::Schedule;
                self.schedule_draft = Some(ScheduleDraft {
                    kind: 2,
                    folder: Some(PathBuf::from("D:\\Scans\\To destroy")),
                    typed: "SHRED".into(),
                    when: 0,
                    hour: 23,
                    ..Default::default()
                });
            }
            "mini" => self.mini = true,
            "empty" => self.items.clear(),
            "freespace" | "free-space" => {
                self.tab = Tab::FreeSpace;
                self.free_letter = Some('D');
            }
            "drives" => self.tab = Tab::Drives,
            "recycle" => {
                self.tab = Tab::Recycle;
                if self.demo {
                    // Show what ticking single items looks like.
                    self.bin_picked = [0, 2, 5]
                        .iter()
                        .filter_map(|i| self.bin.get(*i)?.key().cloned())
                        .collect();
                }
            }
            "reports" | "history" => {
                self.tab = Tab::Reports;
                self.report_open = 1;
            }
            "algorithms" | "methods" => self.tab = Tab::Methods,
            "settings" => self.tab = Tab::Settings,
            "about" => self.about_open = true,
            "welcome" => self.welcome_open = true,
            "picker" => self.picker = Some(PickTarget::Session),
            "confirm" => self.ask_files(),
            "wipe-confirm" | "disk-confirm" => {
                self.tab = Tab::Drives;
                self.ask(Job::Disk { number: 2 });
                if let Some(c) = &mut self.confirm {
                    c.typed = "DISK 2".into();
                }
            }
            "progress" | "closing" if self.demo => {
                self.close_open = view == "closing";
                self.running = Some(Running {
                    title: "Shredding 7 items".into(),
                    kind: JobKind::Files,
                    ctl: Arc::new(Control::new()),
                    progress: Progress {
                        phase: "Overwriting".into(),
                        item: "D:\\Backups\\old-laptop-2018.zip".into(),
                        pass: 1,
                        passes: 1,
                        pass_label: "random".into(),
                        done: 12_840_000_000,
                        total: 31_826_000_000,
                        items_done: 251,
                        items_total: 2150,
                    },
                    started: Instant::now(),
                    speed: 148.0 * 1024.0 * 1024.0,
                    last: (Instant::now(), 0),
                    fixed_elapsed: Some(83),
                });
            }
            "done" if self.demo => self.done = Some(demo::finished_report()),
            _ => {}
        }
    }

    // ----------------------------------------------------------------------------------
    // Data
    // ----------------------------------------------------------------------------------

    pub(super) fn reload_topology(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        self.topo_loading = true;
        let (tx, c) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let topo = Topology::real();
            let bin = crate::recycle::list(&topo);
            let _ = tx.send(Msg::Topology(Box::new(topo)));
            let _ = tx.send(Msg::Bin(bin));
            c.request_repaint();
        });
    }

    pub(super) fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            error,
            born: Instant::now(),
        });
    }

    pub(super) fn current_method(&self) -> Method {
        Method::resolve(&self.method_id, &self.settings.custom_passes)
            .unwrap_or_else(|_| self.settings.default_method())
    }

    pub(super) fn save_settings(&mut self) {
        if !self.demo {
            if let Err(e) = self.settings.save(&self.app_dir) {
                self.toast(e, true);
            }
        }
    }

    /// Adds files and folders to the shred list. A drive root opens the
    /// volume wipe confirmation instead: drives are never shredded as folders.
    pub(super) fn add_paths(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let mut added = 0;
        for path in paths {
            if path.as_os_str().is_empty() {
                continue;
            }
            let path = crate::util::full_path(&path);
            if let Some(letter) = drive_root_letter(&path) {
                self.tab = Tab::Drives;
                if self.topo_loading {
                    self.topo = Topology::real();
                    self.topo_loading = false;
                }
                self.ask(Job::Volume { letter });
                continue;
            }
            let key = crate::util::norm(&path);
            if self.items.iter().any(|i| crate::util::norm(&i.path) == key) {
                continue;
            }
            let meta = std::fs::symlink_metadata(crate::util::long_path(&path));
            let Ok(meta) = meta else {
                self.toast(format!("Not found: {}", display_path(&path)), true);
                continue;
            };
            let is_link = safety::is_link(&path);
            let refusal = self.guard.check_path(&path).err().map(|e| e.to_string());
            let is_folder = meta.is_dir();
            let item = ListItem {
                media: self.topo.media_of(&path),
                is_folder,
                is_link,
                files: (!is_folder || is_link || refusal.is_some()).then_some(if is_folder {
                    0
                } else {
                    1
                }),
                bytes: (!is_folder || is_link || refusal.is_some()).then_some(if is_folder {
                    0
                } else {
                    meta.len()
                }),
                refusal,
                path: path.clone(),
            };
            let measure = item.files.is_none();
            self.items.push(item);
            added += 1;
            if measure {
                let (tx, c, ctl) = (self.tx.clone(), ctx.clone(), self.measure_ctl.clone());
                std::thread::spawn(move || {
                    let (files, bytes) = crate::shred::measure(std::slice::from_ref(&path), &ctl);
                    let _ = tx.send(Msg::Sized(path, files, bytes));
                    c.request_repaint();
                });
            }
        }
        if added > 0 {
            self.tab = Tab::Shred;
            self.done = None;
        }
    }

    fn drain_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Sized(path, files, bytes) => {
                    if let Some(i) = self.items.iter_mut().find(|i| i.path == path) {
                        i.files = Some(files);
                        i.bytes = Some(bytes);
                    }
                }
                Msg::Topology(t) => {
                    self.topo = *t;
                    self.topo_loading = false;
                    for i in &mut self.items {
                        i.media = self.topo.media_of(&i.path);
                    }
                }
                Msg::Bin(items) => {
                    self.bin = items;
                    let there: HashSet<PathBuf> =
                        self.bin.iter().filter_map(|i| i.key().cloned()).collect();
                    self.bin_picked.retain(|p| there.contains(p));
                    self.bin_loaded = true;
                }
                Msg::Progress(p) => {
                    if let Some(r) = &mut self.running {
                        let now = Instant::now();
                        let dt = now.duration_since(r.last.0).as_secs_f64();
                        if dt >= 0.5 && !r.ctl.is_paused() {
                            let inst = p.done.saturating_sub(r.last.1) as f64 / dt;
                            r.speed = if r.speed <= 0.0 {
                                inst
                            } else {
                                r.speed * 0.7 + inst * 0.3
                            };
                            r.last = (now, p.done);
                        } else if r.ctl.is_paused() {
                            r.last = (now, p.done);
                        }
                        r.progress = p;
                    }
                }
                Msg::Finished(report) => self.job_finished(ctx, *report),
            }
        }
    }

    // ----------------------------------------------------------------------------------
    // Jobs
    // ----------------------------------------------------------------------------------

    /// Totals of the items that would really be shredded: `(items, files, bytes, still counting)`.
    pub(super) fn list_totals(&self) -> (usize, u64, u64, bool) {
        let ok: Vec<&ListItem> = self.items.iter().filter(|i| i.refusal.is_none()).collect();
        (
            ok.len(),
            ok.iter().map(|i| i.files.unwrap_or(0)).sum(),
            ok.iter().map(|i| i.bytes.unwrap_or(0)).sum(),
            ok.iter().any(|i| i.files.is_none()),
        )
    }

    /// Opens the confirmation for the shred list.
    pub(super) fn ask_files(&mut self) {
        let paths: Vec<PathBuf> = self
            .items
            .iter()
            .filter(|i| i.refusal.is_none())
            .map(|i| i.path.clone())
            .collect();
        if paths.is_empty() {
            self.toast("There is nothing in the list that can be shredded.", true);
            return;
        }
        self.ask(Job::Files(paths));
    }

    /// Builds the confirmation dialog for a job. Jobs a safety rule forbids
    /// never get that far.
    pub(super) fn ask(&mut self, job: Job) {
        let method = self.current_method();
        let mut c = Confirm {
            title: String::new(),
            intro: String::new(),
            lines: Vec::new(),
            facts: Vec::new(),
            notes: Vec::new(),
            expect: None,
            prompt: String::new(),
            typed: String::new(),
            button: "Shred permanently".into(),
            job: job.clone(),
            flash: None,
            identity: None,
        };
        match &job {
            Job::Files(paths) => {
                let (count, files, bytes, counting) = self.list_totals();
                let mut folders = 0;
                let mut flash = false;
                for i in self.items.iter().filter(|i| paths.contains(&i.path)) {
                    let detail = if i.is_link {
                        "link: only the link is removed".to_string()
                    } else if i.is_folder {
                        folders += 1;
                        match (i.files, i.bytes) {
                            (Some(f), Some(b)) => {
                                format!("folder, {}, {}", plural(f, "file", "files"), human_size(b))
                            }
                            _ => "folder, still counting".into(),
                        }
                    } else {
                        human_size(i.bytes.unwrap_or(0))
                    };
                    flash |= i.media.is_flash();
                    if i.media.is_flash() && c.flash.is_none() {
                        c.flash = Some((i.media, self.topo.trim_of(&i.path)));
                    }
                    c.lines
                        .push(format!("{}  ({detail})", display_path(&i.path)));
                }
                c.title = format!(
                    "Shred {} permanently?",
                    plural(count as u64, "item", "items")
                );
                c.intro = format!(
                    "{}{} will be overwritten and deleted. This cannot be undone, not by ShredForge and not by recovery software.",
                    plural(files, "file", "files"),
                    if counting {
                        " (still counting)".to_string()
                    } else {
                        format!(", {}", human_size(bytes))
                    }
                );
                if flash {
                    c.notes.push(crate::jobs::SSD_FILE_NOTE.into());
                }
                if self.settings.typed_confirmation && (folders > 0 || files > 100) {
                    c.expect = Some("SHRED".into());
                    c.prompt =
                        "This job contains folders or many files. Type SHRED to confirm.".into();
                }
            }
            Job::BinItems(items) => {
                if items.is_empty() {
                    self.toast("The Recycle Bin is empty.", false);
                    return;
                }
                let bytes: u64 = items.iter().map(|i| i.size).sum();
                c.title = if items.len() == self.bin.len() {
                    "Shred the Recycle Bin?".into()
                } else {
                    format!(
                        "Shred {} from the Recycle Bin?",
                        plural(items.len() as u64, "item", "items")
                    )
                };
                c.intro = format!(
                    "{} ({}) will be overwritten and deleted instead of merely emptied. This cannot be undone.",
                    plural(items.len() as u64, "deleted item", "deleted items"),
                    human_size(bytes)
                );
                c.lines = items
                    .iter()
                    .map(|i| format!("{}  ({})", i.original, human_size(i.size)))
                    .collect();
            }
            Job::FreeSpace {
                letter,
                small_files,
            } => {
                let v = match safety::check_free_space_wipe(&self.topo, *letter) {
                    Ok(v) => v.clone(),
                    Err(e) => {
                        self.toast(e.to_string(), true);
                        return;
                    }
                };
                c.title = format!("Wipe the free space on {}?", v.title());
                c.intro = "Your existing files are not touched. Files deleted earlier can no longer be recovered afterwards.".into();
                c.lines = vec![
                    format!("{} of free space will be filled with temporary files and released again", human_size(v.free)),
                    if *small_files {
                        "Tiny files will be created to reuse free records in the file table".into()
                    } else {
                        "The file table is left alone".into()
                    },
                    "While it runs the drive is full: other programs may complain about low disk space".into(),
                ];
                c.button = "Wipe free space".into();
                if v.media.is_flash() {
                    c.notes.push("This is flash storage. Filling it wears the drive and still cannot reach its spare areas. If the drive supports TRIM, \"Optimise drives\" in Windows is the better tool.".into());
                }
            }
            Job::Volume { letter } => {
                let v = match safety::check_volume_wipe(&self.topo, *letter) {
                    Ok(v) => v.clone(),
                    Err(e) => {
                        self.toast(e.to_string(), true);
                        return;
                    }
                };
                let disk = v.disks.first().and_then(|n| self.topo.disk(*n)).cloned();
                c.title = format!("Wipe volume {} completely?", v.title());
                c.intro = "Every file, every folder and the file system itself will be overwritten. The volume must be formatted before it can be used again. This cannot be undone.".into();
                c.lines = vec![format!(
                    "{}  ({}, {} in use, {})",
                    v.title(),
                    human_size(v.total),
                    human_size(v.total.saturating_sub(v.free)),
                    if v.fs.is_empty() {
                        "unknown file system"
                    } else {
                        &v.fs
                    }
                )];
                if let Some(d) = disk {
                    c.facts.push(("On disk".into(), d.title()));
                    if !d.serial.is_empty() {
                        c.facts.push(("Serial number".into(), d.serial));
                    }
                }
                c.facts
                    .push(("Storage type".into(), v.media.label().into()));
                if v.media.is_flash() {
                    c.notes.push(crate::jobs::SSD_DEVICE_NOTE.into());
                    // Whole-device wipes: only the advice about extra passes applies.
                    c.flash = Some((Media::Ssd, false));
                }
                c.identity = self.topo.volume_identity(v.letter);
                c.expect = Some(v.letter.to_string());
                c.prompt = format!("Type the drive letter {} to confirm.", v.letter);
                c.button = format!("Wipe volume {}:", v.letter);
            }
            Job::Disk { number } => {
                let d = match safety::check_disk_wipe(&self.topo, *number) {
                    Ok(d) => d.clone(),
                    Err(e) => {
                        self.toast(e.to_string(), true);
                        return;
                    }
                };
                c.title = format!("Wipe disk {} completely?", d.number);
                c.intro = "The whole disk will be overwritten: every volume on it and its partition table. Afterwards the disk is uninitialised. This cannot be undone.".into();
                let vols = self.topo.volumes_on_disk(*number);
                if vols.is_empty() {
                    c.lines.push(
                        "No volumes with a drive letter (hidden partitions are wiped too)".into(),
                    );
                }
                for v in vols {
                    c.lines.push(format!(
                        "Volume {}  ({}, {} in use)",
                        v.title(),
                        human_size(v.total),
                        human_size(v.total.saturating_sub(v.free))
                    ));
                }
                c.facts.push((
                    "Model".into(),
                    if d.model.is_empty() {
                        "Unknown".into()
                    } else {
                        d.model.clone()
                    },
                ));
                if !d.serial.is_empty() {
                    c.facts.push(("Serial number".into(), d.serial.clone()));
                }
                c.facts.push((
                    "Size".into(),
                    format!("{} · {} · {}", human_size(d.size), d.bus, d.media.label()),
                ));
                if d.media.is_flash() {
                    c.notes.push(crate::jobs::SSD_DEVICE_NOTE.into());
                    c.flash = Some((Media::Ssd, false));
                }
                c.identity = self.topo.disk_identity(d.number);
                c.expect = Some(format!("DISK {}", d.number));
                c.prompt = format!("Type DISK {} to confirm.", d.number);
                c.button = format!("Wipe disk {}", d.number);
            }
            Job::RecycleBin | Job::Image { .. } | Job::Contents { .. } => return,
        }
        c.facts.insert(0, ("Algorithm".into(), method.name.clone()));
        self.confirm = Some(c);
        self.done = None;
    }

    fn job_options(&self, identity: Option<Identity>) -> JobOptions {
        JobOptions {
            identity,
            method: self.current_method(),
            verify_files: self.verify_files,
            verify_devices: self.settings.verify_devices,
            rename_rounds: self.settings.rename_rounds,
            dry_run: false,
        }
    }

    /// Runs a confirmed job in the background.
    fn start(&mut self, ctx: &egui::Context, job: Job, identity: Option<Identity>) {
        if job.needs_admin() && !self.elevated && !self.demo {
            // Raw access needs administrator rights: restart elevated on the
            // Drives page. The job is confirmed again there.
            match sys::relaunch_elevated(&["--view".into(), "drives".into()]) {
                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(e) => self.toast(e, true),
            }
            return;
        }
        let title = match &job {
            Job::Files(p) => format!("Shredding {}", plural(p.len() as u64, "item", "items")),
            Job::BinItems(items) if items.len() < self.bin.len() => format!(
                "Shredding {} from the Recycle Bin",
                plural(items.len() as u64, "item", "items")
            ),
            Job::BinItems(_) | Job::RecycleBin => "Shredding the Recycle Bin".into(),
            Job::FreeSpace { letter, .. } => format!("Wiping free space on {letter}:"),
            other => format!("Wiping {}", other.title(&self.topo)),
        };
        let ctl = Arc::new(Control::new());
        self.running = Some(Running {
            title,
            kind: job.kind(),
            ctl: ctl.clone(),
            progress: Progress {
                phase: "Starting".into(),
                ..Default::default()
            },
            started: Instant::now(),
            speed: 0.0,
            last: (Instant::now(), 0),
            fixed_elapsed: None,
        });
        self.done = None;
        let (tx, c) = (self.tx.clone(), ctx.clone());
        if self.demo {
            let kind = job.kind();
            let title = job.title(&self.topo);
            let method = self.current_method();
            std::thread::spawn(move || {
                // A pretend job: numbers only, nothing is read or written.
                let total = 6_400_000_000u64;
                let passes = method.passes.len().min(3) as u32;
                let steps = 60 * passes as u64;
                for step in 0..=steps {
                    if ctl.checkpoint().is_err() {
                        break;
                    }
                    let pass = (step * passes as u64 / (steps + 1)) as u32;
                    let _ = tx.send(Msg::Progress(Progress {
                        phase: "Overwriting (demo)".into(),
                        item: "Nothing is being changed: this is the demo".into(),
                        pass: pass + 1,
                        passes,
                        pass_label: method.passes[pass as usize].label(),
                        done: total * passes as u64 * step / steps,
                        total: total * passes as u64,
                        items_done: step * 12,
                        items_total: steps * 12,
                    }));
                    c.request_repaint();
                    std::thread::sleep(Duration::from_millis(70));
                }
                let mut report = demo::finished_report();
                report.kind = kind;
                report.title = title;
                report.method = method.name.clone();
                report.passes = method.passes.iter().map(|p| p.label()).collect();
                if ctl.is_cancelled() {
                    report.outcome = crate::report::Outcome::Cancelled;
                }
                report.notes.insert(
                    0,
                    "Demo mode: this report is invented and nothing was changed.".into(),
                );
                let _ = tx.send(Msg::Finished(Box::new(report)));
                c.request_repaint();
            });
            return;
        }
        let opts = self.job_options(identity);
        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(1);
            let mut last_key = (String::new(), 0u32);
            let report = crate::jobs::run(&job, &opts, &ctl, &mut |p| {
                let key = (p.phase.clone(), p.pass);
                if last.elapsed() >= Duration::from_millis(80) || key != last_key {
                    last = Instant::now();
                    last_key = key;
                    let _ = tx.send(Msg::Progress(p.clone()));
                    c.request_repaint();
                }
            });
            let _ = tx.send(Msg::Finished(Box::new(report)));
            c.request_repaint();
        });
    }

    fn job_finished(&mut self, ctx: &egui::Context, report: Report) {
        self.running = None;
        if !self.demo {
            if let Err(e) = report.save(&self.app_dir.join("reports"), self.settings.html_reports) {
                self.toast(format!("The report could not be saved: {e}"), true);
            }
            self.reports = crate::report::load_all(&self.app_dir.join("reports"));
            // Drop what is gone from the list; keep what could not be shredded.
            self.items
                .retain(|i| std::fs::symlink_metadata(crate::util::long_path(&i.path)).is_ok());
            self.reload_topology(ctx);
        } else if matches!(report.kind, JobKind::Files) {
            self.items.retain(|i| i.refusal.is_some());
        }
        self.selected = None;
        self.report_open = 0;
        self.done = Some(report);
        if std::mem::take(&mut self.closing) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.close_open = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }

    // ----------------------------------------------------------------------------------
    // Keyboard, hand-over and screenshots
    // ----------------------------------------------------------------------------------

    pub(super) fn pick_files(&mut self, ctx: &egui::Context) {
        if self.demo {
            self.toast("Demo mode: the list holds invented files.", false);
            return;
        }
        if let Some(files) = rfd::FileDialog::new()
            .set_title("Add files to shred")
            .pick_files()
        {
            self.add_paths(ctx, files);
        }
    }

    pub(super) fn pick_folder(&mut self, ctx: &egui::Context) {
        if self.demo {
            self.toast("Demo mode: the list holds invented files.", false);
            return;
        }
        if let Some(dirs) = rfd::FileDialog::new()
            .set_title("Add folders to shred")
            .pick_folders()
        {
            self.add_paths(ctx, dirs);
        }
    }

    fn busy(&self) -> bool {
        self.running.is_some()
    }

    fn dialog_open(&self) -> bool {
        self.confirm.is_some()
            || self.picker.is_some()
            || self.about_open
            || self.welcome_open
            || self.schedule_draft.is_some()
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let (open, open_folder, go, refresh, escape, delete, about, tab) = ctx.input(|i| {
            let tab = [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
            ]
            .iter()
            .position(|k| i.modifiers.command && i.key_pressed(*k));
            (
                i.modifiers.command && !i.modifiers.shift && i.key_pressed(Key::O),
                i.modifiers.command && i.modifiers.shift && i.key_pressed(Key::O),
                i.modifiers.command && i.key_pressed(Key::Enter),
                i.key_pressed(Key::F5),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Delete),
                i.key_pressed(Key::F1),
                tab,
            )
        });
        if escape {
            if self.picker.is_some() {
                self.picker = None;
            } else if self.confirm.is_some() {
                self.confirm = None;
            } else if self.schedule_draft.is_some() {
                self.schedule_draft = None;
            } else if self.about_open {
                self.about_open = false;
            } else if self.mini {
                self.set_mini(ctx, false);
            } else if self.done.is_some() && !self.busy() {
                self.done = None;
            } else {
                self.selected = None;
            }
        }
        if self.dialog_open() || self.busy() {
            return;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::M)) {
            self.set_mini(ctx, !self.mini);
        }
        if about {
            self.about_open = true;
        }
        if let Some(t) = tab {
            self.tab = [
                Tab::Shred,
                Tab::FreeSpace,
                Tab::Drives,
                Tab::Recycle,
                Tab::Schedule,
                Tab::Reports,
                Tab::Methods,
                Tab::Settings,
            ][t];
            self.done = None;
        }
        if refresh {
            self.reload_topology(ctx);
            self.toast("Refreshing drives…", false);
        }
        if open {
            self.tab = Tab::Shred;
            self.pick_files(ctx);
        }
        if open_folder {
            self.tab = Tab::Shred;
            self.pick_folder(ctx);
        }
        if self.tab == Tab::Shred && self.done.is_none() {
            if delete && !ctx.wants_keyboard_input() {
                if let Some(i) = self.selected.take() {
                    if i < self.items.len() {
                        self.items.remove(i);
                    }
                }
            }
            if go {
                self.ask_files();
            }
        }
    }

    /// Paths dropped on the window, and paths handed over by other copies.
    fn handle_incoming(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        let mut incoming = dropped;
        // Paths copied as text (Explorer's "Copy as path") can be pasted into the list.
        if !self.dialog_open() && self.tab == Tab::Shred && !ctx.wants_keyboard_input() {
            let pasted: Vec<PathBuf> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Paste(text) => Some(crate::util::paths_from_text(text)),
                        _ => None,
                    })
                    .flatten()
                    .collect()
            });
            incoming.extend(pasted);
        }
        if self.lock.is_some() && self.last_inbox.elapsed() >= Duration::from_millis(250) {
            self.last_inbox = Instant::now();
            let handed = handoff::drain(&self.app_dir);
            if !handed.is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                incoming.extend(handed);
            }
        }
        if self.lock.is_some() {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        if incoming.is_empty() {
            return;
        }
        if self.busy() {
            self.toast(
                "A job is running. Add the items again when it has finished.",
                true,
            );
        } else if self.demo {
            self.toast("Demo mode: the list holds invented files.", false);
        } else {
            self.add_paths(ctx, incoming);
            // A dropped drive opens its confirmation, which needs the full window.
            if self.mini && self.confirm.is_some() {
                self.set_mini(ctx, false);
            }
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint();
        shot.frames += 1;
        if shot.frames == 1 {
            ctx.set_pixels_per_point(1.0);
        }
        if shot.frames == 3 {
            // Now that one point is one pixel, this gives an exact 1280 x 800 image.
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(if self.mini {
                vec2(300.0, 260.0)
            } else {
                vec2(1280.0, 800.0)
            }));
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let [w, h] = image.size;
            if let Some(parent) = shot.path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let result = image::save_buffer(
                &shot.path,
                image.as_raw(),
                w as u32,
                h as u32,
                image::ColorType::Rgba8,
            );
            if let Err(e) = result {
                eprintln!("screenshot failed: {e}");
            }
            // The pretend job of a screenshot must not hold up the exit.
            self.running = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.shot = None;
            return;
        }
        if !shot.requested && shot.frames > 40 {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
    }

    // ----------------------------------------------------------------------------------
    // Frame: header and navigation
    // ----------------------------------------------------------------------------------

    fn header(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let busy = self.busy();
        egui::TopBottomPanel::top("header")
            .exact_height(64.0)
            .frame(Frame::new().fill(p.rail).inner_margin(Margin::symmetric(18, 0)))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().hline(
                    full.x_range().expand(18.0),
                    full.bottom(),
                    Stroke::new(1.0_f32, p.border),
                );
                ui.horizontal_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(
                            logo.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(2.0);
                    ui.label(RichText::new("ShredForge").font(semibold(19.0)));
                    if self.demo {
                        widgets::badge(ui, "DEMO", p.info)
                            .on_hover_text("Invented drives and files. Nothing on this PC can be destroyed.");
                    }
                    ui.add_space(214.0 - ui.min_rect().width().min(214.0));

                    // The algorithm for this session: always visible, always one click away.
                    let method = self.current_method();
                    let label = format!("Algorithm:  {}", method.name);
                    let button = egui::Button::new(RichText::new(label).size(13.5).color(p.text))
                        .fill(if p.dark { p.card } else { p.bg })
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(10))
                        .min_size(vec2(0.0, 36.0));
                    if ui
                        .add_enabled(!busy, button)
                        .on_hover_text("Choose the overwrite algorithm for the next job")
                        .clicked()
                    {
                        self.picker = Some(PickTarget::Session);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(ui, Icon::INFO, "About ShredForge (F1)").clicked() {
                            self.about_open = true;
                        }
                        if widgets::icon_button(ui, Icon::REFRESH, "Refresh drives (F5)").clicked() && !busy {
                            self.reload_topology(ctx);
                        }
                        ui.add_space(6.0);
                        if self.elevated {
                            widgets::badge(ui, &Icon::SHIELD.with("Administrator"), p.accent).on_hover_text(
                                "ShredForge runs with administrator rights and can wipe whole volumes and disks.",
                            );
                        } else {
                            widgets::badge(ui, &Icon::CHECK.with("Standard rights"), p.muted).on_hover_text(
                                "Enough for files, folders, free space and the Recycle Bin. Wiping a whole volume or disk asks for administrator rights when you start it.",
                            );
                        }
                    });
                });
            });
    }

    fn rail(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let locked = self.busy();
        egui::SidePanel::left("rail")
            .exact_width(208.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(10, 14)),
            )
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().vline(
                    full.right() + 10.0,
                    full.y_range().expand(14.0),
                    Stroke::new(1.0_f32, p.border),
                );
                ui.spacing_mut().item_spacing.y = 4.0;
                let items: [(Tab, Icon, &str, Option<usize>); 8] = [
                    (
                        Tab::Shred,
                        Icon::SHRED,
                        "Files and folders",
                        Some(self.items.len()),
                    ),
                    (Tab::FreeSpace, Icon::BROOM, "Free space", None),
                    (
                        Tab::Drives,
                        Icon::DRIVE,
                        "Drives and disks",
                        Some(self.topo.disks.len()),
                    ),
                    (
                        Tab::Recycle,
                        Icon::BIN,
                        "Recycle Bin",
                        self.bin_loaded.then_some(self.bin.len()),
                    ),
                    (
                        Tab::Schedule,
                        Icon::CLOCK,
                        "Schedule",
                        (!self.schedules.is_empty()).then_some(self.schedules.len()),
                    ),
                    (
                        Tab::Reports,
                        Icon::HISTORY,
                        "Reports",
                        Some(self.reports.len()),
                    ),
                    (Tab::Methods, Icon::LIST, "Algorithms", None),
                    (Tab::Settings, Icon::SETTINGS, "Settings", None),
                ];
                for (tab, icon, label, count) in items {
                    if matches!(tab, Tab::Reports | Tab::Settings) {
                        ui.add_space(8.0);
                        widgets::divider(ui);
                        ui.add_space(8.0);
                    }
                    let active = self.tab == tab && !locked && self.done.is_none();
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                    if active {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(9), p.selected);
                        let bar = Rect::from_min_size(
                            rect.left_center() - vec2(0.0, 9.0),
                            vec2(3.0, 18.0),
                        );
                        ui.painter()
                            .rect_filled(bar, CornerRadius::same(2), p.accent);
                    } else if resp.hovered() && !locked {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(9), p.hover);
                    }
                    let fg = if locked {
                        p.faint
                    } else if active {
                        p.text
                    } else {
                        p.muted
                    };
                    ui.painter().text(
                        rect.left_center() + vec2(24.0, 0.0),
                        Align2::CENTER_CENTER,
                        icon.glyph(),
                        regular(16.0),
                        if active { p.accent } else { fg },
                    );
                    ui.painter().text(
                        rect.left_center() + vec2(46.0, -1.0),
                        Align2::LEFT_CENTER,
                        label,
                        if active {
                            semibold(14.5)
                        } else {
                            regular(14.5)
                        },
                        fg,
                    );
                    if let Some(n) = count {
                        ui.painter().text(
                            rect.right_center() - vec2(12.0, 1.0),
                            Align2::RIGHT_CENTER,
                            n.to_string(),
                            regular(12.5),
                            p.faint,
                        );
                    }
                    if resp.clicked() && !locked {
                        if tab == Tab::Recycle {
                            // Files may have been deleted since the last look.
                            self.reload_topology(ctx);
                        }
                        if matches!(tab, Tab::Reports | Tab::Schedule) && !self.demo {
                            // Scheduled runs write reports while the window is open.
                            self.reports = crate::report::load_all(&self.app_dir.join("reports"));
                        }
                        self.tab = tab;
                        self.done = None;
                        self.selected = None;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                                .size(12.0)
                                .color(p.faint),
                        );
                    });
                });
            });
    }

    // ----------------------------------------------------------------------------------
    // Dialogs and toasts
    // ----------------------------------------------------------------------------------

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        if self.picker.is_some() {
            return;
        }
        let needs_admin = self
            .confirm
            .as_ref()
            .map(|c| c.job.needs_admin() && !self.elevated && !self.demo)
            .unwrap_or(false);
        let method = self.current_method();
        let verify_files = self.verify_files || method.verify;
        let device_verify = self.settings.verify_devices;
        let windows_trim = self.windows_trim;
        let Some(confirm) = &mut self.confirm else {
            return;
        };
        let p = pal_ctx(ctx);
        let mut decision: Option<bool> = None;
        let mut change_method = false;
        let modal = egui::Modal::new(egui::Id::new("confirm-job"))
            .frame(modal_frame(ctx, 22))
            .show(ctx, |ui| {
                ui.set_width(560.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(Icon::WARNING.glyph()).size(20.0).color(p.danger));
                    ui.label(RichText::new(&confirm.title).font(semibold(19.0)));
                });
                ui.add(egui::Label::new(RichText::new(&confirm.intro).color(p.muted)).wrap());
                ui.add_space(4.0);
                Frame::new()
                    .fill(p.bg)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .id_salt("confirm-lines")
                            .max_height(if confirm.flash.is_some() && !confirm.notes.is_empty() { 96.0 } else { 150.0 })
                            .show(ui, |ui| {
                                for line in &confirm.lines {
                                    ui.horizontal_top(|ui| {
                                        ui.label(RichText::new("•").color(p.danger));
                                        if super::bidi::needs_native(line) {
                                            widgets::line_label(ui, line, 13.5, p.text);
                                        } else {
                                            ui.add(egui::Label::new(RichText::new(line).size(13.5)).wrap());
                                        }
                                    });
                                }
                            });
                    });
                ui.add_space(4.0);
                // Facts: the algorithm first, with a way to change it.
                confirm.facts[0].1 = method.name.clone();
                for (i, (k, v)) in confirm.facts.iter().enumerate() {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 24.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            widgets::label_cell(ui, 118.0, k);
                            ui.add(egui::Label::new(RichText::new(v).size(13.5)).truncate());
                            if i == 0 && ui.link(RichText::new("Change…").size(13.0)).clicked() {
                                change_method = true;
                            }
                        },
                    );
                }
                let verification = match confirm.job {
                    Job::Files(_) | Job::RecycleBin => {
                        if verify_files {
                            "Every file is read back after the last pass".to_string()
                        } else {
                            "Off for files (turn it on next to the Shred button)".to_string()
                        }
                    }
                    Job::FreeSpace { .. } => "Not applicable to free space".to_string(),
                    _ => match (device_verify, method.verify) {
                        (crate::core::Verify::Full, _) => "Everything is read back".to_string(),
                        (crate::core::Verify::None, false) => "Off".to_string(),
                        _ => "Samples across the device are read back".to_string(),
                    },
                };
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 24.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        widgets::label_cell(ui, 118.0, "Verification");
                        ui.label(RichText::new(verification).size(13.5));
                    },
                );
                for n in &confirm.notes {
                    ui.add_space(2.0);
                    widgets::note(ui, Icon::WARNING, p.warn, n);
                }
                if let Some((media, trim)) = confirm.flash {
                    // Follows the algorithm when it is changed from this dialog.
                    let advice =
                        crate::jobs::flash_advice(media, trim, windows_trim, method.passes.len());
                    if !advice.is_empty() {
                        ui.add_space(2.0);
                        widgets::note(ui, Icon::INFO, p.info, &advice.join(" "));
                    }
                }
                if needs_admin {
                    ui.add_space(2.0);
                    widgets::note(
                        ui,
                        Icon::SHIELD,
                        p.info,
                        "Raw access to a volume or disk needs administrator rights. ShredForge will restart with them (Windows asks for permission) and open this page again; nothing is wiped until you confirm there.",
                    );
                }
                let mut unlocked = true;
                if let (Some(expect), false) = (&confirm.expect, needs_admin) {
                    ui.add_space(6.0);
                    ui.label(RichText::new(&confirm.prompt).font(semibold(13.5)));
                    let edit = egui::TextEdit::singleline(&mut confirm.typed)
                        .desired_width(200.0)
                        .hint_text(RichText::new(expect.as_str()).color(p.faint))
                        .font(regular(15.0));
                    let resp = ui.add(edit);
                    if !resp.has_focus() && confirm.typed.is_empty() {
                        resp.request_focus();
                    }
                    unlocked = squash(&confirm.typed) == squash(expect);
                }
                ui.add_space(10.0);
                widgets::right_row(ui, 36.0, |ui| {
                    if needs_admin {
                        if widgets::primary_button(ui, &Icon::SHIELD.with("Restart as administrator"), true).clicked() {
                            decision = Some(true);
                        }
                    } else if widgets::danger_button(ui, &confirm.button, unlocked).clicked() {
                        decision = Some(true);
                    }
                    if widgets::ghost_button(ui, "Cancel").clicked() {
                        decision = Some(false);
                    }
                });
            });
        if change_method {
            self.picker = Some(PickTarget::Session);
            return;
        }
        if modal.should_close() && decision.is_none() {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                if let Some(c) = self.confirm.take() {
                    self.start(ctx, c.job, c.identity);
                }
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    /// Closing the window ends a running job, so that is asked first: a wipe
    /// can have run for hours.
    fn close_dialog(&mut self, ctx: &egui::Context) {
        if self.running.is_some()
            && self.shot.is_none()
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.closing {
                if self.mini {
                    self.set_mini(ctx, false);
                }
                self.close_open = true;
            }
        }
        if !self.close_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut decision: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::new("close-job"))
            .frame(modal_frame(ctx, 22))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label(RichText::new("A job is still running").font(semibold(19.0)));
                ui.add(
                    egui::Label::new(
                        RichText::new("Closing ShredForge cancels it. What was shredded so far stays shredded. A file or drive that is being overwritten at this moment is left damaged but not completely erased.")
                            .color(p.muted),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                widgets::right_row(ui, 36.0, |ui| {
                    if widgets::danger_button(ui, "Cancel the job and close", true).clicked() {
                        decision = Some(true);
                    }
                    if widgets::ghost_button(ui, "Keep running").clicked() {
                        decision = Some(false);
                    }
                });
            });
        if modal.should_close() && decision.is_none() {
            decision = Some(false);
        }
        if let Some(close) = decision {
            self.close_open = false;
            if let (true, Some(r)) = (close, &self.running) {
                self.closing = true;
                r.ctl.set_paused(false);
                r.ctl.cancel();
            }
        }
    }

    /// The algorithm picker: every algorithm with its passes, speed and a plain description.
    fn picker_dialog(&mut self, ctx: &egui::Context) {
        let Some(target) = self.picker else { return };
        let p = pal_ctx(ctx);
        let methods = self.settings.methods();
        let current = match target {
            PickTarget::Session => self.method_id.clone(),
            PickTarget::Default => self.settings.method.clone(),
        };
        let mut picked: Option<String> = None;
        let mut close = false;
        let mut edit_custom = false;
        let modal = egui::Modal::new(egui::Id::new("algorithm-picker"))
            .frame(modal_frame(ctx, 22))
            .show(ctx, |ui| {
                ui.set_width(720.0);
                ui.label(
                    RichText::new(match target {
                        PickTarget::Session => "Choose an algorithm",
                        PickTarget::Default => "Choose the default algorithm",
                    })
                    .font(semibold(19.0)),
                );
                ui.label(RichText::new(HONEST_NOTE).color(p.muted));
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("picker-list")
                    .max_height(470.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for m in &methods {
                            let active = m.id == current;
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width() - 8.0, 50.0),
                                Sense::click(),
                            );
                            if active {
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(9), p.selected);
                            } else if resp.hovered() {
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(9), p.hover);
                            }
                            // Radio mark.
                            let c = rect.left_center() + vec2(20.0, 0.0);
                            ui.painter().circle_stroke(
                                c,
                                8.0,
                                Stroke::new(1.5_f32, if active { p.accent } else { p.faint }),
                            );
                            if active {
                                ui.painter().circle_filled(c, 4.5, p.accent);
                            }
                            let speed = m.speed();
                            let speed_color = match speed {
                                "Fastest" | "Fast" => p.ok,
                                "Slow" => p.warn,
                                _ => p.danger,
                            };
                            let right = Rect::from_min_max(
                                egui::pos2(rect.right() - 128.0, rect.top()),
                                egui::pos2(rect.right() - 10.0, rect.bottom()),
                            );
                            widgets::paint_badge(ui, right, speed, speed_color);
                            let text = Rect::from_min_max(
                                egui::pos2(rect.left() + 42.0, rect.top() + 6.0),
                                egui::pos2(rect.right() - 140.0, rect.top() + 26.0),
                            );
                            widgets::text_in(ui, text, &m.name, semibold(14.5), p.text);
                            let sub = text.translate(vec2(0.0, 19.0));
                            let line = if m.id == "custom" {
                                format!("Your own passes: {}", m.pass_list())
                            } else {
                                m.summary.clone()
                            };
                            widgets::text_in(ui, sub, &line, regular(12.5), p.muted);
                            if resp.clicked() {
                                picked = Some(m.id.clone());
                            }
                        }
                    });
                ui.add_space(8.0);
                widgets::right_row(ui, 36.0, |ui| {
                    if widgets::primary_button(ui, "Done", true).clicked() {
                        close = true;
                    }
                    if widgets::ghost_button(ui, "Edit the custom passes…").clicked() {
                        edit_custom = true;
                    }
                });
            });
        if let Some(id) = picked {
            match target {
                PickTarget::Session => self.method_id = id,
                PickTarget::Default => {
                    self.settings.method = id.clone();
                    self.method_id = id;
                    self.save_settings();
                }
            }
        }
        if edit_custom {
            self.picker = None;
            self.confirm = None;
            self.tab = Tab::Methods;
            self.done = None;
        } else if close || modal.should_close() {
            self.picker = None;
        }
    }

    fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("about"))
            .frame(modal_frame(ctx, 28))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(
                            logo.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("ShredForge").font(semibold(26.0)));
                    ui.label(
                        RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .color(p.muted),
                    );
                    ui.add_space(10.0);
                    ui.label("Shreds files, folders, free space, volumes and whole disks.");
                    ui.add_space(10.0);
                    ui.label(RichText::new("Developed by Zheer Khalid").font(semibold(15.0)));
                    ui.add_space(2.0);
                    ui.hyperlink_to(
                        RichText::new("zheer.dev").color(p.accent),
                        "https://zheer.dev",
                    );
                    ui.hyperlink_to(
                        RichText::new("github.com/zheerkhalid/shredforge").color(p.accent),
                        "https://github.com/zheerkhalid/shredforge",
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Free and open source under the MIT License.")
                            .size(12.0)
                            .color(p.faint),
                    );
                    ui.add_space(14.0);
                    if widgets::primary_button(ui, "Close", true).clicked() {
                        close = true;
                    }
                });
            });
        if close || modal.should_close() {
            self.about_open = false;
        }
    }

    /// Shown on first start: what shredding means, in plain words.
    fn welcome_dialog(&mut self, ctx: &egui::Context) {
        if !self.welcome_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut accept = false;
        egui::Modal::new(egui::Id::new("welcome"))
            .frame(modal_frame(ctx, 26))
            .show(ctx, |ui| {
                ui.set_width(540.0);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(
                            logo.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new("Before you start").font(semibold(21.0)));
                        ui.label(RichText::new("Shredding cannot be undone").color(p.danger));
                    });
                });
                ui.add_space(6.0);
                let points = [
                    ("There is no Recycle Bin and no undo.", "What ShredForge shreds is overwritten on the drive. No recovery program, including the sibling recovery tools, can bring it back."),
                    ("You always see the list first.", "Every job shows exactly what will be destroyed and waits for you. Whole volumes and disks ask you to type their name."),
                    ("Some things are refused outright.", "The Windows volume and its disk, the Windows and Program Files folders, your profile folder as a whole and other users' profiles can never be chosen."),
                    ("SSDs and USB sticks are different.", "Flash drives move data around internally, so overwriting single files there cannot be guaranteed. ShredForge tells you when that applies."),
                    ("Copies elsewhere are not touched.", "Backups, cloud-synced copies, shadow copies and other devices keep whatever they have."),
                ];
                for (title, text) in points {
                    ui.horizontal_top(|ui| {
                        ui.label(RichText::new(Icon::CHEVRON_RIGHT.glyph()).size(12.0).color(p.accent));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(RichText::new(title).font(semibold(14.0)));
                            ui.add(egui::Label::new(RichText::new(text).size(13.0).color(p.muted)).wrap());
                        });
                    });
                    ui.add_space(2.0);
                }
                ui.add_space(8.0);
                widgets::checkbox(ui, &mut self.welcome_checked, "I understand that shredded data is gone for good");
                ui.add_space(6.0);
                widgets::right_row(ui, 36.0, |ui| {
                    if widgets::primary_button(ui, "Continue", self.welcome_checked).clicked() {
                        accept = true;
                    }
                });
            });
        if accept {
            self.welcome_open = false;
            self.settings.welcomed = true;
            self.save_settings();
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts
            .retain(|t| t.born.elapsed().as_secs_f32() < if t.error { 8.0 } else { 3.5 });
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let p = pal_ctx(ctx);
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-18.0, -18.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                    for t in self.toasts.iter().rev().take(4) {
                        let color = if t.error { p.danger } else { p.accent };
                        Frame::new()
                            .fill(p.card)
                            .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.7)))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(440.0);
                                ui.horizontal(|ui| {
                                    let icon = if t.error { Icon::ERROR } else { Icon::DONE };
                                    ui.label(RichText::new(icon.glyph()).color(color));
                                    ui.add(egui::Label::new(t.text.as_str()).wrap());
                                });
                            });
                    }
                });
            });
    }

    /// A "drop here" veil while files are dragged over the window.
    fn drop_veil(&self, ctx: &egui::Context) {
        if self.busy() || !ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            return;
        }
        let p = pal_ctx(ctx);
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("drop-veil"),
        ));
        painter.rect_filled(screen, 0, p.bg.gamma_multiply(0.88));
        painter.rect_stroke(
            screen.shrink(18.0),
            CornerRadius::same(16),
            Stroke::new(2.0_f32, p.accent),
            egui::StrokeKind::Inside,
        );
        painter.text(
            screen.center(),
            Align2::CENTER_CENTER,
            "Drop to add to the shred list",
            semibold(24.0),
            p.text,
        );
        painter.text(
            screen.center() + vec2(0.0, 34.0),
            Align2::CENTER_CENTER,
            "Nothing is shredded until you confirm",
            regular(14.0),
            p.muted,
        );
    }

    /// The standard page header: title, subtitle and right-aligned actions.
    pub(super) fn page_header(
        ui: &mut Ui,
        title: &str,
        subtitle: &str,
        actions: impl FnOnce(&mut Ui),
    ) {
        let p = pal(ui);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 52.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(title).font(semibold(24.0)));
                    ui.label(RichText::new(subtitle).color(p.muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), actions);
            },
        );
        ui.add_space(6.0);
    }

    /// The algorithm summary used on several pages, with a button to change it.
    pub(super) fn algorithm_row(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let m = self.current_method();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 44.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.set_width((ui.available_width() - 150.0).max(200.0));
                    ui.label(RichText::new(&m.name).font(semibold(14.5)));
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} · {}", m.summary, m.time_factor()))
                                .size(12.5)
                                .color(p.muted),
                        )
                        .truncate(),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::ghost_button(ui, "Change algorithm…").clicked() {
                        self.picker = Some(PickTarget::Session);
                    }
                });
            },
        );
    }

    pub(super) fn open_in_shell(&mut self, target: &str) {
        if self.demo {
            self.toast("Demo mode: nothing is opened.", false);
        } else if let Err(e) = sys::open_path(target) {
            self.toast(e, true);
        }
    }

    pub(super) fn counts_line(files: u64, bytes: u64, counting: bool) -> String {
        if counting {
            format!("{} so far · counting…", group_digits(files))
        } else {
            format!("{} · {}", plural(files, "file", "files"), human_size(bytes))
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_messages(ctx);
        self.handle_keys(ctx);
        self.handle_incoming(ctx);
        self.handle_screenshot(ctx);
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        self.close_dialog(ctx);
        if self.mini {
            self.mini_ui(ctx);
            self.toasts_ui(ctx);
            return;
        }
        self.header(ctx);
        self.rail(ctx);

        let p = pal_ctx(ctx);
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(24, 18)),
            )
            .show(ctx, |ui| {
                if self.running.is_some() {
                    self.running_ui(ui);
                } else if self.done.is_some() {
                    self.done_ui(ui);
                } else {
                    match self.tab {
                        Tab::Shred => self.shred_ui(ui),
                        Tab::FreeSpace => self.free_ui(ui),
                        Tab::Drives => self.drives_ui(ui),
                        Tab::Recycle => self.recycle_ui(ui),
                        Tab::Schedule => self.schedule_ui(ui),
                        Tab::Reports => self.reports_ui(ui),
                        Tab::Methods => self.methods_ui(ui),
                        Tab::Settings => self.settings_ui(ui),
                    }
                }
            });

        self.confirm_dialog(ctx);
        self.schedule_dialog(ctx);
        self.picker_dialog(ctx);
        self.about_dialog(ctx);
        self.welcome_dialog(ctx);
        self.toasts_ui(ctx);
        self.drop_veil(ctx);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Screenshots must not depend on where the mouse happens to be.
        if self.shot.is_some() {
            raw_input.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                )
            });
            raw_input.events.push(egui::Event::PointerGone);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.measure_ctl.cancel();
        // Closing the window stops a running job at the next safe point; the
        // free-space engine removes its temporary files on the way out.
        if let Some(r) = &self.running {
            r.ctl.cancel();
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                match self.rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(Msg::Finished(report)) => {
                        if !self.demo {
                            let _ = report
                                .save(&self.app_dir.join("reports"), self.settings.html_reports);
                        }
                        break;
                    }
                    Ok(_) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
            }
        }
    }
}

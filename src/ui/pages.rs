//! The pages that start jobs: files and folders, free space, drives and
//! disks, the Recycle Bin.

use super::app::{App, ListItem};
use super::theme::{pal, regular, semibold, Icon, Palette};
use super::widgets;
use crate::drives::{Media, VolumeKind};
use crate::jobs::Job;
use crate::recycle::BinItem;
use crate::util::{display_path, human_size, plural};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText,
    Sense, Stroke, Ui,
};
use std::path::PathBuf;

fn media_color(p: &Palette, m: Media) -> Color32 {
    match m {
        Media::Hdd => p.info,
        Media::Ssd | Media::Flash => p.warn,
        Media::Unknown => p.faint,
    }
}

/// A table card: fixed header row, scrolling body.
fn table_card(
    ui: &mut Ui,
    height: f32,
    id: &str,
    header: impl FnOnce(&mut Ui, Rect),
    body: impl FnOnce(&mut Ui),
) {
    let p = pal(ui);
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(height);
            ui.spacing_mut().item_spacing.y = 0.0;
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            header(ui, rect);
            ui.painter().hline(
                rect.x_range(),
                rect.bottom(),
                Stroke::new(1.0_f32, p.border),
            );
            egui::ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false])
                .show(ui, body);
        });
}

fn head(ui: &Ui, rect: Rect, x: f32, text: &str) {
    let p = pal(ui);
    ui.painter().text(
        pos2(rect.left() + x, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        semibold(11.5),
        p.faint,
    );
}

fn head_right(ui: &Ui, rect: Rect, x: f32, text: &str) {
    let p = pal(ui);
    ui.painter().text(
        pos2(rect.left() + x, rect.center().y),
        Align2::RIGHT_CENTER,
        text,
        semibold(11.5),
        p.faint,
    );
}

/// A button painted into a fixed rectangle (it does not move the layout cursor).
pub(super) fn outline_button(
    ui: &mut Ui,
    rect: Rect,
    id: impl std::hash::Hash,
    text: &str,
    color: Color32,
) -> bool {
    let resp = ui.interact(rect, ui.id().with(id), Sense::click());
    let fill = if resp.hovered() {
        color.gamma_multiply(0.14)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        fill,
        Stroke::new(1.0_f32, color.gamma_multiply(0.6)),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        regular(13.5),
        color,
    );
    resp.clicked()
}

fn cell(rect: Rect, from: f32, to: f32) -> Rect {
    Rect::from_min_max(
        pos2(rect.left() + from, rect.top()),
        pos2(rect.left() + to, rect.bottom()),
    )
}

impl App {
    // ----------------------------------------------------------------------------------
    // Files and folders
    // ----------------------------------------------------------------------------------

    pub(super) fn shred_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        let (count, files, bytes, counting) = self.list_totals();
        let subtitle = if self.items.is_empty() {
            "Drop files or folders anywhere on this window, or add them with the buttons"
                .to_string()
        } else {
            format!(
                "{} in the list · {}",
                plural(self.items.len() as u64, "item", "items"),
                App::counts_line(files, bytes, counting)
            )
        };
        let (mut add_files, mut add_folder, mut clear) = (false, false, false);
        let mut mini = false;
        let has_items = !self.items.is_empty();
        Self::page_header(ui, "Files and folders", &subtitle, |ui| {
            if widgets::ghost_button(ui, "Small window")
                .on_hover_text(
                    "Shrink ShredForge to a small window that stays on top, to drop files on (Ctrl+M)",
                )
                .clicked()
            {
                mini = true;
            }
            if widgets::ghost_button(ui, &Icon::FOLDER.with("Add folder"))
                .on_hover_text("Ctrl+Shift+O")
                .clicked()
            {
                add_folder = true;
            }
            if widgets::ghost_button(ui, &Icon::ADD.with("Add files"))
                .on_hover_text("Ctrl+O")
                .clicked()
            {
                add_files = true;
            }
            if has_items && widgets::ghost_button(ui, "Clear list").clicked() {
                clear = true;
            }
        });

        if self.items.is_empty() {
            widgets::card(ui, |ui| {
                ui.set_min_height((ui.available_height() - 40.0).max(300.0));
                widgets::empty_state(
                    ui,
                    Icon::SHRED,
                    p.accent,
                    "Nothing to shred yet",
                    "Drag files and folders here, paste copied paths with Ctrl+V, or right-click them in Explorer and choose \"Shred with ShredForge\". You will see the full list and confirm before anything is destroyed.",
                );
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    ui.allocate_ui_with_layout(
                        vec2(238.0, 36.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if widgets::primary_button(ui, &Icon::ADD.with("Add files"), true)
                                .clicked()
                            {
                                add_files = true;
                            }
                            if widgets::ghost_button(ui, &Icon::FOLDER.with("Add folder")).clicked()
                            {
                                add_folder = true;
                            }
                        },
                    );
                });
            });
        } else {
            let flash = self
                .items
                .iter()
                .any(|i| i.refusal.is_none() && i.media.is_flash());
            let bottom = 172.0 + if flash { 72.0 } else { 0.0 };
            let table_h = (ui.available_height() - bottom).max(140.0);
            let mut remove: Option<usize> = None;
            let w = ui.available_width() - 24.0;
            let (c_name, c_loc, c_what, c_size, c_badge) =
                (52.0, w * 0.33, w - 400.0, w - 150.0, w - 132.0);
            let selected = self.selected;
            let mut select: Option<usize> = None;
            let items = &self.items;
            table_card(
                ui,
                table_h,
                "shred-list",
                |ui, rect| {
                    head(ui, rect, c_name, "NAME");
                    head(ui, rect, c_loc, "LOCATION");
                    head(ui, rect, c_what, "CONTENTS");
                    head_right(ui, rect, c_size, "SIZE");
                    head(ui, rect, c_badge, "DRIVE");
                },
                |ui| {
                    for (index, item) in items.iter().enumerate() {
                        let (rect, resp) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                        let refused = item.refusal.is_some();
                        if selected == Some(index) {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(8), p.selected);
                        } else if resp.hovered() {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(8), p.hover);
                        }
                        let fg = if refused { p.faint } else { p.text };
                        let icon = if item.is_link {
                            Icon::LINK
                        } else if item.is_folder {
                            Icon::FOLDER
                        } else {
                            Icon::DOCUMENT
                        };
                        ui.painter().text(
                            rect.left_center() + vec2(24.0, 0.0),
                            Align2::CENTER_CENTER,
                            icon.glyph(),
                            regular(17.0),
                            if refused { p.faint } else { p.accent },
                        );
                        let name = item
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| display_path(&item.path));
                        widgets::text_in(
                            ui,
                            cell(rect, c_name, c_loc - 14.0),
                            &name,
                            semibold(14.0),
                            fg,
                        );
                        let parent = item.path.parent().map(display_path).unwrap_or_default();
                        widgets::text_in(
                            ui,
                            cell(rect, c_loc, c_what - 14.0),
                            &parent,
                            regular(13.0),
                            p.muted,
                        );
                        let what = describe(item);
                        widgets::text_in(
                            ui,
                            cell(rect, c_what, c_size - 76.0),
                            &what,
                            regular(13.0),
                            p.muted,
                        );
                        let size = match (item.bytes, refused || item.is_link) {
                            (_, true) => String::new(),
                            (Some(b), _) => human_size(b),
                            (None, _) => "…".into(),
                        };
                        widgets::text_in_right(
                            ui,
                            cell(rect, c_size - 72.0, c_size),
                            &size,
                            regular(13.5),
                            fg,
                        );
                        let badge = cell(rect, c_badge, w - 40.0);
                        if refused {
                            widgets::paint_badge(ui, badge, "Protected", p.danger);
                        } else {
                            widgets::paint_badge(
                                ui,
                                badge,
                                item.media.label(),
                                media_color(&p, item.media),
                            );
                        }
                        let x = Rect::from_center_size(
                            pos2(rect.right() - 18.0, rect.center().y),
                            vec2(30.0, 30.0),
                        );
                        let x_resp =
                            ui.interact(x, ui.id().with(("remove", index)), Sense::click());
                        ui.painter().text(
                            x.center(),
                            Align2::CENTER_CENTER,
                            Icon::CLOSE.glyph(),
                            regular(12.0),
                            if x_resp.hovered() { p.danger } else { p.faint },
                        );
                        if x_resp
                            .on_hover_text("Remove from the list (the file is not touched)")
                            .clicked()
                        {
                            remove = Some(index);
                        } else if resp.clicked() {
                            select = Some(index);
                        }
                        if let Some(why) = &item.refusal {
                            resp.on_hover_text(why);
                        }
                    }
                },
            );
            if let Some(i) = select {
                self.selected = if self.selected == Some(i) {
                    None
                } else {
                    Some(i)
                };
            }
            if let Some(i) = remove {
                self.items.remove(i);
                self.selected = None;
            }
            ui.add_space(8.0);
            if flash {
                widgets::note(
                    ui,
                    Icon::WARNING,
                    p.warn,
                    "Some of these items are on an SSD or flash drive. Flash storage moves data around internally, so overwriting a single file cannot guarantee that every old copy is gone. ShredForge still does everything software can do.",
                );
                ui.add_space(8.0);
            }
            // The action bar: algorithm, verification, the button.
            let mut go = false;
            let forced = self.current_method().verify;
            widgets::card(ui, |ui| {
                self.algorithm_row(ui);
                ui.add_space(2.0);
                widgets::divider(ui);
                ui.add_space(2.0);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if forced {
                            let mut on = true;
                            widgets::checkbox_enabled(
                                ui,
                                &mut on,
                                "Read every file back afterwards (part of this algorithm)",
                                false,
                            );
                        } else {
                            widgets::checkbox(
                                ui,
                                &mut self.verify_files,
                                "Read every file back afterwards to verify",
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let label = format!("Shred {}…", plural(count as u64, "item", "items"));
                            if widgets::danger_button(ui, &Icon::SHRED.with(&label), count > 0)
                                .on_hover_text(
                                    "Shows what will be destroyed and asks first (Ctrl+Enter)",
                                )
                                .clicked()
                            {
                                go = true;
                            }
                            ui.label(
                                RichText::new(App::counts_line(files, bytes, counting))
                                    .size(13.0)
                                    .color(p.muted),
                            );
                        });
                    },
                );
            });
            if go {
                self.ask_files();
            }
        }
        if clear {
            self.items.clear();
            self.selected = None;
        }
        if mini {
            self.set_mini(&ctx, true);
        }
        if add_files {
            self.pick_files(&ctx);
        }
        if add_folder {
            self.pick_folder(&ctx);
        }
    }

    // ----------------------------------------------------------------------------------
    // Free space
    // ----------------------------------------------------------------------------------

    pub(super) fn free_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        Self::page_header(
            ui,
            "Free space",
            "Makes files you deleted the ordinary way unrecoverable. Your existing files are not touched",
            |_| {},
        );
        let volumes: Vec<_> = self
            .topo
            .volumes
            .iter()
            .filter(|v| matches!(v.kind, VolumeKind::Fixed | VolumeKind::Removable) && v.total > 0)
            .cloned()
            .collect();
        if volumes.is_empty() {
            widgets::card(ui, |ui| {
                ui.set_min_height(300.0);
                if self.topo_loading {
                    widgets::busy_state(ui, "Looking for drives", "Reading the volumes of this PC");
                } else {
                    widgets::empty_state(
                        ui,
                        Icon::DRIVE,
                        p.muted,
                        "No local volumes found",
                        "Connect a drive and press F5.",
                    );
                }
            });
            return;
        }
        if self
            .free_letter
            .map(|l| !volumes.iter().any(|v| v.letter == l))
            .unwrap_or(true)
        {
            self.free_letter = None;
        }
        let mut start: Option<char> = None;
        let mut cleanup: Option<char> = None;
        let mut optimise = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            widgets::card(ui, |ui| {
                widgets::section(ui, "Choose a volume");
                ui.spacing_mut().item_spacing.y = 2.0;
                for v in &volumes {
                    let active = self.free_letter == Some(v.letter);
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
                    if active {
                        ui.painter().rect_filled(rect, CornerRadius::same(9), p.selected);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(9), p.hover);
                    }
                    let c = rect.left_center() + vec2(20.0, 0.0);
                    ui.painter()
                        .circle_stroke(c, 8.0, Stroke::new(1.5_f32, if active { p.accent } else { p.faint }));
                    if active {
                        ui.painter().circle_filled(c, 4.5, p.accent);
                    }
                    let w = rect.width();
                    widgets::text_in(ui, cell(rect, 44.0, w * 0.34).translate(vec2(0.0, -9.0)), &v.title(), semibold(14.5), p.text);
                    widgets::text_in(
                        ui,
                        cell(rect, 44.0, w * 0.34).translate(vec2(0.0, 10.0)),
                        &format!("{} · {}", if v.fs.is_empty() { "Unknown" } else { &v.fs }, human_size(v.total)),
                        regular(12.5),
                        p.muted,
                    );
                    let used = 1.0 - v.free as f32 / v.total.max(1) as f32;
                    let bar = Rect::from_min_size(pos2(rect.left() + w * 0.36, rect.center().y - 3.0), vec2(w * 0.26, 6.0));
                    widgets::usage_bar(ui, bar, used, p.faint);
                    widgets::text_in(
                        ui,
                        cell(rect, w * 0.65, w - 110.0),
                        &format!("{} free to wipe", human_size(v.free)),
                        regular(13.5),
                        p.text,
                    );
                    widgets::paint_badge(ui, cell(rect, w - 96.0, w), v.media.label(), media_color(&p, v.media));
                    if resp.clicked() {
                        self.free_letter = Some(v.letter);
                    }
                }
            });

            let chosen = self.free_letter.and_then(|l| volumes.iter().find(|v| v.letter == l));
            widgets::card(ui, |ui| {
                widgets::section(ui, "How");
                self.algorithm_row(ui);
                widgets::divider(ui);
                let mut small = self.settings.small_files;
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 44.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.set_width((ui.available_width() - 80.0).max(200.0));
                        ui.label(RichText::new("Also fill the file table with tiny files").font(regular(14.5)));
                        ui.label(
                            RichText::new("Very small deleted files live inside the NTFS file table; this reuses those records. Slower.")
                                .size(12.5)
                                .color(p.muted),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::toggle(ui, small, true).clicked() {
                            small = !small;
                        }
                    });
                });
                if small != self.settings.small_files {
                    self.settings.small_files = small;
                    self.save_settings();
                }
                if let Some(v) = chosen {
                    if v.media.is_flash() {
                        ui.add_space(4.0);
                        widgets::note(
                            ui,
                            Icon::WARNING,
                            p.warn,
                            if v.trim {
                                "This is an SSD with TRIM. Windows already tells it which space is free, and the drive erases that space by itself; \"Optimise drives\" sends the TRIM again. Filling an SSD with data wears it and still cannot reach its spare areas."
                            } else {
                                "This is flash storage. Filling it wears the drive and cannot reach its spare areas; overwriting is a best effort here."
                            },
                        );
                        if v.trim {
                            ui.add_space(2.0);
                            if widgets::ghost_button(ui, "Open Optimise drives (TRIM)").clicked() {
                                optimise = true;
                            }
                        }
                    }
                    if !self.demo && crate::freespace::has_leftovers(std::path::Path::new(&format!("{}:\\", v.letter))) {
                        ui.add_space(4.0);
                        widgets::note(
                            ui,
                            Icon::INFO,
                            p.info,
                            "Temporary files from an interrupted wipe are still on this volume and take up space.",
                        );
                        if widgets::ghost_button(ui, "Remove the leftover temporary files").clicked() {
                            cleanup = Some(v.letter);
                        }
                    }
                }
                widgets::divider(ui);
                ui.add(
                    egui::Label::new(
                        RichText::new("Temporary files are written into a ShredForge-wipe folder on the volume until no room is left, rewritten once per further pass, then deleted, which frees the space again. It takes about as long as copying that much data. Shadow copies and backups keep what they have.")
                            .size(12.5)
                            .color(p.muted),
                    )
                    .wrap(),
                );
                ui.add_space(6.0);
                widgets::right_row(ui, 36.0, |ui| {
                    let label = match chosen {
                        Some(v) => format!("Wipe free space on {}:…", v.letter),
                        None => "Choose a volume first".to_string(),
                    };
                    if widgets::danger_button(ui, &Icon::BROOM.with(&label), chosen.is_some()).clicked() {
                        start = chosen.map(|v| v.letter);
                    }
                    ui.label(
                        RichText::new("You can pause or cancel; the temporary files are always removed")
                            .size(12.5)
                            .color(p.muted),
                    );
                });
            });
            ui.add_space(6.0);
        });
        if let Some(letter) = start {
            self.ask(Job::FreeSpace {
                letter,
                small_files: self.settings.small_files,
            });
        }
        if let Some(letter) = cleanup {
            match crate::freespace::remove_leftovers(std::path::Path::new(&format!("{letter}:\\")))
            {
                Ok(n) => self.toast(
                    format!(
                        "Removed {}.",
                        plural(n as u64, "leftover folder", "leftover folders")
                    ),
                    false,
                ),
                Err(e) => self.toast(e.to_string(), true),
            }
        }
        if optimise {
            self.open_in_shell("dfrgui.exe");
        }
    }

    // ----------------------------------------------------------------------------------
    // Drives and disks
    // ----------------------------------------------------------------------------------

    pub(super) fn drives_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        let mut refresh = false;
        Self::page_header(
            ui,
            "Drives and disks",
            "Overwrite a whole volume or a whole physical disk, including everything on it",
            |ui| {
                if widgets::ghost_button(ui, &Icon::REFRESH.with("Refresh"))
                    .on_hover_text("F5")
                    .clicked()
                {
                    refresh = true;
                }
            },
        );
        if refresh {
            self.reload_topology(&ctx);
        }
        if self.topo.volumes.is_empty() && self.topo.disks.is_empty() {
            widgets::card(ui, |ui| {
                ui.set_min_height(300.0);
                widgets::busy_state(
                    ui,
                    "Looking for drives",
                    "Reading the volumes and disks of this PC",
                );
            });
            return;
        }
        let mut ask: Option<Job> = None;
        let topo = self.topo.clone();
        let elevated = self.elevated || self.demo;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if !elevated {
                widgets::note(
                    ui,
                    Icon::SHIELD,
                    p.info,
                    "Wiping a volume or disk needs administrator rights. ShredForge asks for them when you start a wipe, and never before.",
                );
            }
            widgets::card(ui, |ui| {
                widgets::section(ui, "Volumes");
                ui.label(
                    RichText::new("A volume is one drive letter. Wiping it destroys its files and file system; other volumes on the same disk stay.")
                        .size(12.5)
                        .color(p.muted),
                );
                ui.spacing_mut().item_spacing.y = 0.0;
                for (n, v) in topo.volumes.iter().enumerate() {
                    if n > 0 {
                        widgets::divider(ui);
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
                    let w = rect.width();
                    let protected = v.protected_reason();
                    ui.painter().text(
                        rect.left_center() + vec2(18.0, 0.0),
                        Align2::CENTER_CENTER,
                        if v.kind == VolumeKind::Removable { Icon::USB.glyph() } else { Icon::DRIVE.glyph() },
                        regular(18.0),
                        if protected.is_some() { p.faint } else { p.accent },
                    );
                    widgets::text_in(ui, cell(rect, 42.0, w * 0.30).translate(vec2(0.0, -9.0)), &v.title(), semibold(14.5), p.text);
                    let disks = v.disks.iter().map(|d| format!("disk {d}")).collect::<Vec<_>>().join(", ");
                    widgets::text_in(
                        ui,
                        cell(rect, 42.0, w * 0.30).translate(vec2(0.0, 10.0)),
                        &format!("{} · on {}", if v.fs.is_empty() { "Unknown" } else { &v.fs }, if disks.is_empty() { "an unknown disk" } else { &disks }),
                        regular(12.5),
                        p.muted,
                    );
                    let used = 1.0 - v.free as f32 / v.total.max(1) as f32;
                    let bar = Rect::from_min_size(pos2(rect.left() + w * 0.32, rect.center().y + 8.0), vec2(w * 0.20, 5.0));
                    widgets::usage_bar(ui, bar, used, p.faint);
                    widgets::text_in(
                        ui,
                        cell(rect, w * 0.32, w * 0.54).translate(vec2(0.0, -8.0)),
                        &format!("{} of {} in use", human_size(v.total.saturating_sub(v.free)), human_size(v.total)),
                        regular(13.0),
                        p.text,
                    );
                    widgets::paint_badge(ui, cell(rect, w * 0.56, w * 0.64), v.media.label(), media_color(&p, v.media));
                    match protected {
                        Some(why) => {
                            let r = cell(rect, w * 0.66, w);
                            ui.painter().text(
                                r.right_center(),
                                Align2::RIGHT_CENTER,
                                Icon::LOCK.with(&format!("Protected: {why}")),
                                regular(13.0),
                                p.faint,
                            );
                        }
                        None => {
                            let r = Rect::from_min_size(pos2(rect.right() - 136.0, rect.center().y - 17.0), vec2(136.0, 34.0));
                            if outline_button(ui, r, ("wipe-volume", v.letter), &format!("Wipe volume {}:…", v.letter), p.danger) {
                                ask = Some(Job::Volume { letter: v.letter });
                            }
                        }
                    }
                }
            });
            widgets::card(ui, |ui| {
                widgets::section(ui, "Physical disks");
                ui.label(
                    RichText::new("The whole device: every volume and the partition table. Afterwards the disk is uninitialised. To retire an SSD, the manufacturer's secure erase is more thorough: an SSD has spare areas no program can reach.")
                        .size(12.5)
                        .color(p.muted),
                );
                ui.spacing_mut().item_spacing.y = 0.0;
                for (n, d) in topo.disks.iter().enumerate() {
                    if n > 0 {
                        widgets::divider(ui);
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
                    let w = rect.width();
                    let protected = topo.disk_protected_reason(d.number);
                    ui.painter().text(
                        rect.left_center() + vec2(18.0, 0.0),
                        Align2::CENTER_CENTER,
                        if d.removable { Icon::USB.glyph() } else { Icon::DRIVE.glyph() },
                        regular(18.0),
                        if protected.is_some() { p.faint } else { p.accent },
                    );
                    widgets::text_in(ui, cell(rect, 42.0, w * 0.30).translate(vec2(0.0, -9.0)), &d.title(), semibold(14.5), p.text);
                    widgets::text_in(
                        ui,
                        cell(rect, 42.0, w * 0.30).translate(vec2(0.0, 10.0)),
                        &format!(
                            "{} · {}",
                            if d.bus.is_empty() { "Unknown connection" } else { &d.bus },
                            if d.serial.is_empty() { "no serial number reported".to_string() } else { format!("S/N {}", d.serial) }
                        ),
                        regular(12.5),
                        p.muted,
                    );
                    let vols = topo.volumes_on_disk(d.number);
                    let vol_text = if vols.is_empty() {
                        "No volumes with a drive letter".to_string()
                    } else {
                        format!("Holds {}", vols.iter().map(|v| v.title()).collect::<Vec<_>>().join(", "))
                    };
                    widgets::text_in(ui, cell(rect, w * 0.32, w * 0.54).translate(vec2(0.0, -8.0)), &human_size(d.size), regular(13.0), p.text);
                    widgets::text_in(ui, cell(rect, w * 0.32, w * 0.54).translate(vec2(0.0, 10.0)), &vol_text, regular(12.5), p.muted);
                    widgets::paint_badge(ui, cell(rect, w * 0.56, w * 0.64), d.media.label(), media_color(&p, d.media));
                    match protected {
                        Some(why) => {
                            let r = cell(rect, w * 0.66, w);
                            ui.painter().text(
                                r.right_center(),
                                Align2::RIGHT_CENTER,
                                Icon::LOCK.with(&format!("Protected: {why}")),
                                regular(13.0),
                                p.faint,
                            );
                        }
                        None => {
                            let r = Rect::from_min_size(pos2(rect.right() - 136.0, rect.center().y - 17.0), vec2(136.0, 34.0));
                            if outline_button(ui, r, ("wipe-disk", d.number), &format!("Wipe disk {}…", d.number), p.danger) {
                                ask = Some(Job::Disk { number: d.number });
                            }
                        }
                    }
                }
            });
            ui.add_space(6.0);
        });
        if let Some(job) = ask {
            self.ask(job);
        }
    }

    // ----------------------------------------------------------------------------------
    // Recycle Bin
    // ----------------------------------------------------------------------------------

    pub(super) fn recycle_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let total: u64 = self.bin.iter().map(|i| i.size).sum();
        let subtitle = if !self.bin_loaded {
            "Reading the Recycle Bin…".to_string()
        } else if self.bin.is_empty() {
            "Emptying the bin only forgets the files; shredding overwrites them".to_string()
        } else {
            format!(
                "{} · {} · emptying only forgets them, shredding overwrites them",
                plural(self.bin.len() as u64, "deleted item", "deleted items"),
                human_size(total)
            )
        };
        let mut go = false;
        let has = !self.bin.is_empty();
        let picked: Vec<BinItem> = self
            .bin
            .iter()
            .filter(|i| i.key().is_some_and(|k| self.bin_picked.contains(k)))
            .cloned()
            .collect();
        let label = if picked.is_empty() || picked.len() == self.bin.len() {
            "Shred the Recycle Bin…".to_string()
        } else {
            format!(
                "Shred {} ({})…",
                plural(picked.len() as u64, "chosen item", "chosen items"),
                human_size(picked.iter().map(|i| i.size).sum())
            )
        };
        let mut toggle: Option<PathBuf> = None;
        let mut toggle_all = false;
        Self::page_header(ui, "Recycle Bin", &subtitle, |ui| {
            if widgets::danger_button(ui, &Icon::SHRED.with(&label), has)
                .on_hover_text(
                    "Tick items to shred only those; without ticks the whole bin is shredded",
                )
                .clicked()
            {
                go = true;
            }
        });
        if self.bin.is_empty() {
            widgets::card(ui, |ui| {
                ui.set_min_height((ui.available_height() - 40.0).max(300.0));
                if self.bin_loaded {
                    widgets::empty_state(
                        ui,
                        Icon::BIN,
                        p.ok,
                        "The Recycle Bin is empty",
                        "Files that were emptied from the bin earlier may still be recoverable. Wipe the free space of the drive to deal with those.",
                    );
                } else {
                    widgets::busy_state(
                        ui,
                        "Reading the Recycle Bin",
                        "Looking on every local drive",
                    );
                }
            });
        } else {
            let w = ui.available_width() - 24.0;
            let (c_name, c_from, c_date, c_size) = (84.0, w * 0.36, w - 250.0, w - 16.0);
            let h = ui.available_height();
            let bin = &self.bin;
            let chosen = &self.bin_picked;
            let all = picked.len() == bin.len();
            table_card(
                ui,
                h - 18.0,
                "bin-list",
                |ui, rect| {
                    let tick = Rect::from_center_size(
                        rect.left_center() + vec2(20.0, 0.0),
                        vec2(28.0, 28.0),
                    );
                    let resp = ui
                        .interact(tick, ui.id().with("bin-all"), Sense::click())
                        .on_hover_text("Choose all or none");
                    let state = match (all, picked.is_empty()) {
                        (true, _) => Some(true),
                        (_, true) => Some(false),
                        _ => None,
                    };
                    widgets::paint_checkbox(ui, tick, state, resp.hovered());
                    toggle_all = resp.clicked();
                    head(ui, rect, c_name, "NAME");
                    head(ui, rect, c_from, "DELETED FROM");
                    head(ui, rect, c_date, "DELETED ON");
                    head_right(ui, rect, c_size, "SIZE");
                },
                |ui| {
                    for item in bin {
                        let (rect, resp) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                        if resp.clicked() {
                            toggle = item.key().cloned();
                        }
                        if resp.hovered() {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(8), p.hover);
                        }
                        widgets::paint_checkbox(
                            ui,
                            Rect::from_center_size(
                                rect.left_center() + vec2(20.0, 0.0),
                                vec2(28.0, 28.0),
                            ),
                            Some(item.key().is_some_and(|k| chosen.contains(k))),
                            resp.hovered(),
                        );
                        ui.painter().text(
                            rect.left_center() + vec2(58.0, 0.0),
                            Align2::CENTER_CENTER,
                            if item.is_folder {
                                Icon::FOLDER.glyph()
                            } else {
                                Icon::DOCUMENT.glyph()
                            },
                            regular(17.0),
                            p.accent,
                        );
                        widgets::text_in(
                            ui,
                            cell(rect, c_name, c_from - 14.0),
                            item.name(),
                            semibold(14.0),
                            p.text,
                        );
                        let from = item
                            .original
                            .rsplit_once(['\\', '/'])
                            .map(|x| x.0.to_string())
                            .unwrap_or_default();
                        widgets::text_in(
                            ui,
                            cell(rect, c_from, c_date - 14.0),
                            &from,
                            regular(13.0),
                            p.muted,
                        );
                        widgets::text_in(
                            ui,
                            cell(rect, c_date, c_size - 90.0),
                            &item.deleted,
                            regular(13.0),
                            p.muted,
                        );
                        widgets::text_in_right(
                            ui,
                            cell(rect, c_size - 100.0, c_size),
                            &human_size(item.size),
                            regular(13.5),
                            p.text,
                        );
                    }
                },
            );
        }
        if let Some(key) = toggle {
            if !self.bin_picked.remove(&key) {
                self.bin_picked.insert(key);
            }
        }
        if toggle_all {
            if picked.len() == self.bin.len() {
                self.bin_picked.clear();
            } else {
                self.bin_picked = self.bin.iter().filter_map(|i| i.key().cloned()).collect();
            }
        }
        if go {
            // The list as it is shown, not whatever is in the bin a minute later.
            self.ask(Job::BinItems(if picked.is_empty() {
                self.bin.clone()
            } else {
                picked
            }));
        }
    }
}

fn describe(item: &ListItem) -> String {
    if item.refusal.is_some() {
        "Will not be shredded".into()
    } else if item.is_link {
        "Link: only the link is removed".into()
    } else if item.is_folder {
        match item.files {
            Some(n) => format!("Folder · {}", plural(n, "file", "files")),
            None => "Folder · counting…".into(),
        }
    } else {
        "File".into()
    }
}

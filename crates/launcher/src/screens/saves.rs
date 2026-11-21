//! Saves: the active save, backups, import/export/restore, a read-only
//! trainer summary and an opt-in editor. All file work is in `savestore`;
//! all format knowledge is in `savefile`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Ui};

use crate::savefile::{self, EditPlan, SaveInfo};
use crate::savestore::{self, BackupEntry};
use crate::style::{self, Tone, MUTED};
use crate::platform;

#[derive(Clone)]
struct Target {
    rom: PathBuf,
    save: PathBuf,
}

struct Loaded {
    exists: bool,
    size: u64,
    modified: Option<i64>,
    info: Result<SaveInfo, String>,
}

enum Confirm {
    None,
    Import(PathBuf),
    Restore(PathBuf),
}

/// Editor state. Deliberately has no `Serialize` and is never written
/// anywhere: it starts disabled on every launch.
struct Editor {
    enabled: bool,
    money_text: String,
    preview: Option<Result<EditPlan, String>>,
    preview_money: u32,
    confirm_write: bool,
}

impl Editor {
    fn new() -> Self {
        Self { enabled: false, money_text: String::new(), preview: None, preview_money: 0, confirm_write: false }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }
}

pub struct SavesScreen {
    target: Option<Target>,
    loaded: Option<Loaded>,
    backups: Vec<BackupEntry>,
    refreshed: Option<Instant>,
    ext_running: bool,
    scanned: Option<Instant>,
    notice: Option<(Tone, String)>,
    confirm: Confirm,
    editor: Editor,
}

impl SavesScreen {
    pub fn new() -> Self {
        Self {
            target: None,
            loaded: None,
            backups: Vec::new(),
            refreshed: None,
            ext_running: false,
            scanned: None,
            notice: None,
            confirm: Confirm::None,
            editor: Editor::new(),
        }
    }

    fn refresh(&mut self) {
        self.refreshed = Some(Instant::now());
        let Some(t) = &self.target else {
            self.loaded = None;
            self.backups.clear();
            return;
        };
        let meta = std::fs::metadata(&t.save).ok();
        self.loaded = Some(match meta {
            None => Loaded { exists: false, size: 0, modified: None, info: Err("no save file yet".into()) },
            Some(m) => Loaded {
                exists: true,
                size: m.len(),
                modified: m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64),
                info: savestore::read_save(&t.save).map(|(_, i)| i),
            },
        });
        self.backups = savestore::list_backups(&t.save);
    }

    fn running(&self, own: bool) -> bool {
        own || self.ext_running
    }

    fn say(&mut self, tone: Tone, msg: impl Into<String>) {
        self.notice = Some((tone, msg.into()));
    }

    pub fn ui(&mut self, ui: &mut Ui, target: Option<(PathBuf, PathBuf)>, own_game_running: bool) {
        let new_target = target.map(|(rom, save)| Target { rom, save });
        let changed = match (&self.target, &new_target) {
            (Some(a), Some(b)) => a.save != b.save,
            (None, None) => false,
            _ => true,
        };
        if changed {
            self.target = new_target;
            self.confirm = Confirm::None;
            self.editor.reset();
            self.notice = None;
            self.scanned = None;
            self.refresh();
        }
        let stale = self.refreshed.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        if stale {
            self.refresh();
        }
        if self.scanned.is_none_or(|t| t.elapsed() > Duration::from_millis(1500)) {
            self.scanned = Some(Instant::now());
            self.ext_running = self.target.as_ref().is_some_and(|t| savestore::game_running_elsewhere(&t.rom));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(1000));

        let locked = self.running(own_game_running);
        if locked && self.editor.enabled {
            // Never leave editing armed while the game is up.
            self.editor.reset();
        }

        style::page_header(ui, "Saves", "Back up, move and inspect your save file.");

        let Some(target) = self.target.clone() else {
            style::card(ui, "No game selected", |ui| {
                ui.label(
                    RichText::new("Choose a valid ROM on the Home page first: the save file lives next to it.")
                        .color(MUTED),
                );
            });
            return;
        };

        self.active_card(ui, &target, locked);
        self.confirm_row(ui, &target, locked);
        if let Some((tone, msg)) = self.notice.clone() {
            ui.horizontal_wrapped(|ui| {
                style::badge(ui, if tone == Tone::Bad { "problem" } else { "done" }, tone);
                ui.label(RichText::new(msg).color(tone.color()));
            });
        }
        self.backups_card(ui, &target, locked);
        self.summary_card(ui);
        self.editor_card(ui, &target, locked);
    }

    fn active_card(&mut self, ui: &mut Ui, t: &Target, locked: bool) {
        let mut do_backup = false;
        let mut do_import = false;
        let mut do_export = false;
        style::card(ui, "Active save", |ui| {
            ui.horizontal(|ui| {
                style::badge(ui, "active", Tone::Ok);
                match &self.loaded {
                    Some(l) if l.exists => match &l.info {
                        Ok(i) => style::badge(ui, &format!("valid, slot {} newest", i.active_slot + 1), Tone::Ok),
                        Err(_) => style::badge(ui, "unreadable", Tone::Bad),
                    },
                    _ => style::badge(ui, "no save yet", Tone::Neutral),
                }
                if locked {
                    style::badge(ui, "in use by the game: locked", Tone::Warn);
                } else {
                    style::badge(ui, "not in use", Tone::Neutral);
                }
            });
            style::kv(ui, "File", t.save.display().to_string());
            if let Some(l) = self.loaded.as_ref().filter(|l| l.exists) {
                style::kv(ui, "Size", format!("{} ({} bytes)", style::human_size(l.size), l.size));
                if let Some(m) = l.modified {
                    style::kv(ui, "Modified", savestore::pretty_stamp(&savestore::local_stamp(m)));
                }
                if let Err(e) = &l.info {
                    ui.colored_label(style::ERR, e);
                }
            } else {
                ui.label(RichText::new("The game creates this file the first time you save in it.").color(MUTED));
            }
            ui.add_space(4.0);
            let exists = self.loaded.as_ref().is_some_and(|l| l.exists);
            ui.horizontal_wrapped(|ui| {
                do_backup = style::secondary_button(ui, "Create backup", exists).clicked();
                do_import = style::secondary_button(ui, "Import .sav\u{2026}", !locked).clicked();
                do_export = style::secondary_button(ui, "Export .sav\u{2026}", exists).clicked();
                if style::secondary_button(ui, "Saves folder", true).clicked() {
                    if let Some(d) = t.save.parent() {
                        if let Err(e) = platform::open_folder(d) {
                            self.notice = Some((Tone::Bad, e));
                        }
                    }
                }
                if style::secondary_button(ui, "Backups folder", true).clicked() {
                    if let Err(e) = platform::open_folder(&savestore::backup_dir(&t.save)) {
                        self.notice = Some((Tone::Bad, e));
                    }
                }
            });
            if locked {
                ui.label(
                    RichText::new("Import, restore and editing are disabled while the game is running.")
                        .size(12.0)
                        .color(MUTED),
                );
            }
        });
        ui.add_space(2.0);
        if do_backup {
            match savestore::create_backup(&t.save, "manual", savestore::unix_now()) {
                Ok(p) => self.say(Tone::Ok, format!("Backup created and verified: {}", p.display())),
                Err(e) => self.say(Tone::Bad, e),
            }
            self.refresh();
        }
        if do_import {
            if let Some(p) = platform::pick_save() {
                // Check it before even asking: a bad file never reaches the confirmation.
                match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| savefile::parse(&b)) {
                    Ok(_) => self.confirm = Confirm::Import(p),
                    Err(e) => self.say(Tone::Bad, format!("{} cannot be imported: {e}", p.display())),
                }
            }
        }
        if do_export {
            let name = t.save.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "save.sav".into());
            if let Some(dest) = platform::save_as(&name) {
                match savestore::export_save(&t.save, &dest) {
                    Ok(()) => self.say(Tone::Ok, format!("Exported and verified: {}", dest.display())),
                    Err(e) => self.say(Tone::Bad, e),
                }
            }
        }
    }

    fn confirm_row(&mut self, ui: &mut Ui, t: &Target, locked: bool) {
        let (title, body, path) = match &self.confirm {
            Confirm::None => return,
            Confirm::Import(p) => (
                "Replace the active save?",
                format!("The active save will be replaced by {}. A verified backup of the current save is made first.", p.display()),
                p.clone(),
            ),
            Confirm::Restore(p) => (
                "Restore this backup?",
                format!("The active save will be replaced by {}. A verified backup of the current save is made first.", p.display()),
                p.clone(),
            ),
        };
        let is_import = matches!(self.confirm, Confirm::Import(_));
        let mut go = false;
        let mut cancel = false;
        style::card(ui, title, |ui| {
            ui.label(RichText::new(body).color(MUTED));
            ui.horizontal(|ui| {
                go = style::secondary_button(ui, if is_import { "Import and replace" } else { "Restore" }, !locked).clicked();
                cancel = style::secondary_button(ui, "Cancel", true).clicked();
            });
        });
        if cancel {
            self.confirm = Confirm::None;
        }
        if go {
            let now = savestore::unix_now();
            let res = if is_import {
                savestore::import_save(&path, &t.save, locked, now)
            } else {
                savestore::restore_backup(&path, &t.save, locked, now)
            };
            self.confirm = Confirm::None;
            match res {
                Ok(b) => {
                    let what = if is_import { "Imported" } else { "Restored" };
                    let kept = b.map(|p| format!(" Previous save kept at {}.", p.display())).unwrap_or_default();
                    self.say(Tone::Ok, format!("{what} and verified.{kept}"));
                }
                Err(e) => self.say(Tone::Bad, e),
            }
            self.editor.reset();
            self.refresh();
        }
    }

    fn backups_card(&mut self, ui: &mut Ui, _t: &Target, locked: bool) {
        let mut restore: Option<PathBuf> = None;
        style::card(ui, "Backups", |ui| {
            if self.backups.is_empty() {
                ui.label(RichText::new("No backups yet. Create one before anything risky.").color(MUTED));
                return;
            }
            for b in &self.backups {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(savestore::pretty_stamp(&b.stamp)).size(14.0));
                    if !b.label.is_empty() {
                        style::badge(ui, &b.label, Tone::Neutral);
                    }
                    style::badge(ui, if b.valid { "valid" } else { "damaged" }, if b.valid { Tone::Ok } else { Tone::Bad });
                    ui.label(RichText::new(style::human_size(b.size)).size(12.0).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if style::secondary_button(ui, "Restore\u{2026}", !locked).clicked() {
                            restore = Some(b.path.clone());
                        }
                    });
                });
            }
        });
        ui.add_space(2.0);
        if let Some(p) = restore {
            self.confirm = Confirm::Restore(p);
        }
    }

    fn summary_card(&mut self, ui: &mut Ui) {
        style::card(ui, "Trainer summary (read-only)", |ui| {
            let Some(l) = &self.loaded else { return };
            let info = match &l.info {
                Ok(i) => i,
                Err(e) => {
                    ui.label(RichText::new(format!("Cannot read this save: {e}")).color(MUTED));
                    return;
                }
            };
            style::kv(ui, "Trainer", info.name.clone());
            style::kv(ui, "Trainer ID", format!("{} (secret ID {})", info.trainer_id, info.secret_id));
            style::kv(ui, "Play time", format!("{}:{:02}:{:02}", info.hours, info.minutes, info.seconds));
            style::kv(ui, "Money", savefile::group(info.money));
            if info.party.is_empty() {
                style::kv(ui, "Party", "empty");
            } else {
                style::kv(ui, "Party", format!("{} Pok\u{e9}mon", info.party.len()));
                for m in &info.party {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        style::key(ui, "");
                        ui.label(format!("{}   Lv {}   HP {}/{}", m.nickname, m.level, m.hp, m.max_hp));
                    });
                }
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Not available (their location in Unbound's save is not verified, so they are not guessed): \
                     badges, Pok\u{e9}dex progress, bag items, species names, moves, stats, flags and events.",
                )
                .size(12.0)
                .color(MUTED),
            );
            ui.label(
                RichText::new(format!(
                    "Slot {} is the newest (save #{}). Slot 1: {}; slot 2: {}.",
                    info.active_slot + 1,
                    info.counter,
                    slot_text(&info.slots[0]),
                    slot_text(&info.slots[1]),
                ))
                .size(12.0)
                .color(MUTED),
            );
        });
        ui.add_space(2.0);
    }

    fn editor_card(&mut self, ui: &mut Ui, t: &Target, locked: bool) {
        let valid = self.loaded.as_ref().is_some_and(|l| l.info.is_ok());
        let current_money = self.loaded.as_ref().and_then(|l| l.info.as_ref().ok()).map(|i| i.money);
        let mut write_now = false;
        let mut preview_now = false;
        let mut cancel_confirm = false;
        style::card(ui, "Save editor", |ui| {
            ui.label(
                RichText::new(
                    "Editing is off every time the launcher starts. The checkbox only unlocks the controls: \
                     nothing is written until you confirm. Only money is supported; it is the one editable \
                     field whose storage was verified in-game.",
                )
                .size(12.0)
                .color(MUTED),
            );
            ui.add_enabled_ui(!locked && valid, |ui| {
                if ui.checkbox(&mut self.editor.enabled, "Enable Save Editing").changed() {
                    self.editor.preview = None;
                    self.editor.confirm_write = false;
                    if self.editor.enabled {
                        self.editor.money_text = current_money.map(|m| m.to_string()).unwrap_or_default();
                    }
                }
            });
            if locked {
                ui.colored_label(style::WARN, "The game is running: editing is unavailable.");
            }
            ui.add_enabled_ui(self.editor.enabled && !locked && valid, |ui| {
                ui.horizontal(|ui| {
                    style::key(ui, "Money");
                    let r = ui.add(egui::TextEdit::singleline(&mut self.editor.money_text).desired_width(120.0));
                    if r.changed() {
                        self.editor.money_text.retain(|c| c.is_ascii_digit());
                        self.editor.preview = None;
                        self.editor.confirm_write = false;
                    }
                    ui.label(RichText::new(format!("0 to {}", savefile::group(savefile::MAX_MONEY))).size(12.0).color(MUTED));
                });
                preview_now = style::secondary_button(ui, "Preview changes", true).clicked();
                match &self.editor.preview {
                    Some(Ok(plan)) => {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Changes that would be written").strong());
                        for c in &plan.changes {
                            ui.label(RichText::new(format!("{}:  {}  \u{2192}  {}", c.label, c.from, c.to)).size(13.0));
                        }
                        let total: usize = plan.changed_ranges.iter().map(|r| r.1).sum();
                        ui.label(RichText::new(format!("{total} bytes change in the file. A verified backup is created first, the file is replaced atomically, then re-read and checked; if that fails the original is put back.")).size(12.0).color(MUTED));
                        if self.editor.confirm_write {
                            ui.horizontal(|ui| {
                                write_now = style::primary_button(ui, "Write changes", true).clicked();
                                cancel_confirm = style::secondary_button(ui, "Cancel", true).clicked();
                            });
                        } else if style::secondary_button(ui, "Write changes\u{2026}", true).clicked() {
                            self.editor.confirm_write = true;
                        }
                    }
                    Some(Err(e)) => {
                        ui.colored_label(style::ERR, e);
                    }
                    None => {}
                }
            });
        });
        ui.add_space(2.0);
        if cancel_confirm {
            self.editor.confirm_write = false;
        }
        if preview_now {
            self.editor.preview = Some(match (self.editor.money_text.parse::<u32>(), std::fs::read(&t.save)) {
                (Ok(m), Ok(bytes)) => {
                    self.editor.preview_money = m;
                    savefile::plan_money_edit(&bytes, m)
                }
                (Err(_), _) => Err("enter a whole number of money".into()),
                (_, Err(e)) => Err(e.to_string()),
            });
            self.editor.confirm_write = false;
        }
        if write_now {
            let m = self.editor.preview_money;
            match savestore::apply_money_edit(&t.save, m, locked, savestore::unix_now()) {
                Ok(out) => self.say(
                    Tone::Ok,
                    format!("Money set to {} and verified by re-reading the file. Original kept at {}.", savefile::group(out.info.money), out.backup.display()),
                ),
                Err(e) => self.say(Tone::Bad, e),
            }
            // Editing switches itself off after a write.
            self.editor.reset();
            self.refresh();
        }
    }
}

fn slot_text(s: &savefile::SlotInfo) -> String {
    if s.valid {
        format!("valid (save #{})", s.counter)
    } else {
        format!("not usable ({})", s.problem.as_deref().unwrap_or("?"))
    }
}

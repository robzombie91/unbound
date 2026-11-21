//! Builds: every native translation library the runtime knows about, with
//! only the facts that were actually recorded, plus build/rebuild with real
//! progress, live output and saved logs.
//!
//! All facts come from `recomp builds --json` (the runtime owns the cache
//! key and the build records); all work is a child `recomp prepare`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Ui};

use crate::runtime::{BuildEntry, BuildsReport, CleanPlan, CleanResult, JobKind};
use crate::savestore;
use crate::screens::home::{known_title, HomeScreen, Outcome, Phase};
use crate::style::{self, Tone, MUTED};
use crate::platform;

type Pending = Receiver<(Result<BuildsReport, String>, Result<CleanPlan, String>)>;
type Deleting = Receiver<Result<CleanResult, String>>;

pub struct BuildsScreen {
    report: Option<Result<BuildsReport, String>>,
    rx: Option<Pending>,
    for_rom: Option<PathBuf>,
    refreshed: Option<Instant>,
    was_busy: bool,
    selected: Option<PathBuf>,
    errors_only: bool,
    old_log: Option<(PathBuf, String)>,
    notice: Option<String>,
    /// The runtime's cleanup list (read-only; nothing is removed by loading it).
    clean: Option<Result<CleanPlan, String>>,
    /// Ids the user ticked. Empty at every start: cleanup is opt-in.
    ticked: HashSet<String>,
    confirming: bool,
    deleting: Option<Deleting>,
    clean_result: Option<Result<CleanResult, String>>,
}

fn not_recorded(ui: &mut Ui, key: &str) {
    ui.horizontal(|ui| {
        style::key(ui, key);
        ui.label(RichText::new("not recorded").italics().size(13.0).color(MUTED));
    });
}

fn date(unix: u64) -> String {
    savestore::pretty_stamp(&savestore::local_stamp(unix as i64))
}

pub fn duration_text(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{} h {:02} min {:02} s", s / 3600, (s / 60) % 60, s % 60)
    } else if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{:.1} s", d.as_secs_f64())
    }
}

fn label_text(b: &BuildEntry) -> String {
    match (b.label_kind.as_str(), &b.label_digest) {
        ("files", Some(d)) => format!("recorded labels #{d}"),
        ("gamedb", Some(d)) => format!("game database #{d}"),
        _ => "no label set".to_string(),
    }
}

fn status_badge(ui: &mut Ui, b: &BuildEntry) {
    match b.status.as_str() {
        "selected" => style::badge(ui, "selected: play uses this", Tone::Ok),
        "superseded" => style::badge(ui, "superseded", Tone::Warn),
        "obsolete" => style::badge(ui, "obsolete revision", Tone::Bad),
        _ => style::badge(ui, "other game or settings", Tone::Neutral),
    }
    match b.compatible {
        Some(true) => style::badge(ui, "loads in this runtime", Tone::Ok),
        Some(false) => style::badge(ui, "does not load here", Tone::Bad),
        None => style::badge(ui, "not checked", Tone::Neutral),
    }
}

impl BuildsScreen {
    pub fn new() -> Self {
        Self {
            report: None,
            rx: None,
            for_rom: None,
            refreshed: None,
            was_busy: false,
            selected: None,
            errors_only: false,
            old_log: None,
            notice: None,
            clean: None,
            ticked: HashSet::new(),
            confirming: false,
            deleting: None,
            clean_result: None,
        }
    }

    fn refresh(&mut self, home: &HomeScreen, ctx: &egui::Context) {
        self.refreshed = Some(Instant::now());
        self.for_rom = home.rom_path().map(PathBuf::from);
        let (tx, rx) = channel();
        let rt = home.runtime();
        let rom = self.for_rom.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send((rt.builds(rom.as_deref()), rt.clean_list(rom.as_deref())));
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    pub fn ui(&mut self, ui: &mut Ui, home: &mut HomeScreen) {
        if let Some(rx) = &self.rx {
            if let Ok((r, c)) = rx.try_recv() {
                self.report = Some(r);
                // Only items the runtime still lists can stay ticked.
                if let Ok(plan) = &c {
                    let live: HashSet<&String> = plan.items.iter().map(|i| &i.id).collect();
                    self.ticked.retain(|id| live.contains(id));
                    if self.ticked.is_empty() {
                        self.confirming = false;
                    }
                } else {
                    self.ticked.clear();
                    self.confirming = false;
                }
                self.clean = Some(c);
                self.rx = None;
            }
        }
        if let Some(rx) = &self.deleting {
            if let Ok(r) = rx.try_recv() {
                self.clean_result = Some(r);
                self.deleting = None;
                self.ticked.clear();
                self.confirming = false;
                self.refreshed = None; // re-scan the cache now
            }
        }
        let busy = home.job_view().busy;
        let rom_changed = self.for_rom.as_deref() != home.rom_path();
        let finished_now = self.was_busy && !busy;
        let stale = self.refreshed.is_none_or(|t| t.elapsed() > Duration::from_secs(8));
        if self.rx.is_none() && (rom_changed || finished_now || (stale && !busy)) {
            self.refresh(home, ui.ctx());
        }
        self.was_busy = busy;
        if busy {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }

        style::page_header(ui, "Builds", "Native translation libraries: what exists, what it was built from, and build it again.");

        self.build_card(ui, home);
        self.output_card(ui, home);
        self.list_card(ui, home);
        self.logs_card(ui);
        self.storage_card(ui);
        self.clean_card(ui, home);
        self.explain_card(ui);
        if let Some(n) = &self.notice {
            ui.colored_label(style::ERR, n);
        }
    }

    // ------------------------------------------------------------ build

    fn build_card(&mut self, ui: &mut Ui, home: &mut HomeScreen) {
        let doc = home.doctor_ok().cloned();
        let rom_valid = doc.as_ref().and_then(|d| d.rom.as_ref()).is_some_and(|r| r.valid);
        let ready = doc.as_ref().is_some_and(|d| d.native_ready());
        let compiler_ok = doc.as_ref().is_some_and(|d| d.compiler.found);
        let (busy, kind, frac_label, elapsed, running) = {
            let v = home.job_view();
            let fl = match v.phase {
                Phase::Building { frac, label } => Some((*frac, label.clone())),
                _ => None,
            };
            (v.busy, v.kind, fl, v.elapsed, v.running)
        };
        let mut start: Option<JobKind> = None;
        let mut cancel = false;
        style::card(ui, "Build", |ui| {
            let title = match (home.rom_path(), doc.as_ref().and_then(|d| d.rom.as_ref())) {
                (None, _) => "No game selected: choose a ROM on the Home page".to_string(),
                (Some(p), Some(r)) => known_title(&r.sha256)
                    .map(str::to_string)
                    .unwrap_or_else(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
                (Some(p), None) => p.display().to_string(),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(16.0).strong());
                if rom_valid {
                    if ready {
                        style::badge(ui, "library ready", Tone::Ok);
                    } else {
                        style::badge(ui, "no library yet", Tone::Warn);
                    }
                }
            });
            match &doc {
                Some(d) => {
                    style::kv(ui, "Runtime", format!("recomp {} (loads translation revision {})", d.version, d.translation_rev));
                    ui.horizontal(|ui| {
                        style::key(ui, "C compiler");
                        if compiler_ok {
                            ui.label(RichText::new(&d.compiler.description).size(13.0));
                        } else {
                            style::badge(ui, "missing", Tone::Bad);
                            ui.label(RichText::new("install gcc or clang to build").size(13.0).color(style::ERR));
                        }
                    });
                }
                None => {
                    ui.label(RichText::new("Asking the runtime\u{2026}").color(MUTED));
                }
            }
            ui.add_space(4.0);
            let can = !busy && rom_valid && compiler_ok;
            ui.horizontal(|ui| {
                if style::primary_button(ui, if ready { "Rebuild native library" } else { "Build native library" }, can).clicked() {
                    start = Some(JobKind::Build { rebuild: ready });
                }
                if busy && matches!(kind, Some(JobKind::Build { .. })) && style::secondary_button(ui, "Cancel build", true).clicked() {
                    cancel = true;
                }
            });
            if matches!(kind, Some(JobKind::Play)) {
                ui.label(RichText::new("A play session is running from the Home page; building is paused until it ends.").size(12.0).color(MUTED));
            } else if ready && !busy {
                ui.label(
                    RichText::new("Rebuilding keeps the current library until the new one is complete, so a failed or cancelled build changes nothing. Building does not start the game.")
                        .size(12.0)
                        .color(MUTED),
                );
            }
            if !rom_valid && !busy {
                ui.label(RichText::new("Choose a valid ROM to enable building.").size(12.0).color(MUTED));
            }
            if let Some((frac, label)) = &frac_label {
                ui.add_space(6.0);
                let what = if matches!(kind, Some(JobKind::Play)) { "Preparing to play" } else { "Building" };
                ui.label(RichText::new(what).strong());
                let t = elapsed.map(duration_text).unwrap_or_default();
                style::progress(ui, *frac, &format!("{:.0}%   {label}   \u{b7}   elapsed {t}", frac * 100.0));
            } else if running {
                ui.label(RichText::new("running\u{2026}").color(MUTED));
            }
        });
        ui.add_space(2.0);
        if let Some(k) = start {
            home.start(k);
        }
        if cancel {
            home.cancel_job();
        }
    }

    fn output_card(&mut self, ui: &mut Ui, home: &HomeScreen) {
        let v = home.job_view();
        let has_log = !v.log.is_empty();
        if !has_log && v.outcome.is_none() {
            return;
        }
        style::card(ui, "Output", |ui| {
            match v.outcome {
                Some(Outcome::Built { blocks, reused }) => {
                    ui.horizontal(|ui| {
                        style::badge(ui, if *reused { "library already up to date" } else { "build succeeded" }, Tone::Ok);
                        ui.label(format!("{blocks} native blocks"));
                        if let Some(d) = v.elapsed.filter(|_| !v.running) {
                            ui.label(RichText::new(format!("in {}", duration_text(d))).color(MUTED));
                        }
                    });
                }
                Some(Outcome::Failed(msg)) => {
                    ui.horizontal(|ui| {
                        style::badge(ui, "build failed", Tone::Bad);
                        if let Some(d) = v.elapsed.filter(|_| !v.running) {
                            ui.label(RichText::new(format!("after {}", duration_text(d))).color(MUTED));
                        }
                    });
                    ui.colored_label(style::ERR, msg);
                    ui.label(RichText::new("The previous library, if there was one, is untouched.").size(12.0).color(MUTED));
                }
                Some(Outcome::Cancelled) => {
                    style::badge(ui, "cancelled", Tone::Warn);
                    ui.label(RichText::new("Stopped on request. The previous library, if there was one, is untouched; leftover compile files are removed by the next build.").size(12.0).color(MUTED));
                }
                _ => {}
            }
            if let Some(l) = &home.last_log {
                match l {
                    Ok(p) => ui.label(RichText::new(format!("Log saved: {}", p.display())).size(12.0).color(MUTED)),
                    Err(e) => ui.colored_label(style::WARN, e),
                };
            }
            if has_log {
                ui.checkbox(&mut self.errors_only, "Show errors and warnings only");
                egui::ScrollArea::vertical().max_height(220.0).stick_to_bottom(true).id_salt("live-log").show(ui, |ui| {
                    for l in v.log.iter().filter(|l| !self.errors_only || is_problem(l)) {
                        ui.label(RichText::new(l).monospace().size(11.5).color(line_color(l)));
                    }
                });
            }
        });
        ui.add_space(2.0);
    }

    // ------------------------------------------------------------ list

    fn list_card(&mut self, ui: &mut Ui, home: &HomeScreen) {
        let report = match &self.report {
            Some(Ok(r)) => Some(r.clone()),
            _ => None,
        };
        style::card(ui, "Native libraries", |ui| {
            match &self.report {
                None => {
                    ui.label(RichText::new("Reading the cache\u{2026}").color(MUTED));
                    return;
                }
                Some(Err(e)) => {
                    ui.colored_label(style::ERR, format!("Could not read the build list: {e}"));
                    return;
                }
                Some(Ok(_)) => {}
            }
            let r = report.as_ref().unwrap();
            ui.label(
                RichText::new(format!(
                    "{} in {}. Facts marked \u{201c}not recorded\u{201d} were never saved by the runtime that built that library; nothing is guessed.",
                    if r.builds.len() == 1 { "1 library".to_string() } else { format!("{} libraries", r.builds.len()) },
                    r.cache.display()
                ))
                .size(12.0)
                .color(MUTED),
            );
            if r.builds.is_empty() {
                ui.add_space(4.0);
                ui.label("No native library has been built yet.");
            }
            for w in &r.warnings {
                ui.colored_label(style::WARN, w);
            }
            for b in &r.builds {
                ui.add_space(4.0);
                let open = self.selected.as_deref() == Some(b.path.as_path());
                egui::Frame::new()
                    .fill(if open { style::FIELD } else { egui::Color32::TRANSPARENT })
                    .stroke(egui::Stroke::new(1.0, style::CARD_EDGE))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let title = format!(
                            "{}  \u{b7}  translation r{}  \u{b7}  {}",
                            known_title(&b.sha256).map(str::to_string).unwrap_or_else(|| format!("unrecognised ROM {}", &b.sha256[..8.min(b.sha256.len())])),
                            b.rev,
                            label_text(b)
                        );
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(egui::Button::new(RichText::new(title).size(14.0).strong()).frame(false)).clicked() {
                                self.selected = if open { None } else { Some(b.path.clone()) };
                            }
                            status_badge(ui, b);
                        });
                        ui.label(
                            RichText::new(format!(
                                "{}  \u{b7}  file modified {}",
                                style::human_size(b.size),
                                b.mtime.map(date).unwrap_or_else(|| "unknown".into())
                            ))
                            .size(12.0)
                            .color(MUTED),
                        );
                        if open {
                            self.details(ui, b, r, home);
                        } else {
                            ui.label(RichText::new("Click the title for details").size(11.5).color(MUTED));
                        }
                    });
            }
        });
        ui.add_space(2.0);
    }

    fn details(&mut self, ui: &mut Ui, b: &BuildEntry, r: &BuildsReport, home: &HomeScreen) {
        ui.add_space(6.0);
        // Identities: four different things that are easy to confuse.
        ui.label(RichText::new("Identity").strong());
        style::kv(
            ui,
            "ROM (SHA-256)",
            format!(
                "{}{}",
                b.sha256,
                match (b.for_selected_rom, r.rom_sha256.is_some()) {
                    (true, _) => "   (the selected ROM)",
                    (false, true) => "   (a different ROM)",
                    _ => "",
                }
            ),
        );
        style::kv(ui, "Label set", label_text(b));
        style::kv(
            ui,
            "BIOS",
            match &b.bios8 {
                Some(h) => format!("real BIOS #{h}"),
                None => "none (built-in BIOS substitute)".into(),
            },
        );
        style::kv(ui, "EWRAM option", if b.ewram { "experimental EWRAM translation" } else { "off (standard)" });
        style::kv(ui, "Translation rev.", format!("{} (this runtime loads {})", b.rev, r.translation_rev));
        ui.add_space(4.0);
        ui.label(RichText::new("Compatibility").strong());
        match (b.compatible, &b.load_error) {
            (Some(true), _) => style::kv(ui, "This runtime", format!("loads it ({} blocks)", b.blocks.unwrap_or(0))),
            (Some(false), Some(e)) => {
                ui.colored_label(style::ERR, e);
            }
            _ => style::kv(ui, "This runtime", "not checked"),
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Build record").strong());
        match &b.meta {
            None => {
                ui.label(RichText::new("No build record exists for this library (it was built before records were kept, or by another tool). Only the file facts above are known.").size(12.5).color(MUTED));
            }
            Some(m) => {
                match m.started_unix { Some(t) => style::kv(ui, "Build started", date(t)), None => not_recorded(ui, "Build started") }
                match m.duration_ms { Some(ms) => style::kv(ui, "Duration", duration_text(Duration::from_millis(ms))), None => not_recorded(ui, "Duration") }
                match m.blocks { Some(n) => style::kv(ui, "Blocks", n.to_string()), None => not_recorded(ui, "Blocks") }
                match m.instructions { Some(n) => style::kv(ui, "Instructions", n.to_string()), None => not_recorded(ui, "Instructions") }
                match m.units { Some(n) => style::kv(ui, "C units", n.to_string()), None => not_recorded(ui, "C units") }
                match &m.runtime_version { Some(v) => style::kv(ui, "Built by runtime", format!("recomp {v}")), None => not_recorded(ui, "Built by runtime") }
                match &m.compiler { Some(c) => style::kv(ui, "Compiler", c.clone()), None => not_recorded(ui, "Compiler") }
                match (&m.label_source, m.label_entries) {
                    (Some(s), Some(n)) => style::kv(ui, "Label entries", format!("{n} ({s})")),
                    _ => not_recorded(ui, "Label entries"),
                }
            }
        }
        not_recorded(ui, "Git commit");
        ui.add_space(4.0);
        style::kv(ui, "File", b.path.display().to_string());
        let _ = home;
        if style::secondary_button(ui, "Open build directory", true).clicked() {
            if let Some(d) = b.path.parent() {
                if let Err(e) = platform::open_folder(d) {
                    self.notice = Some(e);
                }
            }
        }
    }

    // ------------------------------------------------------------ logs / storage

    fn logs_card(&mut self, ui: &mut Ui) {
        let Some(Ok(r)) = &self.report else { return };
        let dir = r.logs_dir.clone();
        let mut files: Vec<(String, PathBuf, u64)> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
                    .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path(), e.metadata().map(|m| m.len()).unwrap_or(0)))
                    .collect()
            })
            .unwrap_or_default();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        style::card(ui, "Build logs", |ui| {
            if files.is_empty() {
                ui.label(RichText::new("No build logs yet. Each build or rebuild started here saves its output.").color(MUTED));
                return;
            }
            for (name, path, size) in files.iter().take(12) {
                ui.horizontal(|ui| {
                    let result = name.rsplit('.').nth(1).unwrap_or("");
                    let tone = match result { "ok" => Tone::Ok, "cancelled" => Tone::Warn, _ => Tone::Bad };
                    style::badge(ui, result, tone);
                    ui.label(RichText::new(name).size(13.0));
                    ui.label(RichText::new(style::human_size(*size)).size(12.0).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if style::secondary_button(ui, "View", true).clicked() {
                            self.old_log = Some((path.clone(), std::fs::read_to_string(path).unwrap_or_else(|e| format!("cannot read: {e}"))));
                        }
                    });
                });
            }
            if let Some((p, text)) = &self.old_log {
                ui.add_space(6.0);
                ui.label(RichText::new(p.display().to_string()).size(12.0).color(MUTED));
                egui::ScrollArea::vertical().max_height(240.0).id_salt("old-log").show(ui, |ui| {
                    for l in text.lines() {
                        ui.label(RichText::new(l).monospace().size(11.5).color(line_color(l)));
                    }
                });
                if style::secondary_button(ui, "Close log", true).clicked() {
                    self.old_log = None;
                }
            }
            if style::secondary_button(ui, "Open logs folder", true).clicked() {
                if let Err(e) = platform::open_folder(&dir) {
                    self.notice = Some(e);
                }
            }
        });
        ui.add_space(2.0);
    }

    fn storage_card(&mut self, ui: &mut Ui) {
        let Some(Ok(r)) = &self.report else { return };
        style::card(ui, "Storage used by builds", |ui| {
            style::kv(ui, "Native libraries", style::human_size(r.usage.libraries));
            style::kv(ui, "Build intermediates", style::human_size(r.usage.intermediates));
            style::kv(ui, "Build logs", style::human_size(r.usage.logs));
            style::kv(ui, "Obsolete or superseded", style::human_size(r.usage.obsolete));
            style::kv(ui, "Whole cache", style::human_size(r.usage.total));
            ui.label(
                RichText::new("Nothing is deleted unless you tick items in Cleanup below and confirm.")
                    .size(12.0)
                    .color(MUTED),
            );
        });
        ui.add_space(2.0);
    }

    // ------------------------------------------------------------ cleanup

    fn clean_card(&mut self, ui: &mut Ui, home: &HomeScreen) {
        let job_busy = home.job_view().busy || home.game_running();
        let working = self.deleting.is_some();
        let mut ask_delete: Option<Vec<String>> = None;
        style::card(ui, "Cleanup", |ui| {
            ui.label(
                RichText::new(
                    "Removes only files the runtime can regenerate. The runtime lists what is safe and re-checks every \
                     item right before deleting it. Your ROMs, saves, backups, BIOS, recorded labels, IWRAM snapshots \
                     and settings are never listed and never touched.",
                )
                .size(12.5)
                .color(MUTED),
            );
            ui.label(
                RichText::new(
                    "Old libraries are not kept builds. The runtime already deletes older translation-revision folders by itself \
                     whenever the game starts or a build runs, and older label-set libraries of the same game when a build starts. \
                     Cleanup here only does that when you choose, and also offers leftovers and old logs.",
                )
                .size(12.5)
                .color(MUTED),
            );
            ui.add_space(4.0);
            let plan = match &self.clean {
                None => {
                    ui.label(RichText::new("Asking the runtime\u{2026}").color(MUTED));
                    return;
                }
                Some(Err(e)) => {
                    ui.colored_label(style::ERR, format!("Cleanup is unavailable: {e}"));
                    return;
                }
                Some(Ok(p)) => p.clone(),
            };
            let blocked = if job_busy {
                Some("a game or build started from this launcher is running".to_string())
            } else if !plan.active.is_empty() {
                Some(format!("the runtime sees activity: {}", plan.active.join("; ")))
            } else {
                None
            };
            if let Some(b) = &blocked {
                ui.horizontal(|ui| {
                    style::badge(ui, "disabled", Tone::Warn);
                    ui.label(RichText::new(format!("Cleanup is off while {b}.")).size(13.0));
                });
            }
            if plan.items.is_empty() {
                ui.label(RichText::new("Nothing to clean: no obsolete or superseded libraries, leftovers or old logs.").color(MUTED));
            }
            let groups = [
                ("obsolete_library", "Obsolete libraries", "older translation revision; this runtime cannot load them"),
                ("superseded_library", "Superseded libraries", "same game, older label set; play can never load them again"),
                ("intermediate", "Abandoned build intermediates", "compiler files left by an interrupted build"),
                ("orphan_meta", "Orphan build records", "records whose library is gone"),
                ("build_log", "Old build logs", ""),
            ];
            for (kind, title, hint) in groups {
                let items: Vec<_> = plan.items.iter().filter(|i| i.kind == kind).collect();
                if items.is_empty() {
                    continue;
                }
                ui.add_space(4.0);
                let sum: u64 = items.iter().map(|i| i.total).sum();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{title} ({})", items.len())).strong());
                    ui.label(RichText::new(style::human_size(sum)).size(12.5).color(MUTED));
                    let hint = if kind == "build_log" {
                        format!("older than the newest {} saved logs", plan.keep_logs)
                    } else {
                        hint.to_string()
                    };
                    ui.label(RichText::new(hint).size(12.0).color(MUTED));
                });
                for it in items {
                    ui.horizontal(|ui| {
                        let mut on = self.ticked.contains(&it.id);
                        let enabled = blocked.is_none() && !working;
                        if ui.add_enabled(enabled, egui::Checkbox::without_text(&mut on)).changed() {
                            if on {
                                self.ticked.insert(it.id.clone());
                            } else {
                                self.ticked.remove(&it.id);
                            }
                            self.confirming = false;
                        }
                        ui.label(RichText::new(&it.rel).monospace().size(11.5));
                        ui.label(RichText::new(style::human_size(it.total)).size(12.0).color(MUTED));
                    });
                }
            }
            let chosen: Vec<&crate::runtime::CleanItem> = plan.items.iter().filter(|i| self.ticked.contains(&i.id)).collect();
            let bytes: u64 = chosen.iter().map(|i| i.total).sum();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if !chosen.is_empty() || !plan.items.is_empty() {
                    let all = blocked.is_none() && !working && !plan.items.is_empty();
                    if style::secondary_button(ui, "Tick all", all).clicked() {
                        self.ticked = plan.items.iter().map(|i| i.id.clone()).collect();
                        self.confirming = false;
                    }
                    if style::secondary_button(ui, "Untick all", !self.ticked.is_empty() && !working).clicked() {
                        self.ticked.clear();
                        self.confirming = false;
                    }
                }
                ui.label(
                    RichText::new(format!(
                        "{} ticked, {} would be reclaimed (of {} removable)",
                        chosen.len(),
                        style::human_size(bytes),
                        style::human_size(plan.reclaimable)
                    ))
                    .size(13.0),
                );
            });
            if self.confirming && !chosen.is_empty() && blocked.is_none() {
                ui.add_space(4.0);
                ui.colored_label(
                    style::ERR,
                    format!(
                        "Permanently delete {} files totalling {}? They are regenerated by the next build; this cannot be undone.",
                        chosen.len(),
                        style::human_size(bytes)
                    ),
                );
                ui.horizontal(|ui| {
                    if style::primary_button(ui, "Delete now", !working).clicked() {
                        ask_delete = Some(chosen.iter().map(|i| i.id.clone()).collect());
                    }
                    if style::secondary_button(ui, "Cancel", !working).clicked() {
                        self.confirming = false;
                    }
                });
            } else if style::secondary_button(ui, "Delete ticked\u{2026}", !chosen.is_empty() && blocked.is_none() && !working).clicked() {
                self.confirming = true;
            }
            if working {
                ui.label(RichText::new("Deleting and re-checking each item\u{2026}").color(MUTED));
            }
            if !plan.protected.is_empty() {
                egui::CollapsingHeader::new(RichText::new(format!("Kept by the runtime ({})", plan.protected.len())).size(13.0))
                    .id_salt("clean-protected")
                    .show(ui, |ui| {
                        for (rel, why) in &plan.protected {
                            ui.label(RichText::new(format!("{rel}  \u{2014}  {why}")).size(11.5).color(MUTED));
                        }
                    });
            }
            match &self.clean_result {
                None => {}
                Some(Err(e)) => {
                    ui.add_space(4.0);
                    ui.colored_label(style::ERR, format!("Cleanup failed: {e}"));
                }
                Some(Ok(r)) => {
                    ui.add_space(4.0);
                    if let Some(why) = &r.refused {
                        ui.colored_label(style::ERR, format!("Refused, nothing was deleted: {why}"));
                    } else {
                        let all_ok = r.failed.is_empty() && r.stale.is_empty() && r.not_attempted.is_empty();
                        let msg = format!("Deleted {} items, reclaimed {}.", r.deleted.len(), style::human_size(r.reclaimed));
                        if all_ok {
                            ui.label(RichText::new(msg).color(style::OK));
                        } else {
                            ui.colored_label(style::ERR, format!("{msg} Some items were not deleted:"));
                        }
                    }
                    for (id, e) in &r.failed {
                        ui.colored_label(style::ERR, format!("  failed: {} \u{2014} {e}", CleanResult::label(id)));
                    }
                    for id in &r.stale {
                        ui.label(RichText::new(format!("  skipped (changed or gone since the list was made): {}", CleanResult::label(id))).size(12.0).color(MUTED));
                    }
                    for id in &r.not_attempted {
                        ui.label(RichText::new(format!("  not attempted: {}", CleanResult::label(id))).size(12.0).color(MUTED));
                    }
                }
            }
        });
        ui.add_space(2.0);
        if let Some(ids) = ask_delete {
            let (tx, rx) = channel();
            let rt = home.runtime();
            let rom = home.rom_path().map(PathBuf::from);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(rt.clean_delete(rom.as_deref(), &ids));
                ctx.request_repaint();
            });
            self.deleting = Some(rx);
            self.clean_result = None;
        }
    }

    fn explain_card(&mut self, ui: &mut Ui) {
        style::card(ui, "Why libraries are not interchangeable", |ui| {
            ui.label(
                RichText::new(
                    "A library is named after four things, and play only loads the one whose name matches all of them: \
                     the ROM's SHA-256, the label set (recorded labels or game database) as a digest, the BIOS choice \
                     and the experimental EWRAM option. It also lives under a translation-revision folder, so a runtime \
                     with a different revision never loads it. The runtime executable version, the translation \
                     revision, the ROM identity and the label-set identity are four separate things. Recording more \
                     labels, installing a real BIOS or updating the runtime therefore makes the old library \
                     superseded or obsolete and the next build creates a new one.",
                )
                .size(12.5)
                .color(MUTED),
            );
        });
    }
}

fn is_problem(l: &str) -> bool {
    let low = l.to_lowercase();
    low.contains("error") || low.contains("warning") || low.contains("failed") || low.contains("degraded")
}

fn line_color(l: &str) -> egui::Color32 {
    let low = l.to_lowercase();
    if low.contains("error") || low.contains("failed") {
        style::ERR
    } else if low.contains("warning") || low.contains("degraded") {
        style::WARN
    } else {
        MUTED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_text(Duration::from_millis(1500)), "1.5 s");
        assert_eq!(duration_text(Duration::from_millis(72_071)), "1 min 12 s");
        assert_eq!(duration_text(Duration::from_secs(3723)), "1 h 02 min 03 s");
    }

    #[test]
    fn problem_lines_are_found_case_insensitively() {
        assert!(is_problem("cc: Error: boom"));
        assert!(is_problem("WARNING: x"));
        assert!(!is_problem("forging native code"));
    }
}

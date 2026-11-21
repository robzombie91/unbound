//! Home: pick a ROM, see whether its native library is ready, build it,
//! play it. All facts come from `recomp doctor`; all work is done by child
//! `recomp` processes (see `runtime`).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui::{self, RichText, Ui};

use crate::runtime::{Doctor, Event, Job, JobKind, Runtime};
use crate::style::{self, Tone, MUTED};
use crate::{platform, runtime};

const MAX_RECENTS: usize = 8;
const LOG_LINES: usize = 400;

/// Images the launcher recognises by SHA-256. Unknown images still run:
/// this is a courtesy label, not a gate.
const KNOWN: &[(&str, &str)] = &[(
    "7aa25bbf568f7cfcf6ee1cf2e9e6ff637350b3d0705c2375cabb6baa7d9739f7",
    "Pok\u{e9}mon Unbound",
)];

pub fn known_title(sha256: &str) -> Option<&'static str> {
    KNOWN.iter().find(|(h, _)| *h == sha256).map(|(_, n)| *n)
}

pub enum Phase {
    Idle,
    /// A build or a play session's first-launch build, with real progress.
    Building { frac: f32, label: String },
    /// The game window is up.
    Playing,
}

pub enum Outcome {
    Built { blocks: u64, reused: bool },
    Failed(String),
    Cancelled,
    GameClosed,
}

/// What other pages may see of the shared build/play job.
pub struct JobView<'a> {
    pub busy: bool,
    pub kind: Option<JobKind>,
    pub phase: &'a Phase,
    pub outcome: Option<&'a Outcome>,
    pub log: &'a VecDeque<String>,
    pub elapsed: Option<std::time::Duration>,
    /// True while the job is alive (elapsed is counting).
    pub running: bool,
}

pub struct HomeScreen {
    rt: Arc<Runtime>,
    rom: Option<PathBuf>,
    recents: Vec<PathBuf>,
    /// `None` = a check is running or has not started.
    doctor: Option<Result<Doctor, String>>,
    doctor_rx: Option<Receiver<Result<Doctor, String>>>,
    job: Option<Job>,
    phase: Phase,
    outcome: Option<Outcome>,
    log: VecDeque<String>,
    started: Option<std::time::Instant>,
    cancelled: bool,
    /// Wall time of the last finished job.
    last_elapsed: Option<std::time::Duration>,
    /// Where the last build's log was saved (or why it was not).
    pub last_log: Option<Result<PathBuf, String>>,
    show_log: bool,
    notice: Option<String>,
    version_warning: Option<String>,
    ctx: Option<egui::Context>,
}

impl HomeScreen {
    pub fn new(rt: Runtime) -> Self {
        let recents = load_recents();
        let rom = recents.iter().find(|p| p.is_file()).cloned();
        let mut s = Self {
            rt: Arc::new(rt),
            rom,
            recents,
            doctor: None,
            doctor_rx: None,
            job: None,
            phase: Phase::Idle,
            outcome: None,
            log: VecDeque::new(),
            started: None,
            cancelled: false,
            last_elapsed: None,
            last_log: None,
            show_log: false,
            notice: None,
            version_warning: version_warning(),
            ctx: None,
        };
        s.refresh();
        s
    }

    /// Ask the runtime again (off the UI thread: it opens and loads the
    /// cached library to prove it is compatible).
    fn refresh(&mut self) {
        let (tx, rx) = channel();
        let rt = self.rt.clone();
        let rom = self.rom.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(rt.doctor(rom.as_deref()));
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        self.doctor_rx = Some(rx);
    }

    fn select(&mut self, path: PathBuf) {
        self.recents.retain(|p| *p != path);
        self.recents.insert(0, path.clone());
        self.recents.truncate(MAX_RECENTS);
        save_recents(&self.recents);
        self.rom = Some(path);
        self.outcome = None;
        self.log.clear();
        self.doctor = None;
        self.refresh();
    }

    /// The ROM and its save file, as resolved by the runtime's `doctor`.
    pub fn save_target(&self) -> Option<(PathBuf, PathBuf)> {
        let Some(Ok(d)) = &self.doctor else { return None };
        let r = d.rom.as_ref().filter(|r| r.exists && r.valid)?;
        Some((r.path.clone(), r.save_path.clone()?))
    }

    /// A game session started from this launcher is alive.
    pub fn game_running(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.kind == JobKind::Play)
    }

    pub fn runtime(&self) -> Arc<Runtime> {
        self.rt.clone()
    }

    pub fn rom_path(&self) -> Option<&Path> {
        self.rom.as_deref()
    }

    pub fn doctor_ok(&self) -> Option<&Doctor> {
        match &self.doctor {
            Some(Ok(d)) => Some(d),
            _ => None,
        }
    }

    /// Stop the running job and everything it started.
    pub fn cancel_job(&mut self) {
        if let Some(j) = self.job.as_mut() {
            self.cancelled = true;
            j.cancel();
        }
    }

    /// Read-only view of the running or last job for other pages.
    pub fn job_view(&self) -> JobView<'_> {
        JobView {
            busy: self.job.is_some(),
            kind: self.job.as_ref().map(|j| j.kind),
            phase: &self.phase,
            outcome: self.outcome.as_ref(),
            log: &self.log,
            elapsed: self.started.map(|t| t.elapsed()).or(self.last_elapsed),
            running: self.started.is_some(),
        }
    }

    /// Keep the build's output: `<cache>/build-logs/<rom sha8>.<stamp>.<result>.log`.
    fn save_build_log(&mut self, kind: JobKind) {
        let Some(d) = self.doctor_ok() else { return };
        let sha8 = d.rom.as_ref().map(|r| r.sha256.chars().take(8).collect::<String>()).unwrap_or_else(|| "unknown".into());
        let dir = d.cache_dir.join("build-logs");
        let result = match &self.outcome {
            Some(Outcome::Built { .. }) => "ok",
            Some(Outcome::Cancelled) => "cancelled",
            _ => "failed",
        };
        let now = crate::savestore::unix_now();
        let stamp = crate::savestore::local_stamp(now);
        let elapsed = self.started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        let mut text = format!(
            "# build log\n# job: {}\n# rom: {}\n# result: {result}\n# finished: {}\n# elapsed: {elapsed:.1} s\n\n",
            match kind {
                JobKind::Build { rebuild: true } => "rebuild",
                JobKind::Build { .. } => "build",
                JobKind::Play => "play",
            },
            self.rom.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            crate::savestore::pretty_stamp(&stamp),
        );
        for l in &self.log {
            text.push_str(l);
            text.push('\n');
        }
        let path = dir.join(format!("{sha8}.{stamp}.{result}.log"));
        self.last_log = Some(
            std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::write(&path, text))
                .map(|_| path)
                .map_err(|e| format!("could not save the build log: {e}")),
        );
    }

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn start(&mut self, kind: JobKind) {
        let Some(rom) = self.rom.clone() else { return };
        let ctx = self.ctx.clone();
        let wake: Option<Arc<dyn Fn() + Send + Sync>> =
            ctx.map(|c| Arc::new(move || c.request_repaint()) as Arc<dyn Fn() + Send + Sync>);
        match self.rt.spawn(kind, &rom, wake) {
            Ok(job) => {
                self.job = Some(job);
                self.started = Some(std::time::Instant::now());
                self.cancelled = false;
                self.last_log = None;
                self.outcome = None;
                self.notice = None;
                self.log.clear();
                self.phase = Phase::Building { frac: 0.0, label: "starting\u{2026}".into() };
            }
            Err(e) => self.notice = Some(e),
        }
    }

    fn pump(&mut self) {
        if let Some(rx) = &self.doctor_rx {
            if let Ok(d) = rx.try_recv() {
                self.doctor = Some(d);
                self.doctor_rx = None;
            }
        }
        let Some(job) = self.job.as_mut() else { return };
        let kind = job.kind;
        let mut finished = false;
        for ev in job.poll() {
            match ev {
                Event::Progress(f, l) => self.phase = Phase::Building { frac: f, label: l },
                Event::Playing => self.phase = Phase::Playing,
                Event::Ready { blocks, reused } => {
                    self.outcome = Some(Outcome::Built { blocks, reused })
                }
                Event::Log(l) => {
                    if self.log.len() >= LOG_LINES {
                        self.log.pop_front();
                    }
                    self.log.push_back(l);
                }
                Event::Exited { success, code } => {
                    finished = true;
                    if self.cancelled {
                        self.outcome = Some(Outcome::Cancelled);
                    } else if !success {
                        let last = self
                            .log
                            .iter()
                            .rev()
                            .find(|l| l.starts_with("error:") || l.contains("DEGRADED"))
                            .or(self.log.back())
                            .cloned()
                            .unwrap_or_else(|| format!("exited with status {code:?}"));
                        self.outcome = Some(Outcome::Failed(last));
                        self.show_log = true;
                    } else if kind == JobKind::Play {
                        self.outcome = Some(Outcome::GameClosed);
                    }
                }
            }
        }
        if finished {
            self.last_elapsed = self.started.map(|t| t.elapsed());
            if kind != JobKind::Play {
                self.save_build_log(kind);
            }
            self.job = None;
            self.started = None;
            self.phase = Phase::Idle;
            self.refresh();
        }
    }

    /// Per-frame housekeeping, run whichever page is showing: collect job
    /// events and doctor answers so no page sees stale state.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        self.pump();
        // Poll while a check or job is in flight so results show without input.
        if self.doctor_rx.is_some() || self.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        // Drag and drop a ROM anywhere on the page.
        let dropped = ui.ctx().input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(p) = dropped {
            if !self.busy() {
                self.select(p);
            }
        }

        style::page_header(ui, "Home", "Choose a game, prepare its native library, and play.");

        // Cloned per frame so the cards may borrow `self` mutably.
        let doc_owned = match &self.doctor {
            Some(Ok(d)) => Some(d.clone()),
            _ => None,
        };
        let doc = doc_owned.as_ref();
        let rom_info = doc.and_then(|d| d.rom.clone());
        let native = doc.and_then(|d| d.native.clone());
        let compiler_ok = doc.is_some_and(|d| d.compiler.found);
        let rom_valid = rom_info.as_ref().is_some_and(|r| r.valid);
        let ready = doc.is_some_and(|d| d.native_ready());

        self.game_card(ui, rom_info.as_ref());
        self.library_card(ui, doc, native.as_ref(), compiler_ok);
        self.actions(ui, rom_valid, ready, compiler_ok);
        self.progress_card(ui);
        self.folders_card(ui, doc);
        self.recents_card(ui);

        if let Some(Err(e)) = &self.doctor {
            ui.colored_label(style::ERR, format!("Runtime check failed: {e}"));
        }
        if let Some(w) = &self.version_warning {
            ui.colored_label(style::WARN, w);
        }
        if let Some(n) = &self.notice {
            ui.colored_label(style::ERR, n);
        }
    }

    fn game_card(&mut self, ui: &mut Ui, rom: Option<&runtime::RomInfo>) {
        let mut pick = false;
        style::card(ui, "Game", |ui| {
            match (&self.rom, rom) {
                (None, _) => {
                    ui.label(RichText::new("No game selected").size(16.0));
                    ui.label(
                        RichText::new(
                            "Choose your own, already patched Pok\u{e9}mon Unbound .gba file \
                             (or drop it on this window). The file is only read, never changed.",
                        )
                        .color(MUTED),
                    );
                }
                (Some(path), info) => {
                    let title = info
                        .and_then(|r| known_title(&r.sha256))
                        .map(str::to_string)
                        .unwrap_or_else(|| stem(path));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(title).size(18.0).strong());
                        match info {
                            None => style::badge(ui, "checking\u{2026}", Tone::Neutral),
                            Some(r) if !r.exists => style::badge(ui, "file not found", Tone::Bad),
                            Some(r) if !r.valid => style::badge(ui, "not a GBA image", Tone::Bad),
                            Some(r) if known_title(&r.sha256).is_some() => {
                                style::badge(ui, "recognised image", Tone::Ok)
                            }
                            Some(_) => style::badge(ui, "valid GBA image, unrecognised", Tone::Warn),
                        }
                    });
                    style::kv(ui, "File", path.display().to_string());
                    if let Some(r) = info.filter(|r| r.exists) {
                        style::kv(ui, "Size", format!("{} ({} bytes)", style::human_size(r.size), r.size));
                        if !r.sha256.is_empty() {
                            style::kv(ui, "SHA-256", r.sha256.clone());
                        }
                        if !r.game_code.is_empty() {
                            style::kv(ui, "Header", format!("{} \u{b7} {}", r.header_title, r.game_code));
                        }
                        let save = match (r.save_exists, r.save_size) {
                            (true, Some(n)) => format!("found, {}", style::human_size(n)),
                            _ => "none yet (created on first save)".into(),
                        };
                        style::kv(ui, "Save file", save);
                    }
                }
            }
            ui.add_space(4.0);
            if style::secondary_button(ui, "Choose ROM\u{2026}", !self.busy()).clicked() {
                pick = true;
            }
        });
        if pick {
            if let Some(p) = platform::pick_rom() {
                self.select(p);
            }
        }
        ui.add_space(2.0);
    }

    fn library_card(
        &mut self,
        ui: &mut Ui,
        doc: Option<&Doctor>,
        native: Option<&runtime::NativeInfo>,
        compiler_ok: bool,
    ) {
        style::card(ui, "Native library", |ui| {
            let Some(d) = doc else {
                ui.label(RichText::new("Asking the runtime\u{2026}").color(MUTED));
                return;
            };
            ui.horizontal(|ui| match native {
                None => style::badge(ui, "choose a valid ROM", Tone::Neutral),
                Some(n) if n.present && n.compatible == Some(true) => {
                    style::badge(ui, "ready", Tone::Ok)
                }
                Some(n) if n.present => style::badge(ui, "incompatible, will rebuild", Tone::Warn),
                Some(_) => style::badge(ui, "not built yet", Tone::Warn),
            });
            style::kv(ui, "Translation", format!("revision {}", d.translation_rev));
            if let Some(n) = native {
                if let Some(b) = n.blocks {
                    style::kv(ui, "Native blocks", format!("{b}"));
                }
                let labels = match n.label_source.as_str() {
                    "gamedb" => format!("game database, {} entries", n.label_entries),
                    "files" => format!("recorded labels, {} entries", n.label_entries),
                    _ => "none (interpreter covers the rest)".to_string(),
                };
                style::kv(ui, "Code map", labels);
                if let Some(e) = &n.load_error {
                    ui.colored_label(style::WARN, e);
                }
            }
            ui.horizontal(|ui| {
                style::key(ui, "C compiler");
                if compiler_ok {
                    ui.label(RichText::new(&d.compiler.description).size(13.0));
                } else {
                    style::badge(ui, "missing", Tone::Bad);
                    ui.label(RichText::new("Install gcc or clang to build.").size(13.0).color(style::ERR));
                }
            });
            for w in &d.warnings {
                ui.colored_label(style::WARN, w);
            }
            for e in d.errors.iter().filter(|e| !e.starts_with("no C compiler")) {
                ui.colored_label(style::ERR, e);
            }
        });
        ui.add_space(2.0);
    }

    fn actions(&mut self, ui: &mut Ui, rom_valid: bool, ready: bool, compiler_ok: bool) {
        let idle = !self.busy();
        // Playing needs a library OR a compiler to make one; with neither,
        // the interpreter-only fallback would be 60x slower in debug
        // builds of the library, so we do not offer it silently.
        let can_play = idle && rom_valid && (ready || compiler_ok);
        let can_build = idle && rom_valid && compiler_ok;
        ui.horizontal(|ui| {
            let play_label = if ready { "Play" } else { "Build and play" };
            if style::primary_button(ui, play_label, can_play).clicked() {
                self.start(JobKind::Play);
            }
            let build_label = if ready { "Rebuild" } else { "Build" };
            if style::secondary_button(ui, build_label, can_build).clicked() {
                self.start(JobKind::Build { rebuild: ready });
            }
            if let Phase::Building { .. } = self.phase {
                if style::secondary_button(ui, "Cancel", true).clicked() {
                    self.cancel_job();
                }
            }
        });
        if !rom_valid && idle {
            ui.label(RichText::new("Choose a valid ROM to enable Play and Build.").size(12.0).color(MUTED));
        } else if rom_valid && !ready && !compiler_ok && idle {
            ui.label(
                RichText::new("No native library and no C compiler: install gcc or clang first.")
                    .size(12.0)
                    .color(style::ERR),
            );
        }
        ui.add_space(2.0);
    }

    fn progress_card(&mut self, ui: &mut Ui) {
        let has_log = !self.log.is_empty();
        if matches!(self.phase, Phase::Idle) && self.outcome.is_none() && !has_log {
            return;
        }
        style::card(ui, "Activity", |ui| {
            match &self.phase {
                Phase::Building { frac, label } => {
                    let kind = match self.job.as_ref().map(|j| j.kind) {
                        Some(JobKind::Play) => "Preparing to play",
                        _ => "Building native library",
                    };
                    ui.label(RichText::new(kind).strong());
                    style::progress(ui, *frac, &format!("{:.0}%  {label}", frac * 100.0));
                }
                Phase::Playing => {
                    ui.horizontal(|ui| {
                        style::badge(ui, "playing", Tone::Ok);
                        ui.label(RichText::new("The game is running in its own window.").color(MUTED));
                    });
                }
                Phase::Idle => {}
            }
            match &self.outcome {
                Some(Outcome::Built { blocks, reused }) => {
                    let what = if *reused { "Library already up to date" } else { "Library built" };
                    ui.horizontal(|ui| {
                        style::badge(ui, what, Tone::Ok);
                        ui.label(format!("{blocks} native blocks"));
                    });
                }
                Some(Outcome::Failed(msg)) => {
                    style::badge(ui, "failed", Tone::Bad);
                    ui.colored_label(style::ERR, msg);
                }
                Some(Outcome::Cancelled) => {
                    style::badge(ui, "cancelled", Tone::Warn);
                    ui.label(RichText::new("The existing library, if any, was left untouched.").size(12.0).color(MUTED));
                }
                Some(Outcome::GameClosed) => {
                    style::badge(ui, "game closed", Tone::Neutral);
                }
                None => {}
            }
            if has_log {
                ui.checkbox(&mut self.show_log, "Show runtime output");
                if self.show_log {
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for l in &self.log {
                                ui.label(RichText::new(l).monospace().size(11.5).color(MUTED));
                            }
                        });
                }
            }
        });
        ui.add_space(2.0);
    }

    fn folders_card(&mut self, ui: &mut Ui, doc: Option<&Doctor>) {
        style::card(ui, "Folders", |ui| {
            let game = self.rom.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
            let config = doc.map(|d| d.config_dir.clone());
            let cache = doc.map(|d| d.cache_dir.clone());
            let mut err = None;
            ui.horizontal(|ui| {
                for (label, dir) in [("Game folder", game), ("Config folder", config), ("Cache folder", cache)] {
                    if style::secondary_button(ui, label, dir.is_some()).clicked() {
                        if let Some(d) = dir {
                            if let Err(e) = platform::open_folder(&d) {
                                err = Some(e);
                            }
                        }
                    }
                }
            });
            if let Some(e) = err {
                self.notice = Some(e);
            }
            if let Some(d) = doc {
                ui.label(
                    RichText::new(format!(
                        "{} \u{b7} {}",
                        if d.portable { "portable mode" } else { "standard XDG locations" },
                        d.config_dir.display()
                    ))
                    .size(11.5)
                    .color(MUTED),
                );
            }
        });
        ui.add_space(2.0);
    }

    fn recents_card(&mut self, ui: &mut Ui) {
        if self.recents.is_empty() {
            return;
        }
        let mut chosen: Option<PathBuf> = None;
        let mut forget: Option<PathBuf> = None;
        let busy = self.busy();
        style::card(ui, "Recent games", |ui| {
            for p in &self.recents {
                ui.horizontal(|ui| {
                    let exists = p.is_file();
                    let name = RichText::new(stem(p)).size(14.0).color(if exists { style::TEXT } else { MUTED });
                    if ui.add_enabled(exists && !busy, egui::Button::new(name).frame(false)).clicked() {
                        chosen = Some(p.clone());
                    }
                    ui.label(RichText::new(p.display().to_string()).size(11.5).color(MUTED));
                    if !exists {
                        style::badge(ui, "missing", Tone::Bad);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("Forget").size(12.0).color(MUTED)).frame(false)).on_hover_text("Remove from this list (the file is not touched)").clicked() {
                            forget = Some(p.clone());
                        }
                    });
                });
            }
        });
        if let Some(p) = chosen {
            self.select(p);
        }
        if let Some(p) = forget {
            self.recents.retain(|q| *q != p);
            save_recents(&self.recents);
        }
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn version_warning() -> Option<String> {
    let ours = env!("CARGO_PKG_VERSION");
    match platform::recomp_version() {
        Some(v) if v == ours => None,
        Some(v) => Some(format!("recomp binary is version {v}, launcher is {ours}: rebuild both from the same source")),
        None => Some("could not read the recomp binary's version: is it built next to the launcher?".into()),
    }
}

fn recents_file() -> Option<PathBuf> {
    platform::config_dir().map(|d| d.join("recents.txt"))
}

fn parse_recents(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .take(MAX_RECENTS)
        .collect()
}

fn load_recents() -> Vec<PathBuf> {
    recents_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| parse_recents(&t))
        .unwrap_or_default()
}

fn save_recents(recents: &[PathBuf]) {
    if let Some(f) = recents_file() {
        let text: String = recents.iter().map(|p| format!("{}\n", p.display())).collect();
        let _ = std::fs::write(f, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_hash_is_recognised() {
        assert_eq!(
            known_title("7aa25bbf568f7cfcf6ee1cf2e9e6ff637350b3d0705c2375cabb6baa7d9739f7"),
            Some("Pok\u{e9}mon Unbound")
        );
        assert_eq!(known_title("00"), None);
    }

    #[test]
    fn recents_round_trip_and_cap() {
        let text: String = (0..20).map(|i| format!("/r/{i}.gba\n")).collect::<String>() + "\n  \n";
        let r = parse_recents(&text);
        assert_eq!(r.len(), MAX_RECENTS);
        assert_eq!(r[0], PathBuf::from("/r/0.gba"));
    }
}

//! The launcher's only door to the recompilation runtime.
//!
//! Everything the launcher knows about ROM validity, cache keys, paths and
//! compilers comes from `recomp doctor --json`; builds and play sessions
//! are child `recomp` processes speaking the `STATUS` line protocol on
//! stdout. Nothing here re-derives cache keys or path layouts.

use std::ffi::OsString;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use serde_json::Value;

// ---------------------------------------------------------------- doctor

#[derive(Debug, Clone, PartialEq)]
pub struct CompilerInfo {
    pub found: bool,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RomInfo {
    pub path: PathBuf,
    pub exists: bool,
    pub valid: bool,
    pub size: u64,
    pub sha256: String,
    pub header_title: String,
    pub game_code: String,
    pub save_path: Option<PathBuf>,
    pub save_exists: bool,
    pub save_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NativeInfo {
    pub library: PathBuf,
    pub present: bool,
    /// `None` when there is no library to test.
    pub compatible: Option<bool>,
    pub blocks: Option<u64>,
    pub load_error: Option<String>,
    pub label_source: String,
    pub label_entries: u64,
    pub recorded_labels_present: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Doctor {
    pub version: String,
    pub translation_rev: u32,
    pub compiler: CompilerInfo,
    pub config_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub portable: bool,
    pub rom: Option<RomInfo>,
    pub native: Option<NativeInfo>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(s).collect())
        .unwrap_or_default()
}

impl Doctor {
    pub fn parse(text: &str) -> Result<Doctor, String> {
        let v: Value =
            serde_json::from_str(text).map_err(|e| format!("unreadable doctor output: {e}"))?;
        if v["schema"].as_u64() != Some(1) {
            return Err("this launcher does not understand that recomp's doctor output \
(schema mismatch): rebuild both from the same source"
                .into());
        }
        let rom = v["rom"].is_object().then(|| {
            let r = &v["rom"];
            RomInfo {
                path: PathBuf::from(s(&r["path"])),
                exists: r["exists"].as_bool().unwrap_or(false),
                valid: r["valid"].as_bool().unwrap_or(false),
                size: r["size"].as_u64().unwrap_or(0),
                sha256: s(&r["sha256"]),
                header_title: s(&r["header_title"]),
                game_code: s(&r["game_code"]),
                save_path: r["save_path"].as_str().map(PathBuf::from),
                save_exists: r["save_exists"].as_bool().unwrap_or(false),
                save_size: r["save_size"].as_u64(),
            }
        });
        let native = v["native"].is_object().then(|| {
            let n = &v["native"];
            NativeInfo {
                library: PathBuf::from(s(&n["library"])),
                present: n["present"].as_bool().unwrap_or(false),
                compatible: n["compatible"].as_bool(),
                blocks: n["blocks"].as_u64(),
                load_error: n["load_error"].as_str().map(str::to_string),
                label_source: s(&n["label_source"]),
                label_entries: n["label_entries"].as_u64().unwrap_or(0),
                recorded_labels_present: n["recorded_labels_present"].as_bool().unwrap_or(false),
            }
        });
        Ok(Doctor {
            version: s(&v["recomp_version"]),
            translation_rev: v["translation_rev"].as_u64().unwrap_or(0) as u32,
            compiler: CompilerInfo {
                found: v["compiler"]["found"].as_bool().unwrap_or(false),
                description: s(&v["compiler"]["description"]),
            },
            config_dir: PathBuf::from(s(&v["paths"]["config"])),
            cache_dir: PathBuf::from(s(&v["paths"]["cache"])),
            portable: v["portable"].as_bool().unwrap_or(false),
            rom,
            native,
            errors: strings(&v["errors"]),
            warnings: strings(&v["warnings"]),
        })
    }

    /// True when a cached library exists and loads in this runtime.
    pub fn native_ready(&self) -> bool {
        self.native
            .as_ref()
            .is_some_and(|n| n.present && n.compatible == Some(true))
    }
}

// ---------------------------------------------------------------- builds

/// Facts the runtime recorded when it built a library. Every field is
/// optional: absent means "never recorded", and the UI says exactly that.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuildMeta {
    pub runtime_version: Option<String>,
    pub started_unix: Option<u64>,
    pub duration_ms: Option<u64>,
    pub blocks: Option<u64>,
    pub instructions: Option<u64>,
    pub units: Option<u64>,
    pub compiler: Option<String>,
    pub label_source: Option<String>,
    pub label_entries: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuildEntry {
    pub path: PathBuf,
    pub file: String,
    pub rev: u32,
    pub sha256: String,
    pub ewram: bool,
    pub bios8: Option<String>,
    pub label_kind: String,
    pub label_digest: Option<String>,
    pub size: u64,
    pub mtime: Option<u64>,
    pub for_selected_rom: bool,
    pub selected: bool,
    /// `selected`, `available`, `superseded` or `obsolete`.
    pub status: String,
    /// `None` = not checked.
    pub compatible: Option<bool>,
    pub blocks: Option<u64>,
    pub load_error: Option<String>,
    /// `None` = nothing was ever recorded for this build.
    pub meta: Option<BuildMeta>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Intermediate {
    pub path: PathBuf,
    pub file: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Usage {
    pub total: u64,
    pub libraries: u64,
    pub intermediates: u64,
    pub logs: u64,
    pub obsolete: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuildsReport {
    pub runtime_version: String,
    pub translation_rev: u32,
    pub cache: PathBuf,
    pub logs_dir: PathBuf,
    pub rom_sha256: Option<String>,
    pub builds: Vec<BuildEntry>,
    pub intermediates: Vec<Intermediate>,
    pub usage: Usage,
    pub warnings: Vec<String>,
}

fn opt_s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

impl BuildsReport {
    pub fn parse(text: &str) -> Result<BuildsReport, String> {
        let v: Value =
            serde_json::from_str(text).map_err(|e| format!("unreadable builds output: {e}"))?;
        if v["schema"].as_u64() != Some(1) {
            return Err("this launcher does not understand that recomp's builds output \
(schema mismatch): rebuild both from the same source"
                .into());
        }
        let builds = v["builds"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|b| BuildEntry {
                        path: PathBuf::from(s(&b["path"])),
                        file: s(&b["file"]),
                        rev: b["rev"].as_u64().unwrap_or(0) as u32,
                        sha256: s(&b["sha256"]),
                        ewram: b["ewram"].as_bool().unwrap_or(false),
                        bios8: opt_s(&b["bios8"]),
                        label_kind: s(&b["label_kind"]),
                        label_digest: opt_s(&b["label_digest"]),
                        size: b["size"].as_u64().unwrap_or(0),
                        mtime: b["mtime"].as_u64(),
                        for_selected_rom: b["for_selected_rom"].as_bool().unwrap_or(false),
                        selected: b["selected"].as_bool().unwrap_or(false),
                        status: s(&b["status"]),
                        compatible: b["compatible"].as_bool(),
                        blocks: b["blocks"].as_u64(),
                        load_error: opt_s(&b["load_error"]),
                        meta: b["meta"].is_object().then(|| {
                            let m = &b["meta"];
                            BuildMeta {
                                runtime_version: opt_s(&m["runtime_version"]),
                                started_unix: m["started_unix"].as_u64(),
                                duration_ms: m["duration_ms"].as_u64(),
                                blocks: m["blocks"].as_u64(),
                                instructions: m["instructions"].as_u64(),
                                units: m["units"].as_u64(),
                                compiler: opt_s(&m["compiler"]),
                                label_source: opt_s(&m["label_source"]),
                                label_entries: m["label_entries"].as_u64(),
                            }
                        }),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let intermediates = v["intermediates"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|i| Intermediate {
                        path: PathBuf::from(s(&i["path"])),
                        file: s(&i["file"]),
                        size: i["size"].as_u64().unwrap_or(0),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let u = &v["usage"];
        Ok(BuildsReport {
            runtime_version: s(&v["recomp_version"]),
            translation_rev: v["translation_rev"].as_u64().unwrap_or(0) as u32,
            cache: PathBuf::from(s(&v["cache"])),
            logs_dir: PathBuf::from(s(&v["logs_dir"])),
            rom_sha256: opt_s(&v["rom_sha256"]),
            builds,
            intermediates,
            usage: Usage {
                total: u["total"].as_u64().unwrap_or(0),
                libraries: u["libraries"].as_u64().unwrap_or(0),
                intermediates: u["intermediates"].as_u64().unwrap_or(0),
                logs: u["logs"].as_u64().unwrap_or(0),
                obsolete: u["obsolete"].as_u64().unwrap_or(0),
            },
            warnings: strings(&v["warnings"]),
        })
    }
}

// ---------------------------------------------------------------- cleanup

/// One removable item, exactly as `recomp cache-clean --json` listed it.
/// The id is opaque: it is passed back unchanged to confirm deletion.
#[derive(Debug, Clone, PartialEq)]
pub struct CleanItem {
    pub id: String,
    pub kind: String,
    pub rel: String,
    pub size: u64,
    /// Library plus its build record.
    pub total: u64,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CleanPlan {
    pub cache: PathBuf,
    pub keep_logs: u64,
    /// Why cleanup must not run now (a game or build is active). Empty
    /// means the runtime found nothing running.
    pub active: Vec<String>,
    pub items: Vec<CleanItem>,
    /// Files the runtime keeps, with its reason.
    pub protected: Vec<(String, String)>,
    pub reclaimable: u64,
    pub warnings: Vec<String>,
}

impl CleanPlan {
    pub fn parse(text: &str) -> Result<CleanPlan, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("unreadable cache-clean output: {e}"))?;
        if v["schema"].as_u64() != Some(1) || v["action"].as_str() != Some("list") {
            return Err("this launcher does not understand that recomp's cache-clean output (schema mismatch)".into());
        }
        let items = v["candidates"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|c| CleanItem {
                        id: s(&c["id"]),
                        kind: s(&c["kind"]),
                        rel: s(&c["rel"]),
                        size: c["size"].as_u64().unwrap_or(0),
                        total: c["total"].as_u64().unwrap_or(0),
                        note: s(&c["note"]),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let protected = v["protected"]
            .as_array()
            .map(|a| a.iter().map(|p| (s(&p["rel"]), s(&p["reason"]))).collect())
            .unwrap_or_default();
        Ok(CleanPlan {
            cache: PathBuf::from(s(&v["cache"])),
            keep_logs: v["keep_logs"].as_u64().unwrap_or(0),
            active: strings(&v["active"]),
            items,
            protected,
            reclaimable: v["reclaimable"].as_u64().unwrap_or(0),
            warnings: strings(&v["warnings"]),
        })
    }
}

/// What a confirmed deletion actually did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CleanResult {
    pub refused: Option<String>,
    pub reclaimed: u64,
    pub deleted: Vec<(String, u64)>,
    pub failed: Vec<(String, String)>,
    pub stale: Vec<String>,
    pub not_attempted: Vec<String>,
}

impl CleanResult {
    pub fn parse(text: &str) -> Result<CleanResult, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("unreadable cache-clean output: {e}"))?;
        if v["schema"].as_u64() != Some(1) || v["action"].as_str() != Some("delete") {
            return Err("this launcher does not understand that recomp's cache-clean output (schema mismatch)".into());
        }
        let arr = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        Ok(CleanResult {
            refused: opt_s(&v["refused"]),
            reclaimed: v["reclaimed"].as_u64().unwrap_or(0),
            deleted: arr("deleted").iter().map(|d| (s(&d["id"]), d["size"].as_u64().unwrap_or(0))).collect(),
            failed: arr("failed").iter().map(|d| (s(&d["id"]), s(&d["error"]))).collect(),
            stale: strings(&v["stale"]),
            not_attempted: strings(&v["not_attempted"]),
        })
    }

    /// Friendly name of an item id (`kind|rel|...`).
    pub fn label(id: &str) -> &str {
        id.split('|').nth(1).unwrap_or(id)
    }
}

// ---------------------------------------------------------------- jobs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// `recomp prepare`: build or reuse the library, then stop.
    Build { rebuild: bool },
    /// `recomp play`: builds first when needed, then runs the game.
    Play,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Real build progress as reported by the runtime (0..=1) and its phase.
    Progress(f32, String),
    Ready { blocks: u64, reused: bool },
    Playing,
    Log(String),
    Exited { success: bool, code: Option<i32> },
}

/// One `STATUS ...` line (without the prefix) to an event.
pub fn parse_status(rest: &str) -> Option<Event> {
    let rest = rest.trim();
    if rest == "playing" {
        return Some(Event::Playing);
    }
    if let Some(r) = rest.strip_prefix("building ") {
        let r = r.trim();
        let (pct, label) = r.split_once(' ').unwrap_or((r, ""));
        let p: f32 = pct.parse().ok()?;
        return Some(Event::Progress((p / 100.0).clamp(0.0, 1.0), label.trim().to_string()));
    }
    if let Some(r) = rest.strip_prefix("ready ") {
        let mut it = r.split_whitespace();
        let blocks = it.next()?.parse().ok()?;
        let reused = it.next() == Some("reused");
        return Some(Event::Ready { blocks, reused });
    }
    None
}

pub struct Job {
    pub kind: JobKind,
    child: Child,
    rx: Receiver<Event>,
    readers: Arc<AtomicUsize>,
    exited: bool,
}

fn pump<R: std::io::Read + Send + 'static>(
    r: R,
    tx: Sender<Event>,
    live: Arc<AtomicUsize>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    parse: bool,
) {
    live.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(r).lines().map_while(Result::ok) {
            let ev = match (parse, line.strip_prefix("STATUS ")) {
                (true, Some(rest)) => parse_status(rest).unwrap_or(Event::Log(line)),
                _ => Event::Log(line),
            };
            if tx.send(ev).is_err() {
                break;
            }
            if let Some(w) = &wake {
                w();
            }
        }
        live.fetch_sub(1, Ordering::SeqCst);
    });
}

impl Job {
    /// Collect new events. After the child has exited and both pipes are
    /// drained, one final `Exited` is delivered.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out: Vec<Event> = self.rx.try_iter().collect();
        if !self.exited {
            if let Ok(Some(status)) = self.child.try_wait() {
                if self.readers.load(Ordering::SeqCst) == 0 {
                    out.extend(self.rx.try_iter());
                    self.exited = true;
                    out.push(Event::Exited { success: status.success(), code: status.code() });
                }
            }
        }
        out
    }

    /// Stop the child and everything it started (the user's Cancel).
    pub fn cancel(&mut self) {
        #[cfg(unix)]
        {
            // SAFETY: plain signal to our own child's process group.
            unsafe {
                libc::killpg(self.child.id() as libc::pid_t, libc::SIGTERM);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if !self.exited {
            self.cancel();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

// ---------------------------------------------------------------- runtime

pub struct Runtime {
    bin: PathBuf,
    gamedb: Option<PathBuf>,
}

impl Runtime {
    pub fn new(bin: PathBuf, gamedb: Option<PathBuf>) -> Self {
        Self { bin, gamedb }
    }

    /// The same flags go to doctor, prepare and play, so all three agree
    /// on the cache key.
    fn common(&self) -> Vec<OsString> {
        let mut v = Vec::new();
        if let Some(db) = &self.gamedb {
            v.push("--gamedb".into());
            v.push(db.into());
        }
        v
    }

    pub fn doctor(&self, rom: Option<&Path>) -> Result<Doctor, String> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("doctor").arg("--json").args(self.common());
        if let Some(r) = rom {
            cmd.arg(r);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {}: {e}", self.bin.display()))?;
        if !out.status.success() {
            return Err(format!(
                "{} doctor failed: {}",
                self.bin.display(),
                String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("no message")
            ));
        }
        Doctor::parse(&String::from_utf8_lossy(&out.stdout))
    }

    /// Every cached library and its facts, from `recomp builds --json`.
    pub fn builds(&self, rom: Option<&Path>) -> Result<BuildsReport, String> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("builds").arg("--json").args(self.common());
        if let Some(r) = rom {
            cmd.arg(r);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {}: {e}", self.bin.display()))?;
        if !out.status.success() {
            return Err(format!(
                "{} builds failed: {}",
                self.bin.display(),
                String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("no message")
            ));
        }
        BuildsReport::parse(&String::from_utf8_lossy(&out.stdout))
    }

    /// What `recomp cache-clean` says is safe to remove (read-only).
    pub fn clean_list(&self, rom: Option<&Path>) -> Result<CleanPlan, String> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("cache-clean").arg("--json").args(self.common());
        if let Some(r) = rom {
            cmd.arg(r);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {}: {e}", self.bin.display()))?;
        if !out.status.success() {
            return Err(format!(
                "{} cache-clean failed: {}",
                self.bin.display(),
                String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("no message")
            ));
        }
        CleanPlan::parse(&String::from_utf8_lossy(&out.stdout))
    }

    /// Ask the runtime to delete exactly these confirmed ids. The runtime
    /// re-scans and re-validates each one; the answer says what happened.
    /// A non-zero exit still carries a JSON report (refused or partial).
    pub fn clean_delete(&self, rom: Option<&Path>, ids: &[String]) -> Result<CleanResult, String> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("cache-clean").arg("--delete").arg("--json").args(self.common());
        for id in ids {
            cmd.arg("--id").arg(id);
        }
        if let Some(r) = rom {
            cmd.arg(r);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {}: {e}", self.bin.display()))?;
        CleanResult::parse(&String::from_utf8_lossy(&out.stdout)).map_err(|e| {
            format!("{e}; {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("no message"))
        })
    }

    pub fn spawn(
        &self,
        kind: JobKind,
        rom: &Path,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Job, String> {
        let mut cmd = Command::new(&self.bin);
        match kind {
            JobKind::Build { rebuild } => {
                cmd.arg("prepare").arg("--status");
                if rebuild {
                    cmd.arg("--rebuild");
                }
            }
            JobKind::Play => {
                cmd.arg("play").arg("--status");
                // Unbound reads its clock chip; this ROM has no Seiko
                // signature, so the runtime must be told to attach it.
                if std::env::var_os("RECOMP_RTC_FORCE").is_none() {
                    cmd.env("RECOMP_RTC_FORCE", "1");
                }
            }
        }
        cmd.args(self.common()).arg(rom);
        // Own process group: cancelling stops recomp AND the compilers it
        // started, not just the parent.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to start {}: {e}", self.bin.display()))?;
        let (tx, rx) = channel();
        let readers = Arc::new(AtomicUsize::new(0));
        if let Some(o) = child.stdout.take() {
            pump(o, tx.clone(), readers.clone(), wake.clone(), true);
        }
        if let Some(e) = child.stderr.take() {
            pump(e, tx, readers.clone(), wake, false);
        }
        Ok(Job { kind, child, rx, readers, exited: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCTOR: &str = r#"{"schema":1,"recomp_version":"0.2.0","translation_rev":8,
"lib_ext":"so","compiler":{"kind":"system","found":true,"description":"system compiler (/usr/bin/cc)"},
"bios":{"path":null,"used":false},
"paths":{"config":"/c/gba-recomp","cache":"/k/gba-recomp","cache_rev":"/k/gba-recomp/t8","labels":"/c/gba-recomp/labels"},
"portable":false,
"rom":{"path":"/r/U.gba","exists":true,"valid":true,"size":33554432,"sha256":"7aa2","header_title":"POKEMON FIRE","game_code":"BPRE","save_path":"/r/U.sav","save_exists":true,"save_size":131072},
"native":{"library":"/k/x.so","present":true,"size":54,"compatible":true,"blocks":165371,"load_error":null,"label_source":"files","label_entries":15439,"recorded_labels_path":"/c/l","recorded_labels_present":true},
"errors":[],"warnings":["w1"]}"#;

    #[test]
    fn parses_full_report() {
        let d = Doctor::parse(DOCTOR).unwrap();
        assert_eq!(d.translation_rev, 8);
        assert!(d.compiler.found && d.native_ready());
        assert_eq!(d.native.as_ref().unwrap().blocks, Some(165371));
        let r = d.rom.unwrap();
        assert!(r.valid && r.save_exists);
        assert_eq!(r.size, 33554432);
        assert_eq!(d.warnings, vec!["w1"]);
    }

    #[test]
    fn parses_report_without_rom_and_rejects_other_schema() {
        let d = Doctor::parse(
            r#"{"schema":1,"recomp_version":"x","translation_rev":8,"compiler":{"found":false,"description":"none"},
"paths":{"config":"a","cache":"b"},"portable":false,"rom":null,"native":null,"errors":["no cc"],"warnings":[]}"#,
        )
        .unwrap();
        assert!(d.rom.is_none() && d.native.is_none() && !d.compiler.found && !d.native_ready());
        assert_eq!(d.errors, vec!["no cc"]);
        assert!(Doctor::parse(r#"{"schema":2}"#).is_err());
        assert!(Doctor::parse("not json").is_err());
    }

    #[test]
    fn incompatible_library_is_not_ready() {
        let t = DOCTOR.replace("\"compatible\":true", "\"compatible\":false");
        assert!(!Doctor::parse(&t).unwrap().native_ready());
    }

    #[test]
    fn status_lines() {
        assert_eq!(parse_status("playing"), Some(Event::Playing));
        assert_eq!(
            parse_status("building 7 forging native code"),
            Some(Event::Progress(0.07, "forging native code".into()))
        );
        assert_eq!(parse_status("building 100"), Some(Event::Progress(1.0, String::new())));
        assert_eq!(
            parse_status("ready 165371 reused"),
            Some(Event::Ready { blocks: 165371, reused: true })
        );
        assert_eq!(
            parse_status("ready 5 built"),
            Some(Event::Ready { blocks: 5, reused: false })
        );
        assert_eq!(parse_status("building x"), None);
        assert_eq!(parse_status("whatever"), None);
    }

    #[cfg(unix)]
    #[test]
    fn job_streams_status_and_exit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gbal-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-recomp");
        std::fs::write(
            &fake,
            "#!/bin/sh\necho 'STATUS building 10 charting'\necho 'cc: boom' >&2\n\
             echo 'STATUS ready 42 built'\nexit 3\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let rt = Runtime::new(fake, None);
        let mut job = rt.spawn(JobKind::Build { rebuild: false }, Path::new("/x.gba"), None).unwrap();
        let mut evs = Vec::new();
        for _ in 0..200 {
            evs.extend(job.poll());
            if evs.iter().any(|e| matches!(e, Event::Exited { .. })) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(evs.contains(&Event::Progress(0.10, "charting".into())));
        assert!(evs.contains(&Event::Log("cc: boom".into())));
        assert!(evs.contains(&Event::Ready { blocks: 42, reused: false }));
        assert_eq!(evs.last(), Some(&Event::Exited { success: false, code: Some(3) }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_binary_is_an_error_not_a_panic() {
        let rt = Runtime::new(PathBuf::from("/nonexistent/recomp"), None);
        assert!(rt.doctor(None).is_err());
        assert!(rt.spawn(JobKind::Play, Path::new("/x.gba"), None).is_err());
    }

    const BUILDS: &str = r#"{"schema":1,"recomp_version":"0.2.0","translation_rev":8,"cache":"/k/gba-recomp","logs_dir":"/k/gba-recomp/build-logs",
"selected":"/k/gba-recomp/t8/AB-l60b27039.so","rom_sha256":"AB",
"builds":[
{"path":"/k/gba-recomp/t7/AB-l11111111.so","file":"AB-l11111111.so","rev":7,"current_rev":false,"sha256":"AB","ewram":false,"bios8":null,"label_kind":"files","label_digest":"11111111","size":4,"mtime":1700000000,"for_selected_rom":true,"selected":false,"status":"obsolete","compatible":false,"blocks":null,"load_error":"built by translation revision 7","meta":null},
{"path":"/k/gba-recomp/t8/AB-l60b27039.so","file":"AB-l60b27039.so","rev":8,"current_rev":true,"sha256":"AB","ewram":false,"bios8":null,"label_kind":"files","label_digest":"60b27039","size":54753688,"mtime":1795300653,"for_selected_rom":true,"selected":true,"status":"selected","compatible":true,"blocks":165371,"load_error":null,
 "meta":{"schema":1,"runtime_version":"0.2.0","started_unix":1795300581,"duration_ms":72071,"blocks":165371,"instructions":679328,"units":8,"compiler":"system compiler (/usr/bin/cc)","label_source":"files","label_entries":15439}}],
"intermediates":[{"path":"/k/gba-recomp/t8/x.building.0.c","file":"x.building.0.c","size":10,"mtime":1}],
"usage":{"total":54754117,"libraries":54753692,"intermediates":10,"logs":0,"obsolete":4},"warnings":[]}"#;

    #[test]
    fn parses_builds_report_and_keeps_unrecorded_as_none() {
        let r = BuildsReport::parse(BUILDS).unwrap();
        assert_eq!(r.translation_rev, 8);
        assert_eq!(r.builds.len(), 2);
        let old = &r.builds[0];
        assert_eq!((old.status.as_str(), old.compatible, old.meta.is_none()), ("obsolete", Some(false), true));
        let cur = &r.builds[1];
        assert!(cur.selected && cur.compatible == Some(true));
        let m = cur.meta.as_ref().unwrap();
        assert_eq!((m.duration_ms, m.instructions, m.units), (Some(72071), Some(679328), Some(8)));
        assert_eq!(r.intermediates.len(), 1);
        assert_eq!(r.usage.obsolete, 4);
        // a record with only some fields keeps the rest as None, never zero
        let partial = BUILDS.replace(r#""duration_ms":72071,"#, "");
        let m2 = BuildsReport::parse(&partial).unwrap().builds[1].meta.clone().unwrap();
        assert_eq!(m2.duration_ms, None);
        assert!(BuildsReport::parse(r#"{"schema":9}"#).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn cancel_stops_the_whole_process_group() {
        use std::os::unix::fs::PermissionsExt;
        // Use a fresh directory for each invocation: PID-only paths can collide
        // with leftovers from an earlier test process (PID reuse).
        let dir = std::env::temp_dir().join(format!(
            "gbal-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let pidfile = dir.join("grandchild.pid");
        let fake = dir.join("fake-recomp");
        let staged = dir.join("fake-recomp.staging");
        // Publish a closed script via rename before trying to exec it, avoiding
        // ETXTBSY if a writable staging handle is still being released.
        std::fs::write(
            &staged,
            format!("#!/bin/sh\nsleep 60 &\necho $! > '{}'\necho 'STATUS building 5 working'\nwait\n", pidfile.display()),
        )
        .unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&staged, &fake).unwrap();
        let rt = Runtime::new(fake, None);
        let mut job = rt.spawn(JobKind::Build { rebuild: false }, Path::new("/x.gba"), None).unwrap();
        let mut evs = Vec::new();
        for _ in 0..300 {
            evs.extend(job.poll());
            if pidfile.exists() && evs.iter().any(|e| matches!(e, Event::Progress(..))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let gc: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        assert_eq!(unsafe { libc::kill(gc, 0) }, 0, "grandchild is alive before cancel");
        job.cancel();
        for _ in 0..300 {
            evs.extend(job.poll());
            if evs.iter().any(|e| matches!(e, Event::Exited { .. })) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        // a killed-but-unreaped child can still answer kill(0): check it is gone or a zombie
        let alive = unsafe { libc::kill(gc, 0) } == 0
            && std::fs::read_to_string(format!("/proc/{gc}/stat")).map(|s| !s.contains(") Z")).unwrap_or(false);
        assert!(!alive, "grandchild must die with the group");
        assert!(matches!(evs.last(), Some(Event::Exited { success: false, .. })));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_cleanup_plan_and_result() {
        let list = r#"{"schema":1,"action":"list","cache":"/k","keep_logs":5,"active":[],"candidates":[
{"id":"obsolete_library|t7/a.so|2|3","kind":"obsolete_library","rel":"t7/a.so","size":2,"total":9,"note":"n"}],
"protected":[{"rel":"t8/s.so","reason":"selected"}],"reclaimable":9,"warnings":[]}"#;
        let p = CleanPlan::parse(list).unwrap();
        assert_eq!((p.items.len(), p.reclaimable, p.active.len()), (1, 9, 0));
        assert_eq!(p.items[0].id, "obsolete_library|t7/a.so|2|3");
        assert_eq!(p.protected[0].1, "selected");
        assert!(CleanPlan::parse(r#"{"schema":1,"action":"delete"}"#).is_err());
        assert!(CleanPlan::parse(r#"{"schema":2,"action":"list"}"#).is_err());
        let r = CleanResult::parse(r#"{"schema":1,"action":"delete","refused":"a game or build is active","reclaimed":0,
"deleted":[],"failed":[{"id":"x|y|1|1","error":"denied"}],"stale":["s"],"not_attempted":[]}"#).unwrap();
        assert_eq!(r.refused.as_deref(), Some("a game or build is active"));
        assert_eq!(r.failed[0].1, "denied");
        assert_eq!(CleanResult::label("x|t8/a.so|1|1"), "t8/a.so");
        assert!(CleanResult::parse("not json").is_err());
    }
}

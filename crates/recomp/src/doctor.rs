//! `recomp doctor` (read-only status report) and `recomp prepare`
//! (build or reuse the native translation, then exit).
//!
//! Both exist so a frontend never re-derives the cache key, the path
//! layout or the compiler lookup: the runtime stays the authority and the
//! frontend parses `doctor --json` and the `STATUS` lines.

use std::path::{Path, PathBuf};

use recomp_core::Backend;
use super::{
    ensure_native, native_plan, resolve_bios, rom_sha256, status_line, Compiler,
    LIB_EXT, TRANSLATION_REV,
};

/// Escape a string as a JSON string literal (no serde dependency).
pub(crate) fn js(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

pub(crate) fn jpath(p: &Path) -> String {
    js(&p.to_string_lossy())
}

pub(crate) fn jopt(p: Option<&Path>) -> String {
    p.map(jpath).unwrap_or_else(|| "null".into())
}

pub(crate) fn jlist(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| js(s)).collect::<Vec<_>>().join(","))
}

/// Silent ROM sanity check: the same rules as `validate_rom`, but returned
/// as data instead of printed.
pub(crate) fn rom_problem(rom: &[u8]) -> Option<String> {
    if rom.len() < 0xC0 {
        return Some(format!("{} bytes is smaller than a cartridge header", rom.len()));
    }
    if rom.len() > 32 << 20 {
        return Some(format!("{} MB exceeds the 32 MB cartridge space", rom.len() >> 20));
    }
    None
}

fn ascii(b: &[u8]) -> String {
    b.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '?' })
        .collect::<String>()
        .trim()
        .to_string()
}

pub(crate) struct Opts {
    pub rom: Option<String>,
    pub json: bool,
    pub no_bios: bool,
    pub bios: Option<String>,
    pub gamedb: Option<String>,
    pub status: bool,
    pub rebuild: bool,
    /// `cache-clean` only: really delete the `--id` items.
    pub delete: bool,
    pub ids: Vec<String>,
    pub keep_logs: usize,
}

pub(crate) fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        rom: None,
        json: false,
        no_bios: false,
        bios: None,
        gamedb: None,
        status: false,
        rebuild: false,
        delete: false,
        ids: Vec::new(),
        keep_logs: 5,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => o.json = true,
            "--no-bios" => o.no_bios = true,
            "--status" => o.status = true,
            "--rebuild" => o.rebuild = true,
            "--delete" => o.delete = true,
            "--id" => o.ids.push(it.next().ok_or("--id needs a value")?.clone()),
            "--keep-logs" => {
                o.keep_logs = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--keep-logs needs a number")?
            }
            "--bios" => o.bios = Some(it.next().ok_or("--bios needs a value")?.clone()),
            "--gamedb" => o.gamedb = Some(it.next().ok_or("--gamedb needs a value")?.clone()),
            other if o.rom.is_none() => o.rom = Some(other.to_string()),
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    Ok(o)
}

fn compiler_json() -> (String, bool, String) {
    let cc = Compiler::detect();
    let (kind, found) = match &cc.backend {
        Backend::External(p) => ("system", p.is_absolute() && p.is_file()),
        Backend::LibTcc(_) => ("tinycc", true),
    };
    (kind.to_string(), found, cc.describe())
}

pub fn cmd_doctor(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    let cache_base = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("gba-recomp");
    let config_base = dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("gba-recomp");
    let (ckind, cfound, cdesc) = compiler_json();
    if !cfound {
        errors.push(
            "no C compiler found: install gcc or clang (or set GBA_RECOMP_CC); \
a native library cannot be built without one"
                .into(),
        );
    }

    // BIOS resolution decides the cache key, so doctor must use play's rules.
    let mut bios_path: Option<PathBuf> = None;
    let mut bios_bytes: Option<Vec<u8>> = None;
    if !o.no_bios {
        match &o.bios {
            Some(p) => bios_path = Some(PathBuf::from(p)),
            None => bios_path = input_config::find_bios(),
        }
        if let Some(p) = &bios_path {
            match super::load_bios_file(p) {
                Ok(b) => bios_bytes = Some(b),
                Err(e) => {
                    warnings.push(format!("BIOS unusable ({e}); play would use BIOS HLE"));
                    bios_path = None;
                }
            }
        }
    }

    let gamedb = match o.gamedb.as_deref() {
        Some(p) => match gamedb::GameDb::open(Path::new(p)) {
            Ok(d) => Some(d),
            Err(e) => {
                warnings.push(format!("gamedb: {e}"));
                None
            }
        },
        None => None,
    };

    // ROM section.
    let mut rom_json = "null".to_string();
    let mut native_json = "null".to_string();
    if let Some(rp) = &o.rom {
        let rpath = Path::new(rp);
        let exists = rpath.is_file();
        if !exists {
            errors.push(format!("ROM not found: {rp}"));
            rom_json = format!("{{\"path\":{},\"exists\":false,\"valid\":false}}", js(rp));
        } else {
            match std::fs::read(rpath) {
                Err(e) => {
                    errors.push(format!("{rp}: {e}"));
                    rom_json = format!("{{\"path\":{},\"exists\":true,\"valid\":false}}", js(rp));
                }
                Ok(rom) => {
                    let sha = rom_sha256(&rom);
                    let problem = rom_problem(&rom);
                    if let Some(p) = &problem {
                        errors.push(format!("{rp}: not a GBA cartridge image ({p})"));
                    } else if rom[3] != 0xEA {
                        warnings.push("entry point is not an ARM branch: may not be a GBA image".into());
                    }
                    let (title, code) = if rom.len() >= 0xB0 {
                        (ascii(&rom[0xA0..0xAC]), ascii(&rom[0xAC..0xB0]))
                    } else {
                        (String::new(), String::new())
                    };
                    let sav = PathBuf::from(format!("{}.sav", rp.trim_end_matches(".gba")));
                    let sav_size = std::fs::metadata(&sav).ok().map(|m| m.len());
                    rom_json = format!(
                        "{{\"path\":{},\"exists\":true,\"valid\":{},\"size\":{},\"sha256\":{},\
\"header_title\":{},\"game_code\":{},\"save_path\":{},\"save_exists\":{},\"save_size\":{}}}",
                        js(rp),
                        problem.is_none(),
                        rom.len(),
                        js(&sha),
                        js(&title),
                        js(&code),
                        jpath(&sav),
                        sav_size.is_some(),
                        sav_size.map(|n| n.to_string()).unwrap_or_else(|| "null".into()),
                    );
                    if problem.is_none() {
                        match native_plan(rp, &rom, bios_bytes.as_deref(), gamedb.as_ref()) {
                            Err(e) => errors.push(format!("cache key: {e}")),
                            Ok(plan) => {
                                let present = plan.lib_path.is_file();
                                let size = std::fs::metadata(&plan.lib_path).ok().map(|m| m.len());
                                let (mut compatible, mut blocks, mut load_err) =
                                    ("null".to_string(), "null".to_string(), "null".to_string());
                                if present {
                                    match super::load_native(&plan.lib_path) {
                                        Ok((_lib, table)) => {
                                            compatible = "true".into();
                                            blocks = table.len.to_string();
                                        }
                                        Err(e) => {
                                            compatible = "false".into();
                                            load_err = js(&e);
                                            warnings.push(format!(
                                                "cached library does not load ({e}); it will be rebuilt"
                                            ));
                                        }
                                    }
                                }
                                let rec = crate::labels::config_path(&sha);
                                let src = if plan.from_gamedb {
                                    "gamedb"
                                } else if plan.label_entries > 0 {
                                    "files"
                                } else {
                                    "none"
                                };
                                native_json = format!(
                                    "{{\"library\":{},\"present\":{},\"size\":{},\"compatible\":{},\
\"blocks\":{},\"load_error\":{},\"label_source\":{},\"label_entries\":{},\
\"recorded_labels_path\":{},\"recorded_labels_present\":{}}}",
                                    jpath(&plan.lib_path),
                                    present,
                                    size.map(|n| n.to_string()).unwrap_or_else(|| "null".into()),
                                    compatible,
                                    blocks,
                                    load_err,
                                    js(src),
                                    plan.label_entries,
                                    jpath(&rec),
                                    rec.is_file(),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    if o.json {
        println!(
            "{{\"schema\":1,\"recomp_version\":{},\"translation_rev\":{},\"lib_ext\":{},\
\"compiler\":{{\"kind\":{},\"found\":{},\"description\":{}}},\
\"bios\":{{\"path\":{},\"used\":{}}},\
\"paths\":{{\"config\":{},\"cache\":{},\"cache_rev\":{},\"labels\":{}}},\
\"portable\":false,\"rom\":{},\"native\":{},\"errors\":{},\"warnings\":{}}}",
            js(env!("CARGO_PKG_VERSION")),
            TRANSLATION_REV,
            js(LIB_EXT),
            js(&ckind),
            cfound,
            js(&cdesc),
            jopt(bios_path.as_deref()),
            bios_bytes.is_some(),
            jpath(&config_base),
            jpath(&cache_base),
            jpath(&cache_base.join(format!("t{TRANSLATION_REV}"))),
            jpath(&config_base.join("labels")),
            rom_json,
            native_json,
            jlist(&errors),
            jlist(&warnings),
        );
    } else {
        println!("recomp {} (translation revision {TRANSLATION_REV})", env!("CARGO_PKG_VERSION"));
        println!("compiler: {cdesc}{}", if cfound { "" } else { "  [MISSING]" });
        println!("config:   {}", config_base.display());
        println!("cache:    {}", cache_base.display());
        println!("rom:      {rom_json}");
        println!("native:   {native_json}");
        for w in &warnings {
            println!("warning: {w}");
        }
        for e in &errors {
            println!("error: {e}");
        }
    }
    Ok(())
}

/// Build (or reuse) the native translation and exit without playing.
pub fn cmd_prepare(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    let rp = o.rom.clone().ok_or("missing ROM path")?;
    let rom = std::fs::read(&rp).map_err(|e| format!("{rp}: {e}"))?;
    super::validate_rom(&rp, &rom)?;
    let bios = resolve_bios(o.no_bios, o.bios.as_deref())?;
    let gamedb = o
        .gamedb
        .as_deref()
        .map(|p| gamedb::GameDb::open(Path::new(p)))
        .transpose()?;
    let plan = native_plan(&rp, &rom, bios.as_deref(), gamedb.as_ref())?;
    // A rebuild keeps the existing library until the new one is complete.
    super::FORCE_REBUILD.store(o.rebuild, std::sync::atomic::Ordering::Relaxed);
    let reused = plan.lib_path.is_file() && !o.rebuild;
    let (_lib, table) = ensure_native(&rp, &rom, o.status, bios.as_deref(), gamedb.as_ref())?;
    if o.status {
        status_line(&format!("ready {} {}", table.len, if reused { "reused" } else { "built" }));
    } else {
        println!(
            "native library {} ({} blocks): {}",
            if reused { "reused" } else { "built" },
            table.len,
            plan.lib_path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(js("a\"b\\c\nd\u{1}"), "\"a\\\"b\\\\c\\nd\\u0001\"");
        assert_eq!(jlist(&["x".into(), "y\"".into()]), "[\"x\",\"y\\\"\"]");
    }

    #[test]
    fn rom_size_rules() {
        assert!(rom_problem(&[0u8; 10]).is_some());
        assert!(rom_problem(&vec![0u8; 0x100]).is_none());
        assert!(rom_problem(&vec![0u8; (32 << 20) + 1]).is_some());
    }
}

// ------------------------------------------------------------ build records

/// Remove what an interrupted or failed earlier attempt at this cache key
/// left behind: `<key>.building*` artifacts and `<key>.<n>.{c,o}` units.
/// Finished libraries and other keys are never touched.
pub fn clean_build_leftovers(dir: &Path, key_stem: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(key_stem).and_then(|r| r.strip_prefix('.')) else {
            continue;
        };
        let unit = rest
            .split_once('.')
            .is_some_and(|(n, ext)| n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() && (ext == "c" || ext == "o"));
        if rest.starts_with("building") || unit {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub(crate) fn unix_secs(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Record what a finished build was, next to its library, as `key=value`
/// lines. Only facts the build actually knew are written.
#[allow(clippy::too_many_arguments)]
pub fn write_build_meta(
    lib: &Path,
    rom_sha: &str,
    started: std::time::SystemTime,
    took: std::time::Duration,
    report: &recomp_core::BuildReport,
    compiler: &str,
    label_source: &str,
    label_entries: usize,
    ewram: bool,
    real_bios: bool,
) {
    let text = format!(
        "schema=1\nrom_sha256={rom_sha}\ntranslation_rev={TRANSLATION_REV}\nruntime_version={}\n\
started_unix={}\nfinished_unix={}\nduration_ms={}\nblocks={}\ninstructions={}\nunits={}\n\
compiler={}\nram_profile=true\nlabel_source={label_source}\nlabel_entries={label_entries}\n\
ewram={ewram}\nreal_bios={real_bios}\n",
        env!("CARGO_PKG_VERSION"),
        unix_secs(started),
        unix_secs(started + took),
        took.as_millis(),
        report.blocks,
        report.instrs,
        report.units,
        compiler.replace('\n', " "),
    );
    // Best effort: a missing record must never fail a good build.
    let _ = std::fs::write(lib.with_extension("build-meta"), text);
}

fn meta_json(path: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(path) else { return "null".into() };
    const NUMERIC: [&str; 9] = [
        "schema", "translation_rev", "started_unix", "finished_unix", "duration_ms", "blocks",
        "instructions", "units", "label_entries",
    ];
    const BOOLS: [&str; 3] = ["ram_profile", "ewram", "real_bios"];
    let mut parts = Vec::new();
    for l in text.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        let val = if NUMERIC.contains(&k) && v.parse::<u64>().is_ok() {
            v.to_string()
        } else if BOOLS.contains(&k) && (v == "true" || v == "false") {
            v.to_string()
        } else {
            js(v)
        };
        parts.push(format!("{}:{val}", js(k)));
    }
    if parts.is_empty() {
        "null".into()
    } else {
        format!("{{{}}}", parts.join(","))
    }
}

pub(crate) struct Key {
    pub sha: String,
    pub ewram: bool,
    pub bios8: Option<String>,
    pub label_kind: &'static str,
    pub digest: Option<String>,
}

/// `<sha256>[-e][-b<8 hex>][-l|-g<8 hex>]`, as `ensure_native` composes it.
pub(crate) fn parse_key(stem: &str) -> Option<Key> {
    let (sha, mut rest) = (stem.get(..64)?, stem.get(64..)?);
    if !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut k = Key { sha: sha.to_string(), ewram: false, bios8: None, label_kind: "none", digest: None };
    let hex8 = |s: &str| s.len() >= 8 && s.as_bytes()[..8].iter().all(|b| b.is_ascii_hexdigit());
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("-e") {
            k.ewram = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("-b").filter(|r| hex8(r)) {
            k.bios8 = Some(r[..8].to_string());
            rest = &r[8..];
        } else if let Some(r) = rest.strip_prefix("-l").filter(|r| hex8(r)) {
            k.label_kind = "files";
            k.digest = Some(r[..8].to_string());
            rest = &r[8..];
        } else if let Some(r) = rest.strip_prefix("-g").filter(|r| hex8(r)) {
            k.label_kind = "gamedb";
            k.digest = Some(r[..8].to_string());
            rest = &r[8..];
        } else {
            return None;
        }
    }
    Some(k)
}

pub(crate) fn dir_bytes(p: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => total += dir_bytes(&e.path()),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

fn mtime(p: &Path) -> String {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .map(|t| unix_secs(t).to_string())
        .unwrap_or_else(|_| "null".into())
}

/// The library `play` would use for the named ROM (the runtime's own key
/// logic) and the ROM's SHA-256, when a valid ROM was named.
pub(crate) fn select_library(o: &Opts, warnings: &mut Vec<String>) -> (Option<PathBuf>, Option<String>) {
    let mut selected: Option<PathBuf> = None;
    let mut rom_sha: Option<String> = None;
    if let Some(rp) = &o.rom {
        match std::fs::read(rp) {
            Ok(rom) if rom_problem(&rom).is_none() => {
                let bios = resolve_bios(o.no_bios, o.bios.as_deref()).unwrap_or(None);
                let gamedb = o.gamedb.as_deref().and_then(|p| gamedb::GameDb::open(Path::new(p)).ok());
                match native_plan(rp, &rom, bios.as_deref(), gamedb.as_ref()) {
                    Ok(p) => {
                        rom_sha = Some(p.sha.clone());
                        selected = Some(p.lib_path);
                    }
                    Err(e) => warnings.push(format!("cache key: {e}")),
                }
            }
            Ok(_) => warnings.push(format!("{rp}: not a valid GBA image")),
            Err(e) => warnings.push(format!("{rp}: {e}")),
        }
    }
    (selected, rom_sha)
}

/// Same ROM, same EWRAM/BIOS build: the family `ensure_native` sweeps when
/// the label set changes. A library of another family is a different
/// valid build, not a superseded one.
pub(crate) fn same_family(a: &Key, b: &Key) -> bool {
    a.sha == b.sha && a.ewram == b.ewram && a.bios8 == b.bios8
}

/// `recomp builds [<rom>] [--json]`: every translation library in the
/// cache, what is known about it, and whether this runtime can use it.
pub fn cmd_builds(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    let base = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("gba-recomp");
    let mut warnings: Vec<String> = Vec::new();

    let (selected, rom_sha) = select_library(&o, &mut warnings);

    let mut builds: Vec<String> = Vec::new();
    let mut inter: Vec<String> = Vec::new();
    let (mut lib_bytes, mut inter_bytes, mut obsolete_bytes) = (0u64, 0u64, 0u64);
    let mut rev_dirs: Vec<(u32, PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&base) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(n) = name.strip_prefix('t').and_then(|d| d.parse::<u32>().ok()) {
                if e.path().is_dir() {
                    rev_dirs.push((n, e.path()));
                }
            }
        }
    }
    rev_dirs.sort();
    for (rev, dir) in &rev_dirs {
        let current_rev = *rev == TRANSLATION_REV;
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<_> = rd.flatten().collect();
        files.sort_by_key(|e| e.file_name());
        for e in files {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            let is_lib = name.ends_with(&format!(".{LIB_EXT}")) && !name.contains(".building.");
            if is_lib {
                let stem = name.trim_end_matches(&format!(".{LIB_EXT}")).to_string();
                let Some(key) = parse_key(&stem) else {
                    warnings.push(format!("unrecognised library name {name}"));
                    continue;
                };
                let is_sel = selected.as_deref() == Some(path.as_path());
                let same_rom = rom_sha.as_deref() == Some(key.sha.as_str());
                let same_fam = same_rom
                    && selected
                        .as_deref()
                        .and_then(|p| p.file_stem())
                        .and_then(|st| parse_key(&st.to_string_lossy()))
                        .is_some_and(|sk| same_family(&sk, &key));
                let status = if !current_rev {
                    "obsolete"
                } else if is_sel {
                    "selected"
                } else if same_fam {
                    "superseded"
                } else {
                    "available"
                };
                let (mut compat, mut blocks, mut err) = ("null".to_string(), "null".to_string(), "null".to_string());
                if current_rev {
                    match super::load_native(&path) {
                        Ok((_l, t)) => {
                            compat = "true".into();
                            blocks = t.len.to_string();
                        }
                        Err(e) => {
                            compat = "false".into();
                            err = js(&e);
                        }
                    }
                } else {
                    compat = "false".into();
                    err = js(&format!(
                        "built by translation revision {rev}; this runtime loads revision {TRANSLATION_REV}"
                    ));
                }
                lib_bytes += size;
                if status == "obsolete" || status == "superseded" {
                    obsolete_bytes += size;
                }
                builds.push(format!(
                    "{{\"path\":{},\"file\":{},\"rev\":{rev},\"current_rev\":{current_rev},\
\"sha256\":{},\"ewram\":{},\"bios8\":{},\"label_kind\":{},\"label_digest\":{},\"size\":{size},\
\"mtime\":{},\"for_selected_rom\":{same_rom},\"selected\":{is_sel},\"status\":{},\
\"compatible\":{compat},\"blocks\":{blocks},\"load_error\":{err},\"meta\":{}}}",
                    jpath(&path),
                    js(&name),
                    js(&key.sha),
                    key.ewram,
                    key.bios8.as_deref().map(js).unwrap_or_else(|| "null".into()),
                    js(key.label_kind),
                    key.digest.as_deref().map(js).unwrap_or_else(|| "null".into()),
                    mtime(&path),
                    js(status),
                    meta_json(&path.with_extension("build-meta")),
                ));
            } else if name.ends_with(".build-meta") {
                // belongs to a library; counted with "other" below
            } else if name.ends_with(".c") || name.ends_with(".o") || name.contains(".building") {
                inter_bytes += size;
                if !current_rev {
                    obsolete_bytes += size;
                }
                inter.push(format!(
                    "{{\"path\":{},\"file\":{},\"size\":{size},\"mtime\":{}}}",
                    jpath(&path),
                    js(&name),
                    mtime(&path)
                ));
            }
        }
    }
    let logs_dir = base.join("build-logs");
    let logs_bytes = dir_bytes(&logs_dir);
    let total = dir_bytes(&base);
    if o.json {
        println!(
            "{{\"schema\":1,\"recomp_version\":{},\"translation_rev\":{},\"cache\":{},\"logs_dir\":{},\
\"selected\":{},\"rom_sha256\":{},\"builds\":[{}],\"intermediates\":[{}],\
\"usage\":{{\"total\":{total},\"libraries\":{lib_bytes},\"intermediates\":{inter_bytes},\"logs\":{logs_bytes},\"obsolete\":{obsolete_bytes}}},\
\"warnings\":{}}}",
            js(env!("CARGO_PKG_VERSION")),
            TRANSLATION_REV,
            jpath(&base),
            jpath(&logs_dir),
            jopt(selected.as_deref()),
            rom_sha.as_deref().map(js).unwrap_or_else(|| "null".into()),
            builds.join(","),
            inter.join(","),
            jlist(&warnings),
        );
    } else {
        println!("cache {} (translation revision {TRANSLATION_REV})", base.display());
        println!("{} libraries, {} intermediate files, {total} bytes", builds.len(), inter.len());
        for b in &builds {
            println!("{b}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod build_tests {
    use super::*;

    const SHA: &str = "7aa25bbf568f7cfcf6ee1cf2e9e6ff637350b3d0705c2375cabb6baa7d9739f7";

    #[test]
    fn cache_keys_parse_every_suffix_combination() {
        let k = parse_key(SHA).unwrap();
        assert_eq!((k.label_kind, k.ewram, k.bios8.is_none(), k.digest.is_none()), ("none", false, true, true));
        let k = parse_key(&format!("{SHA}-l60b27039")).unwrap();
        assert_eq!((k.label_kind, k.digest.as_deref()), ("files", Some("60b27039")));
        let k = parse_key(&format!("{SHA}-e-b0123abcd-g00ff00ff")).unwrap();
        assert!(k.ewram);
        assert_eq!((k.bios8.as_deref(), k.label_kind, k.digest.as_deref()), (Some("0123abcd"), "gamedb", Some("00ff00ff")));
        assert!(parse_key("short").is_none());
        assert!(parse_key(&format!("{SHA}-zzz")).is_none());
        assert!(parse_key(&format!("{SHA}-lXYZ12345")).is_none());
    }

    #[test]
    fn leftovers_removed_but_libraries_and_other_keys_kept() {
        let d = std::env::temp_dir().join(format!("recomp-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for f in [
            "K.so", "K.build-meta", "K.building.so", "K.building.0.c", "K.0.c", "K.12.o", "K.x.c", "K2.0.c", "J.0.c",
        ] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        clean_build_leftovers(&d, "K");
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, vec!["J.0.c", "K.build-meta", "K.so", "K.x.c", "K2.0.c"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn meta_becomes_typed_json_and_bad_files_become_null() {
        let d = std::env::temp_dir().join(format!("recomp-meta-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("m.build-meta");
        std::fs::write(&f, "schema=1\nblocks=42\ncompiler=cc \"x\"\nram_profile=true\nduration_ms=abc\n").unwrap();
        let j = meta_json(&f);
        assert!(j.contains("\"blocks\":42") && j.contains("\"ram_profile\":true"));
        assert!(j.contains("\"duration_ms\":\"abc\""), "non-numeric stays a string, never invented as a number");
        assert!(j.contains("cc \\\"x\\\""));
        assert_eq!(meta_json(&d.join("missing")), "null");
        let _ = std::fs::remove_dir_all(d);
    }
}

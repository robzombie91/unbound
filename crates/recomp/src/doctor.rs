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
fn js(s: &str) -> String {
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

fn jpath(p: &Path) -> String {
    js(&p.to_string_lossy())
}

fn jopt(p: Option<&Path>) -> String {
    p.map(jpath).unwrap_or_else(|| "null".into())
}

fn jlist(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| js(s)).collect::<Vec<_>>().join(","))
}

/// Silent ROM sanity check: the same rules as `validate_rom`, but returned
/// as data instead of printed.
fn rom_problem(rom: &[u8]) -> Option<String> {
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

struct Opts {
    rom: Option<String>,
    json: bool,
    no_bios: bool,
    bios: Option<String>,
    gamedb: Option<String>,
    status: bool,
    rebuild: bool,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        rom: None,
        json: false,
        no_bios: false,
        bios: None,
        gamedb: None,
        status: false,
        rebuild: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => o.json = true,
            "--no-bios" => o.no_bios = true,
            "--status" => o.status = true,
            "--rebuild" => o.rebuild = true,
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
    if o.rebuild && plan.lib_path.is_file() {
        std::fs::remove_file(&plan.lib_path)
            .map_err(|e| format!("{}: {e}", plan.lib_path.display()))?;
    }
    let reused = plan.lib_path.is_file();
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

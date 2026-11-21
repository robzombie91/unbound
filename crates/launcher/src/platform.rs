//! Platform integration: native file selection, config storage, launch.
//!
//! Desktop (Linux/macOS/Windows) uses the system file dialog via `rfd`
//! (XDG portal / NSOpenPanel / IFileOpenDialog). The Android path uses the
//! system document picker and lives behind `cfg(target_os = "android")`.

use std::path::{Path, PathBuf};

/// Open the system file picker for a cartridge image.
#[cfg(not(target_os = "android"))]
pub fn pick_rom() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Select cartridge image")
        .add_filter("GBA cartridge image", &["gba", "agb"])
        .add_filter("All files", &["*"])
        .pick_file()
}

/// File picker for a save to import.
#[cfg(not(target_os = "android"))]
pub fn pick_save() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Select a save file to import")
        .add_filter("Save file", &["sav"])
        .add_filter("All files", &["*"])
        .pick_file()
}

/// "Save as" dialog for exporting a save.
#[cfg(not(target_os = "android"))]
pub fn save_as(default_name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Export save as")
        .set_file_name(default_name)
        .add_filter("Save file", &["sav"])
        .save_file()
}

/// Per-user config/state directory (created on first use).
pub fn config_dir() -> Option<PathBuf> {
    let dir = dirs::config_dir()?.join("gba-recomp");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Suppress the console window any child process would otherwise flash
/// on Windows (CREATE_NO_WINDOW). No-op elsewhere.
fn no_console(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Probe `recomp --version` (prints "recomp <semver>"). `None` = unknown:
/// binary missing, the flag predates this handshake, or odd output.
pub fn recomp_version() -> Option<String> {
    let bin = recomp_bin().ok()?;
    let mut cmd = std::process::Command::new(&bin);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    no_console(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let ver = text.lines().next()?.trim().strip_prefix("recomp ")?.trim();
    (!ver.is_empty()).then(|| ver.to_string())
}

/// Locate the `recomp` binary: $GBA_RECOMP_BIN, next to this executable,
/// then $PATH.
pub fn recomp_bin() -> Result<PathBuf, String> {
    if let Ok(p) = std::env::var("GBA_RECOMP_BIN") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!("GBA_RECOMP_BIN points at nothing: {}", p.display()));
    }
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            let sib = dir.join(if cfg!(windows) {
                "recomp.exe"
            } else {
                "recomp"
            });
            if sib.is_file() {
                return Ok(sib);
            }
        }
    }
    Ok(PathBuf::from("recomp")) // resolved via PATH at spawn time
}

/// Locate the `gamedb.sqlite` (function boundaries by ROM sha256):
/// $GBA_RECOMP_GAMEDB, then next to this executable (the portable release
/// layout), then the macOS app bundle Resources dir, then, for local `cargo`
/// builds, the repo root's `gamedb.sqlite`. `None` = none found, in which
/// case the runtime builds from label files instead.
#[cfg(not(target_os = "android"))]
pub fn gamedb_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("GBA_RECOMP_GAMEDB") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let beside = exe.with_file_name("gamedb.sqlite");
    if beside.is_file() {
        return Some(beside);
    }
    if let Some(resources) = bundle_resource_gamedb_candidate(&exe).filter(|p| p.is_file()) {
        return Some(resources);
    }
    // Local dev: <workspace>/gamedb.sqlite.
    dev_gamedb_candidate(&exe).filter(|p| p.is_file())
}

/// macOS app bundle layout:
/// `<app>.app/Contents/MacOS/gba-launcher` loads metadata from
/// `<app>.app/Contents/Resources/gamedb.sqlite`.
#[cfg(not(target_os = "android"))]
fn bundle_resource_gamedb_candidate(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    Some(contents.join("Resources").join("gamedb.sqlite"))
}

/// The dev gamedb candidate for an executable built under a cargo `target/`
/// directory: `<workspace>/gamedb.sqlite`. `None` if `exe` is not under a
/// `target/` (e.g. a shipped binary), so this never fires in production.
#[cfg(not(target_os = "android"))]
fn dev_gamedb_candidate(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "target"))
        .and_then(Path::parent)
        .map(|root| root.join("gamedb.sqlite"))
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;

    #[test]
    fn opener_restores_only_recorded_xdg_values() {
        use std::ffi::OsString;
        let env = |k: &str| -> Option<OsString> {
            match k {
                "GBA_RECOMP_HOST_XDG_CONFIG_HOME" => Some("".into()), // was unset
                "GBA_RECOMP_HOST_XDG_DATA_HOME" => Some("/home/u/.mydata".into()),
                "XDG_CACHE_HOME" => Some("/sandbox/cache".into()), // redirected, no record
                _ => None,
            }
        };
        let got = opener_env(&env);
        assert_eq!(
            got,
            vec![
                ("XDG_CONFIG_HOME", None),
                ("XDG_DATA_HOME", Some(OsString::from("/home/u/.mydata"))),
            ]
        );
        assert!(opener_env(&|_| None).is_empty());
    }

    #[test]
    fn dev_gamedb_candidate_resolves_workspace_root() {
        let want = Some(PathBuf::from("/home/u/gba-recomp/gamedb.sqlite"));
        // Both debug and release layouts resolve to the same workspace root.
        assert_eq!(
            dev_gamedb_candidate(Path::new("/home/u/gba-recomp/target/release/gba-launcher")),
            want
        );
        assert_eq!(
            dev_gamedb_candidate(Path::new("/home/u/gba-recomp/target/debug/gba-launcher")),
            want
        );
        // A shipped binary (no `target/` component) yields no dev candidate.
        assert_eq!(
            dev_gamedb_candidate(Path::new("/opt/frogger-temple/gba-launcher")),
            None
        );
    }

    #[test]
    fn bundle_resource_gamedb_candidate_resolves_macos_app() {
        assert_eq!(
            bundle_resource_gamedb_candidate(Path::new(
                "/Applications/gba-recomp.app/Contents/MacOS/gba-launcher"
            )),
            Some(PathBuf::from(
                "/Applications/gba-recomp.app/Contents/Resources/gamedb.sqlite"
            ))
        );
        assert_eq!(
            bundle_resource_gamedb_candidate(Path::new("/opt/gba-recomp/gba-launcher")),
            None
        );
    }
}

/// Android: the sanctioned interface is the system document picker (SAF,
/// ACTION_OPEN_DOCUMENT) — scoped storage forbids raw filesystem browsing.
/// Delivering the picked URI back to Rust needs onActivityResult, which
/// the plain NativeActivity glue does not forward; the plan (see
/// docs/launcher.md) is a small Java activity subclass that launches the
/// picker and hands the URI across JNI. Until that shim lands, selection
/// is unavailable on this target.
#[cfg(target_os = "android")]
pub fn pick_rom() -> Option<PathBuf> {
    None
}

/// XDG base directories a launcher may redirect (portable mode, test
/// sandboxes). The file manager is a desktop app, not part of the game: with
/// a redirected `XDG_CONFIG_HOME` Dolphin cannot find the user's
/// `kdeglobals` and renders unthemed. Whoever redirects records the
/// original as `GBA_RECOMP_HOST_<VAR>` (empty = it was unset); only those
/// are restored for the child, every other variable is inherited as is.
const REDIRECTABLE: [&str; 4] = [
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
];

/// `(name, Some(value) = set it, None = remove it)` for the opener child.
fn opener_env(get: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Vec<(&'static str, Option<std::ffi::OsString>)> {
    REDIRECTABLE
        .iter()
        .filter_map(|name| {
            let orig = get(&format!("GBA_RECOMP_HOST_{name}"))?;
            Some((*name, (!orig.is_empty()).then_some(orig)))
        })
        .collect()
}

/// Show a folder in the desktop's file manager (`xdg-open` and friends).
#[cfg(not(target_os = "android"))]
pub fn open_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let mut cmd = std::process::Command::new(opener);
    for (name, value) in opener_env(&|k| std::env::var_os(k)) {
        match value {
            Some(v) => cmd.env(name, v),
            None => cmd.env_remove(name),
        };
    }
    cmd.arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    no_console(&mut cmd);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot open {} with {opener}: {e}", dir.display()))
}

#[cfg(target_os = "android")]
pub fn open_folder(_dir: &Path) -> Result<(), String> {
    Err("opening folders is not available on this platform".into())
}

#[cfg(target_os = "android")]
pub fn pick_save() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "android")]
pub fn save_as(_default_name: &str) -> Option<PathBuf> {
    None
}

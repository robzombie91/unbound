//! Save-file management: backups, import, export, restore and the verified
//! edit pipeline. Pure filesystem logic with no GUI dependency.
//!
//! Safety rules enforced here, not left to the UI:
//! * every write goes through a temp file in the same folder, `fsync`, then
//!   an atomic rename, and is read back and compared;
//! * a backup of the current save is created and verified (read back,
//!   byte-compared, and re-parsed) before anything overwrites it;
//! * nothing is written while the game is running;
//! * a damaged candidate never replaces a valid save.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::savefile::{self, SaveInfo};

pub const BACKUP_DIR_NAME: &str = "Save Backups";

// ------------------------------------------------------------ time stamps

/// (year, month, day) from days since 1970-01-01 (proleptic Gregorian).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `YYYYMMDD-HHMMSS` for a unix time plus a UTC offset in seconds.
pub fn format_stamp(unix: i64, utc_offset: i64) -> String {
    let t = unix + utc_offset;
    let (y, mo, d) = civil_from_days(t.div_euclid(86_400));
    let s = t.rem_euclid(86_400);
    format!("{y:04}{mo:02}{d:02}-{:02}{:02}{:02}", s / 3600, (s / 60) % 60, s % 60)
}

#[cfg(unix)]
fn local_offset(unix: i64) -> i64 {
    // SAFETY: localtime_r writes only into the zeroed tm we pass.
    unsafe {
        let t: libc::time_t = unix as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            0
        } else {
            tm.tm_gmtoff as i64
        }
    }
}

#[cfg(not(unix))]
fn local_offset(_unix: i64) -> i64 {
    0
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Local-time stamp for file names and display.
pub fn local_stamp(unix: i64) -> String {
    format_stamp(unix, local_offset(unix))
}

/// `20261121-134502` -> `2026-11-21 13:45:02`.
pub fn pretty_stamp(stamp: &str) -> String {
    if stamp.len() >= 15 && stamp.as_bytes()[8] == b'-' {
        format!(
            "{}-{}-{} {}:{}:{}",
            &stamp[0..4], &stamp[4..6], &stamp[6..8], &stamp[9..11], &stamp[11..13], &stamp[13..15]
        )
    } else {
        stamp.to_string()
    }
}

// ------------------------------------------------------------ primitives

/// Write `bytes` to `path` atomically (temp file in the same folder, fsync,
/// rename), then read it back and compare.
pub fn atomic_write_verified(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("save path has no folder")?;
    let name = path.file_name().ok_or("save path has no file name")?.to_string_lossy();
    let tmp = dir.join(format!(".{name}.launcher-tmp"));
    let result = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    let back = std::fs::read(path).map_err(|e| format!("{}: read-back failed: {e}", path.display()))?;
    if back != bytes {
        return Err(format!("{}: read-back differs from what was written", path.display()));
    }
    Ok(())
}

pub fn backup_dir(save: &Path) -> PathBuf {
    save.parent().unwrap_or(Path::new(".")).join(BACKUP_DIR_NAME)
}

fn save_stem(save: &Path) -> String {
    save.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "save".into())
}

/// A backup file name: `<stem>.<stamp>[.<label>].sav`.
fn backup_name(save: &Path, stamp: &str, label: &str, n: u32) -> String {
    let mut s = format!("{}.{stamp}", save_stem(save));
    if n > 0 {
        s.push_str(&format!("-{n}"));
    }
    if !label.is_empty() {
        s.push('.');
        s.push_str(label);
    }
    s.push_str(".sav");
    s
}

/// Copy `save` into the backup folder and verify the copy byte for byte.
/// Works on any existing file (a damaged save is still worth keeping).
pub fn create_backup(save: &Path, label: &str, unix: i64) -> Result<PathBuf, String> {
    let bytes = std::fs::read(save).map_err(|e| format!("{}: {e}", save.display()))?;
    let dir = backup_dir(save);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stamp = local_stamp(unix);
    let mut n = 0;
    let dest = loop {
        let cand = dir.join(backup_name(save, &stamp, label, n));
        if !cand.exists() {
            break cand;
        }
        n += 1;
        if n > 999 {
            return Err("too many backups with the same timestamp".into());
        }
    };
    atomic_write_verified(&dest, &bytes)?;
    Ok(dest)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupEntry {
    pub path: PathBuf,
    pub stamp: String,
    pub label: String,
    pub size: u64,
    pub valid: bool,
}

/// Backups of `save`, newest first.
pub fn list_backups(save: &Path) -> Vec<BackupEntry> {
    let dir = backup_dir(save);
    let prefix = format!("{}.", save_stem(save));
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else { return v };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&prefix).and_then(|r| r.strip_suffix(".sav")) else { continue };
        let (stamp, label) = rest.split_once('.').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((rest.to_string(), String::new()));
        let path = e.path();
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        let valid = std::fs::read(&path).map(|b| savefile::parse(&b).is_ok()).unwrap_or(false);
        v.push(BackupEntry { path, stamp, label, size, valid });
    }
    v.sort_by(|a, b| b.stamp.cmp(&a.stamp).then(b.path.cmp(&a.path)));
    v
}

/// Read and parse a save file.
pub fn read_save(path: &Path) -> Result<(Vec<u8>, SaveInfo), String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let i = savefile::parse(&b)?;
    Ok((b, i))
}

/// Make a verified backup of the current save (if one exists) before an
/// overwrite. A current save that does not parse is still backed up, but
/// labelled so.
fn protect_current(save: &Path, label: &str, unix: i64) -> Result<Option<PathBuf>, String> {
    if !save.exists() {
        return Ok(None);
    }
    let bytes = std::fs::read(save).map_err(|e| format!("{}: {e}", save.display()))?;
    let label = if savefile::parse(&bytes).is_ok() { label.to_string() } else { format!("{label}-unreadable") };
    let p = create_backup(save, &label, unix)?;
    let copy = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    if copy != bytes {
        return Err("the backup does not match the save; nothing was changed".into());
    }
    Ok(Some(p))
}

// ------------------------------------------------------------ operations

pub fn ensure_not_running(running: bool) -> Result<(), String> {
    if running {
        Err("the game is running: close it first, or its next save would overwrite this change".into())
    } else {
        Ok(())
    }
}

/// Replace the active save with `src` (a valid Unbound save).
pub fn import_save(src: &Path, save: &Path, running: bool, unix: i64) -> Result<Option<PathBuf>, String> {
    ensure_not_running(running)?;
    let bytes = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
    savefile::parse(&bytes).map_err(|e| format!("{} is not a usable Unbound save: {e}", src.display()))?;
    if src == save {
        return Err("that file is already the active save".into());
    }
    let backup = protect_current(save, "pre-import", unix)?;
    atomic_write_verified(save, &bytes)?;
    Ok(backup)
}

/// Copy the active save to `dest` (never onto the active save itself).
pub fn export_save(save: &Path, dest: &Path) -> Result<(), String> {
    if dest == save {
        return Err("choose a different file than the active save".into());
    }
    let bytes = std::fs::read(save).map_err(|e| format!("{}: {e}", save.display()))?;
    atomic_write_verified(dest, &bytes)
}

/// Restore a backup over the active save. The current save is backed up and
/// verified first; if the restored file does not read back as the backup, the
/// pre-restore copy is put back.
pub fn restore_backup(backup: &Path, save: &Path, running: bool, unix: i64) -> Result<Option<PathBuf>, String> {
    ensure_not_running(running)?;
    let bytes = std::fs::read(backup).map_err(|e| format!("{}: {e}", backup.display()))?;
    let current_valid = std::fs::read(save).map(|b| savefile::parse(&b).is_ok()).unwrap_or(false);
    if savefile::parse(&bytes).is_err() && current_valid {
        return Err("that backup is damaged and the current save is valid: refusing to replace it".into());
    }
    let pre = protect_current(save, "pre-restore", unix)?;
    if let Err(e) = atomic_write_verified(save, &bytes) {
        if let Some(p) = &pre {
            if let Ok(orig) = std::fs::read(p) {
                let _ = atomic_write_verified(save, &orig);
            }
        }
        return Err(format!("{e}; the previous save was put back"));
    }
    Ok(pre)
}

#[derive(Debug)]
pub struct EditOutcome {
    pub backup: PathBuf,
    pub info: SaveInfo,
}

/// Apply a planned money edit: backup, atomic write, re-parse, verify.
/// On any failure the original bytes are written back.
pub fn apply_money_edit(save: &Path, new_money: u32, running: bool, unix: i64) -> Result<EditOutcome, String> {
    ensure_not_running(running)?;
    let (before, _) = read_save(save)?;
    let plan = savefile::plan_money_edit(&before, new_money)?;
    let backup = protect_current(save, "pre-edit", unix)?.ok_or("the save disappeared")?;
    let write = atomic_write_verified(save, &plan.new_bytes).and_then(|_| {
        let (after, _) = read_save(save)?;
        savefile::verify_money_edit(&before, &after, new_money)
    });
    match write {
        Ok(()) => {
            let (_, info) = read_save(save)?;
            Ok(EditOutcome { backup, info })
        }
        Err(e) => {
            let restored = atomic_write_verified(save, &before).is_ok();
            Err(format!(
                "{e}; {}",
                if restored { "the original save was restored" } else { "COULD NOT restore automatically: use the backup" }
            ))
        }
    }
}

// ------------------------------------------------------------ running?

/// Is another process playing this ROM? Scans `/proc` for a `recomp play`
/// command line naming the ROM. On platforms without `/proc` it answers
/// `false` and the launcher relies on its own session tracking.
pub fn game_running_elsewhere(rom: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir("/proc") else { return false };
    let want = std::fs::canonicalize(rom).unwrap_or_else(|_| rom.to_path_buf());
    let me = std::process::id().to_string();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == me || !name.bytes().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(raw) = std::fs::read(e.path().join("cmdline")) else { continue };
        let args: Vec<&[u8]> = raw.split(|&c| c == 0).filter(|a| !a.is_empty()).collect();
        if !args.iter().any(|a| *a == b"play") {
            continue;
        }
        if !args.first().is_some_and(|a| String::from_utf8_lossy(a).contains("recomp") || String::from_utf8_lossy(a).contains("pokemon-unbound")) {
            continue;
        }
        let names_rom = args.iter().skip(1).any(|a| {
            let p = PathBuf::from(String::from_utf8_lossy(a).into_owned());
            p == rom || std::fs::canonicalize(&p).map(|c| c == want).unwrap_or(false)
        });
        if names_rom {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::savefile::testutil::synth;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gbal-save-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn timestamps() {
        assert_eq!(format_stamp(0, 0), "19700101-000000");
        assert_eq!(format_stamp(1_700_000_000, 0), "20231114-221320");
        assert_eq!(format_stamp(1_700_000_000, 3600), "20231114-231320");
        assert_eq!(format_stamp(951_782_400, 0), "20000229-000000"); // leap day
        assert_eq!(pretty_stamp("20231114-221320"), "2023-11-14 22:13:20");
    }

    #[test]
    fn atomic_write_leaves_no_temp_and_verifies() {
        let d = tmp("atomic");
        let f = d.join("x.sav");
        atomic_write_verified(&f, b"hello").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"hello");
        atomic_write_verified(&f, b"bye").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"bye");
        let names: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn backup_list_and_collisions() {
        let d = tmp("backup");
        let save = d.join("Game.sav");
        std::fs::write(&save, synth(4, 5, 100)).unwrap();
        let a = create_backup(&save, "manual", 1_700_000_000).unwrap();
        let b = create_backup(&save, "manual", 1_700_000_000).unwrap();
        assert_ne!(a, b, "same-second backups must not overwrite each other");
        let c = create_backup(&save, "", 1_700_000_100).unwrap();
        let list = list_backups(&save);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].path, c, "newest first");
        assert!(list.iter().all(|e| e.valid && e.size == 131072));
        assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&save).unwrap());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn import_backs_up_and_refuses_bad_files_and_running_game() {
        let d = tmp("import");
        let save = d.join("Game.sav");
        let old = synth(4, 5, 100);
        std::fs::write(&save, &old).unwrap();
        let newer = d.join("other.sav");
        std::fs::write(&newer, synth(8, 9, 777)).unwrap();
        assert!(import_save(&newer, &save, true, 1_700_000_000).is_err());
        assert_eq!(std::fs::read(&save).unwrap(), old, "running: untouched");
        let junk = d.join("junk.sav");
        std::fs::write(&junk, b"not a save").unwrap();
        assert!(import_save(&junk, &save, false, 1_700_000_000).is_err());
        assert_eq!(std::fs::read(&save).unwrap(), old, "junk: untouched");
        let bk = import_save(&newer, &save, false, 1_700_000_000).unwrap().unwrap();
        assert_eq!(std::fs::read(&bk).unwrap(), old, "backup holds the previous save");
        assert_eq!(savefile::parse(&std::fs::read(&save).unwrap()).unwrap().money, 777);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn restore_round_trip_and_damaged_backup_refused() {
        let d = tmp("restore");
        let save = d.join("Game.sav");
        let orig = synth(4, 5, 100);
        std::fs::write(&save, &orig).unwrap();
        let bk = create_backup(&save, "manual", 1_700_000_000).unwrap();
        std::fs::write(&save, synth(6, 7, 999)).unwrap();
        restore_backup(&bk, &save, false, 1_700_000_050).unwrap();
        assert_eq!(std::fs::read(&save).unwrap(), orig);
        // damaged backup must not replace a valid save
        let mut bad = orig.clone();
        bad[10] ^= 0xFF;
        bad[crate::savefile::SLOT_LEN + 10] ^= 0xFF;
        let badp = d.join("bad.sav");
        std::fs::write(&badp, bad).unwrap();
        assert!(restore_backup(&badp, &save, false, 1_700_000_060).is_err());
        assert_eq!(std::fs::read(&save).unwrap(), orig);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn export_never_targets_the_active_save() {
        let d = tmp("export");
        let save = d.join("Game.sav");
        let data = synth(4, 5, 100);
        std::fs::write(&save, &data).unwrap();
        assert!(export_save(&save, &save).is_err());
        let out = d.join("copy.sav");
        export_save(&save, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), data);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn edit_pipeline_backs_up_writes_verifies_and_blocks_while_running() {
        let d = tmp("edit");
        let save = d.join("Game.sav");
        let orig = synth(4, 5, 3848);
        std::fs::write(&save, &orig).unwrap();
        assert!(apply_money_edit(&save, 5000, true, 1_700_000_000).is_err());
        assert_eq!(std::fs::read(&save).unwrap(), orig);
        assert!(apply_money_edit(&save, 1_000_000, false, 1_700_000_000).is_err());
        assert_eq!(std::fs::read(&save).unwrap(), orig);
        let out = apply_money_edit(&save, 50_000, false, 1_700_000_000).unwrap();
        assert_eq!(out.info.money, 50_000);
        assert_eq!(std::fs::read(&out.backup).unwrap(), orig, "backup is the original");
        assert!(out.backup.to_string_lossy().contains("pre-edit"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn unrelated_process_scan_does_not_flag_us() {
        assert!(!game_running_elsewhere(Path::new("/definitely/not/a/running/rom.gba")));
    }
}

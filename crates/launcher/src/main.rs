//! Desktop entry point; Android enters through `android_main` in the lib.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result {
    // `gba-launcher --check-install`: no window; prints which runtime this
    // launcher would use and exits non-zero if it cannot run (release test).
    if std::env::args().nth(1).as_deref() == Some("--check-install") {
        std::process::exit(gba_launcher::check_install());
    }
    gba_launcher::run(gba_launcher::native_options())
}

#[cfg(target_os = "android")]
fn main() {}

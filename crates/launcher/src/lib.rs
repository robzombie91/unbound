//! gba-recomp frontend launcher: cartridge selection, input setup, A/V.
//!
//! One egui codebase for Linux/macOS/Windows (binary) and Android
//! (cdylib via the NativeActivity glue; build with the
//! `android-native-activity` feature).

mod app;
pub mod assets;
mod platform;
mod runtime;
mod savefile;
mod savestore;
mod screens;
mod style;
mod theme;

pub use app::LauncherApp;

pub fn native_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Unbound Launcher")
            .with_inner_size([1000.0, 720.0])
            .with_min_inner_size([760.0, 520.0])
            .with_icon(std::sync::Arc::new(assets::app_icon())),
        ..Default::default()
    }
}

/// Headless self-check behind `--check-install`: where the runtime is and
/// whether it answers. Exit code 0 = usable.
#[cfg(not(target_os = "android"))]
pub fn check_install() -> i32 {
    println!("gba-launcher {}", env!("CARGO_PKG_VERSION"));
    let bin = match platform::recomp_bin() {
        Ok(b) => b,
        Err(e) => {
            println!("runtime: {e}");
            return 1;
        }
    };
    println!("runtime: {}", bin.display());
    match platform::recomp_version() {
        Some(v) => {
            println!("runtime version: {v}");
            0
        }
        None => {
            println!("runtime version: unknown (the runtime did not answer `--version`)");
            1
        }
    }
}

pub fn run(options: eframe::NativeOptions) -> eframe::Result {
    eframe::run_native(
        "gba-launcher",
        options,
        Box::new(|cc| Ok(Box::new(LauncherApp::new(cc)))),
    )
}

/// Android entry point, called by the NativeActivity glue.
///
/// UNVERIFIED scaffolding: it compiles only for the Android target and has
/// not been exercised on a device yet (needs the NDK toolchain and an apk
/// wrapper; see docs/launcher.md).
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    let mut options = native_options();
    options.android_app = Some(app);
    let _ = run(options);
}

//! Application shell: left navigation, page area.

use eframe::egui::{self, CornerRadius, Rect, RichText, Vec2};

use crate::screens::{av::AvScreen, builds::BuildsScreen, home::HomeScreen, input::InputScreen, saves::SavesScreen};
use crate::style;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Saves,
    Builds,
    Storage,
    Settings,
}

impl Page {
    /// Only built pages can be opened; the rest are listed, dimmed.
    fn available(self) -> bool {
        matches!(self, Page::Home | Page::Saves | Page::Builds | Page::Settings)
    }

    fn label(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Saves => "Saves",
            Page::Builds => "Builds",
            Page::Storage => "Storage",
            Page::Settings => "Settings",
        }
    }
}

const PAGES: [Page; 5] = [Page::Home, Page::Saves, Page::Builds, Page::Storage, Page::Settings];

pub struct LauncherApp {
    page: Page,
    home: HomeScreen,
    saves: SavesScreen,
    builds: BuildsScreen,
    input: InputScreen,
    av: AvScreen,
    /// 0 controller, 1 audio, 2 video.
    settings_tab: usize,
}

impl LauncherApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        style::install(&cc.egui_ctx);
        let rt = crate::runtime::Runtime::new(
            crate::platform::recomp_bin().unwrap_or_else(|_| "recomp".into()),
            crate::platform::gamedb_path(),
        );
        Self {
            // GBA_LAUNCHER_PAGE=saves|settings opens that page first (a dev aid
            // for screenshots and tests); anything else starts on Home.
            page: match std::env::var("GBA_LAUNCHER_PAGE").as_deref() {
                Ok("saves") => Page::Saves,
                Ok("builds") => Page::Builds,
                Ok("settings") => Page::Settings,
                _ => Page::Home,
            },
            home: HomeScreen::new(rt),
            saves: SavesScreen::new(),
            builds: BuildsScreen::new(),
            input: InputScreen::new(),
            av: AvScreen::new(),
            settings_tab: 0,
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, style::SIDEBAR);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(14.0, 18.0))));
        child.label(RichText::new("Unbound").size(22.0).strong().color(style::TEXT));
        child.label(RichText::new("Launcher").size(13.0).color(style::MUTED));
        child.add_space(18.0);
        for p in PAGES {
            if style::nav_item(&mut child, p.label(), self.page == p, p.available()).clicked() {
                self.page = p;
            }
        }
        child.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.label(
                RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .size(11.0)
                    .color(style::MUTED),
            );
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        style::page_header(ui, "Settings", "Controller, audio and video options.");
        self.settings_tab = style::segmented(ui, &["Controller", "Audio", "Video"], self.settings_tab);
        ui.add_space(6.0);
        match self.settings_tab {
            0 => self.input.ui(ui),
            1 => self.av.audio_ui(ui),
            _ => self.av.video_ui(ui),
        }
    }
}

impl eframe::App for LauncherApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.home.tick(ui.ctx());
        let full = ui.max_rect();
        ui.painter().rect_filled(full, CornerRadius::ZERO, style::BG);
        let nav = Rect::from_min_size(full.min, Vec2::new(200.0, full.height()));
        let body = Rect::from_min_max(full.min + Vec2::new(200.0 + 28.0, 12.0), full.max - Vec2::new(28.0, 12.0));
        self.sidebar(ui, nav);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body));
        inner.shrink_clip_rect(body);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut inner, |ui| match self.page {
                Page::Settings => self.settings(ui),
                Page::Builds => self.builds.ui(ui, &mut self.home),
                Page::Saves => {
                    let target = self.home.save_target();
                    let running = self.home.game_running();
                    self.saves.ui(ui, target, running);
                }
                _ => self.home.ui(ui),
            });
    }
}

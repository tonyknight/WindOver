#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(unexpected_cfgs, dead_code, float_literal_f32_fallback)]

mod model;
mod platform;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect as ERect,
    Response, RichText, Sense, Stroke, Vec2,
};
use serde::{Deserialize, Serialize};

use model::{
    arrange_frame, display_for_window, move_to_display, next_display, target_display, Action,
    Direction, Display, ResizeMode, Shortcut,
};
use platform::{HotkeyManager, ManagedWindow};

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

const BG: Color32 = Color32::from_rgb(10, 13, 19);
const SURFACE: Color32 = Color32::from_rgb(18, 23, 34);
const SURFACE_2: Color32 = Color32::from_rgb(23, 30, 43);
const SURFACE_3: Color32 = Color32::from_rgb(30, 39, 55);
const BORDER: Color32 = Color32::from_rgb(37, 48, 65);
const TEXT: Color32 = Color32::from_rgb(237, 242, 247);
const MUTED: Color32 = Color32::from_rgb(139, 151, 168);
const FAINT: Color32 = Color32::from_rgb(94, 107, 124);
const ACCENT: Color32 = Color32::from_rgb(94, 234, 212);
const ACCENT_DIM: Color32 = Color32::from_rgb(45, 212, 191);
const AMBER: Color32 = Color32::from_rgb(251, 191, 36);
const RED: Color32 = Color32::from_rgb(248, 113, 113);
const GREEN: Color32 = Color32::from_rgb(52, 211, 153);
const TRANSPARENT: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 0);

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    resize_mode: ResizeMode,
    #[serde(default = "yes")]
    keep_visible: bool,
    #[serde(default)]
    shortcuts: Vec<(Action, Shortcut)>,
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self {
            resize_mode: ResizeMode::Logical,
            keep_visible: true,
            shortcuts: Action::ALL
                .iter()
                .map(|a| (*a, a.default_shortcut()))
                .collect(),
        }
    }
}

fn normalized_config(mut cfg: ConfigFile) -> ConfigFile {
    for action in Action::ALL {
        if !cfg.shortcuts.iter().any(|(a, _)| *a == action) {
            cfg.shortcuts.push((action, action.default_shortcut()));
        }
    }
    cfg.shortcuts.sort_by_key(|(a, _)| {
        Action::ALL
            .iter()
            .position(|x| x == a)
            .unwrap_or(usize::MAX)
    });
    cfg
}

fn load_config() -> ConfigFile {
    let path = platform::config_path();
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<ConfigFile>(&text) {
            return normalized_config(cfg);
        }
    }
    ConfigFile::default()
}

fn save_config(cfg: &ConfigFile) -> Result<(), String> {
    let path = platform::config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create settings folder: {e}"))?;
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| format!("Cannot encode settings: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("Cannot write settings: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("Cannot save settings: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Small app types
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Control,
    Shortcuts,
    Settings,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetMode {
    Active,
    Pinned,
}

#[derive(Clone)]
struct WindowSnapshot {
    pid: i32,
    cg_id: u32,
    app: String,
    title: String,
    frame: model::Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusKind {
    Info,
    Good,
    Bad,
}

struct Status {
    text: String,
    kind: StatusKind,
    at: Instant,
}

struct RestoreFrame {
    pid: i32,
    cg_id: u32,
    frame: model::Rect,
    label: String,
}

struct ScreenshotJob {
    path: PathBuf,
    requested: bool,
    done: bool,
}

struct WindOverApp {
    displays: Vec<Display>,
    windows: Vec<ManagedWindow>,
    selected: Option<(i32, u32)>,
    target_mode: TargetMode,
    current: Option<WindowSnapshot>,
    last_external: Option<(i32, String)>,

    resize_mode: ResizeMode,
    keep_visible: bool,
    shortcuts: Vec<(Action, Shortcut)>,
    recording: Option<Action>,

    hotkeys: HotkeyManager,
    hotkey_errors: Vec<String>,

    tab: Tab,
    trusted: bool,
    start_at_login: bool,
    last_frame: Option<RestoreFrame>,
    status: Option<Status>,

    last_external_check: Instant,
    last_window_refresh: Instant,
    last_display_refresh: Instant,
    last_trust_check: Instant,
    last_action: Option<(Action, Instant)>,

    screenshot: Option<ScreenshotJob>,
    frame_count: u64,
    window_visible: bool,
    initial_hide: bool,
}

impl WindOverApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        screenshot: Option<PathBuf>,
        initial_external: Option<(i32, String)>,
        start_hidden: bool,
    ) -> Self {
        install_style(&cc.egui_ctx);
        platform::set_window_visible(!start_hidden);
        if screenshot.is_none() {
            platform::set_activation_policy(!start_hidden);
        }

        let cfg = load_config();
        platform::set_menubar_settings(cfg.resize_mode, cfg.keep_visible);
        let mut hotkeys = HotkeyManager::new();
        let bindings: Vec<(Action, Shortcut)> = cfg.shortcuts.clone();
        let hotkey_errors = if screenshot.is_none() {
            let errors = hotkeys.register(&bindings);
            for e in &errors {
                eprintln!("HOTKEY: {e}");
            }
            errors
        } else {
            Vec::new()
        };

        let displays = platform::displays();
        let trusted = platform::is_trusted();
        let last_external = initial_external.or_else(platform::frontmost_external_app);
        let is_screenshot = screenshot.is_some();
        let mut app = Self {
            displays,
            windows: Vec::new(),
            selected: None,
            target_mode: TargetMode::Active,
            current: None,
            last_external,
            resize_mode: cfg.resize_mode,
            keep_visible: cfg.keep_visible,
            shortcuts: cfg.shortcuts,
            recording: None,
            hotkeys,
            hotkey_errors,
            tab: match std::env::var("WINDOVER_TAB").unwrap_or_default().as_str() {
                "shortcuts" => Tab::Shortcuts,
                "settings" => Tab::Settings,
                "about" => Tab::About,
                _ => Tab::Control,
            },
            trusted,
            start_at_login: platform::login_item_enabled(),
            last_frame: None,
            status: None,
            last_external_check: Instant::now(),
            last_window_refresh: Instant::now() - Duration::from_secs(10),
            last_display_refresh: Instant::now() - Duration::from_secs(10),
            last_trust_check: Instant::now(),
            last_action: None,
            screenshot: screenshot.map(|path| ScreenshotJob {
                path,
                requested: false,
                done: false,
            }),
            frame_count: 0,
            window_visible: !start_hidden,
            initial_hide: start_hidden,
        };
        app.refresh_all();
        if !is_screenshot {
            platform::install_status_item();
        }
        if start_hidden {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
            platform::hide_main_window();
        }
        app
    }

    fn refresh_all(&mut self) {
        self.displays = platform::displays();
        self.trusted = platform::is_trusted();
        self.windows = platform::list_windows();
        self.last_window_refresh = Instant::now();
        self.last_display_refresh = Instant::now();
        self.last_trust_check = Instant::now();
        self.refresh_current();
        if let Some(sel) = self.selected {
            if !self.windows.iter().any(|w| (w.pid, w.cg_id) == sel) {
                self.selected = None;
            }
        }
        if self.selected.is_none() {
            self.selected = self.windows.first().map(|w| (w.pid, w.cg_id));
        }
    }

    fn refresh_current(&mut self) {
        self.current = self
            .last_external
            .as_ref()
            .and_then(|(pid, _)| platform::active_window(*pid))
            .map(|w| WindowSnapshot {
                pid: w.pid,
                cg_id: w.cg_id,
                app: w.app.clone(),
                title: w.title.clone(),
                frame: w.frame,
            });
    }

    fn shortcut_for(&self, action: Action) -> Shortcut {
        self.shortcuts
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    }

    fn set_status(&mut self, kind: StatusKind, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            kind,
            at: Instant::now(),
        });
    }

    fn save_settings(&mut self) {
        platform::set_menubar_settings(self.resize_mode, self.keep_visible);
        let cfg = ConfigFile {
            resize_mode: self.resize_mode,
            keep_visible: self.keep_visible,
            shortcuts: self.shortcuts.clone(),
        };
        if let Err(e) = save_config(&cfg) {
            self.set_status(StatusKind::Bad, e);
        }
    }

    fn re_register_hotkeys(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let bindings = self.shortcuts.clone();
        self.hotkey_errors = self.hotkeys.register(&bindings);
    }

    fn display_of_window(&self, frame: model::Rect) -> Option<usize> {
        display_for_window(frame, &self.displays)
    }

    fn target_snapshot(&self) -> Option<WindowSnapshot> {
        match self.target_mode {
            TargetMode::Active => self.current.clone(),
            TargetMode::Pinned => self.selected.and_then(|(pid, cg)| {
                self.windows
                    .iter()
                    .find(|w| (w.pid, w.cg_id) == (pid, cg))
                    .map(|w| WindowSnapshot {
                        pid: w.pid,
                        cg_id: w.cg_id,
                        app: w.app.clone(),
                        title: w.title.clone(),
                        frame: w.frame,
                    })
            }),
        }
    }

    fn perform_action(&mut self, action: Action) {
        if let Some((last, at)) = self.last_action {
            if last == action && at.elapsed() < Duration::from_millis(180) {
                return;
            }
        }
        self.last_action = Some((action, Instant::now()));

        if self.displays.is_empty() {
            self.set_status(StatusKind::Bad, "No displays were found.");
            return;
        }

        if action == Action::Restore {
            self.restore_last_frame();
            return;
        }

        let snapshot = match self.target_snapshot() {
            Some(s) => s,
            None => {
                self.set_status(
                    StatusKind::Bad,
                    "No active window found. Click a window in the list to pin it.",
                );
                return;
            }
        };

        let source_idx = match self.display_of_window(snapshot.frame) {
            Some(i) => i,
            None => {
                self.set_status(StatusKind::Bad, "That window is not on a known display.");
                return;
            }
        };

        let can_resize = match self.target_mode {
            TargetMode::Active => platform::active_window(snapshot.pid)
                .map(|w| w.can_resize())
                .unwrap_or(true),
            TargetMode::Pinned => self
                .windows
                .iter()
                .find(|w| (w.pid, w.cg_id) == (snapshot.pid, snapshot.cg_id))
                .map(|w| w.can_resize())
                .unwrap_or(true),
        };
        let effective_mode = if can_resize {
            self.resize_mode
        } else {
            ResizeMode::Logical
        };

        let new_frame = if let Some(dir) = action.direction() {
            let target_idx = match target_display(source_idx, dir, &self.displays) {
                Some(i) => i,
                None => {
                    self.set_status(StatusKind::Info, "No other display is available.");
                    return;
                }
            };
            move_to_display(
                snapshot.frame,
                &self.displays[source_idx],
                &self.displays[target_idx],
                effective_mode,
                self.keep_visible,
            )
        } else if matches!(action, Action::NextDisplay | Action::PreviousDisplay) {
            let target_idx = match next_display(source_idx, &self.displays, action == Action::NextDisplay) {
                Some(i) => i,
                None => {
                    self.set_status(StatusKind::Info, "No other display is available.");
                    return;
                }
            };
            move_to_display(
                snapshot.frame,
                &self.displays[source_idx],
                &self.displays[target_idx],
                ResizeMode::Logical,
                self.keep_visible,
            )
        } else {
            match arrange_frame(action, snapshot.frame, &self.displays[source_idx]) {
                Some(f) => f,
                None => return,
            }
        };

        let window = match self.target_mode {
            TargetMode::Active => platform::active_window(snapshot.pid),
            TargetMode::Pinned => self
                .windows
                .iter()
                .find(|w| (w.pid, w.cg_id) == (snapshot.pid, snapshot.cg_id))
                .map(|_| ())
                .and_then(|_| None),
        };

        let result = if let Some(win) = &window {
            win.apply_frame(new_frame)
        } else {
            // Pinned windows live in self.windows.
            let idx = self
                .windows
                .iter()
                .position(|w| (w.pid, w.cg_id) == (snapshot.pid, snapshot.cg_id));
            if let Some(idx) = idx {
                let res = self.windows[idx].apply_frame(new_frame);
                match res {
                    Ok(resized) => {
                        self.windows[idx].frame = new_frame;
                        self.selected = Some((snapshot.pid, snapshot.cg_id));
                        self.set_status(
                            StatusKind::Good,
                            if resized {
                                format!("{} — {} × {}", action.short(), new_frame.w.round(), new_frame.h.round())
                            } else {
                                format!("{} — moved (window cannot resize)", action.short())
                            },
                        );
                        self.last_frame = Some(RestoreFrame {
                            pid: snapshot.pid,
                            cg_id: snapshot.cg_id,
                            frame: snapshot.frame,
                            label: snapshot.title.clone(),
                        });
                    }
                    Err(e) => self.set_status(StatusKind::Bad, e),
                }
                return;
            }
            Err("That window is no longer open.".to_string())
        };

        match result {
            Ok(resized) => {
                self.last_frame = Some(RestoreFrame {
                    pid: snapshot.pid,
                    cg_id: snapshot.cg_id,
                    frame: snapshot.frame,
                    label: snapshot.title.clone(),
                });
                let target_name = self
                    .display_of_window(new_frame)
                    .map(|i| self.displays[i].name().to_string())
                    .unwrap_or_else(|| "the display".to_string());
                self.set_status(
                    StatusKind::Good,
                    if action.direction().is_some() || matches!(action, Action::NextDisplay | Action::PreviousDisplay) {
                        format!("Moved to {} — {}", target_name, if resized { "resized" } else { "position only" })
                    } else if action == Action::Maximize || action == Action::FillScreen {
                        format!("{} on {}", action.short(), target_name)
                    } else {
                        format!("{} on {}", action.short(), target_name)
                    },
                );
                self.refresh_current();
            }
            Err(e) => self.set_status(StatusKind::Bad, e),
        }
    }

    fn restore_last_frame(&mut self) {
        let Some(saved) = self.last_frame.take() else {
            self.set_status(StatusKind::Info, "Nothing to restore yet.");
            return;
        };
        let found = self
            .windows
            .iter()
            .position(|w| (w.pid, w.cg_id) == (saved.pid, saved.cg_id));
        if let Some(idx) = found {
            match self.windows[idx].apply_frame(saved.frame) {
                Ok(_) => {
                    self.windows[idx].frame = saved.frame;
                    self.selected = Some((saved.pid, saved.cg_id));
                    self.set_status(StatusKind::Good, format!("Restored {}", saved.label));
                }
                Err(e) => {
                    self.last_frame = Some(saved);
                    self.set_status(StatusKind::Bad, e);
                }
            }
        } else if let Some(win) = platform::active_window(saved.pid) {
            match win.apply_frame(saved.frame) {
                Ok(_) => self.set_status(StatusKind::Good, format!("Restored {}", saved.label)),
                Err(e) => {
                    self.last_frame = Some(saved);
                    self.set_status(StatusKind::Bad, e);
                }
            }
        } else {
            self.last_frame = Some(saved);
            self.set_status(StatusKind::Bad, "That window is no longer open.");
        }
    }

    // -- update loop --------------------------------------------------------

    fn tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();

        if let Some(tab) = platform::take_requested_tab() {
            self.tab = match tab {
                1 => Tab::Shortcuts,
                2 => Tab::Settings,
                3 => Tab::About,
                _ => Tab::Control,
            };
            self.window_visible = true;
            platform::set_window_visible(true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.refresh_all();
        }

        if now.duration_since(self.last_external_check) > Duration::from_millis(700) {
            self.last_external_check = now;
            if let Some((pid, name)) = platform::frontmost_external_app() {
                let changed = self
                    .last_external
                    .as_ref()
                    .map(|(p, _)| *p != pid)
                    .unwrap_or(true);
                if changed {
                    self.last_external = Some((pid, name));
                    self.refresh_current();
                }
            }
        }

        if now.duration_since(self.last_trust_check) > Duration::from_secs(2) {
            self.last_trust_check = now;
            let trusted = platform::is_trusted();
            if trusted != self.trusted {
                self.trusted = trusted;
                self.refresh_all();
            }
        }

        if self.trusted && now.duration_since(self.last_window_refresh) > Duration::from_secs(3) {
            self.windows = platform::list_windows();
            self.last_window_refresh = now;
            if let Some(sel) = self.selected {
                if !self.windows.iter().any(|w| (w.pid, w.cg_id) == sel) {
                    self.selected = self.windows.first().map(|w| (w.pid, w.cg_id));
                }
            } else {
                self.selected = self.windows.first().map(|w| (w.pid, w.cg_id));
            }
            self.refresh_current();
        }

        if now.duration_since(self.last_display_refresh) > Duration::from_secs(4) {
            self.displays = platform::displays();
            self.last_display_refresh = now;
        }

        if let Some(status) = &self.status {
            if status.at.elapsed() > Duration::from_secs(9) {
                self.status = None;
            }
        }

        // Global hotkeys are collected by the Carbon callback.
        for action in self.hotkeys.poll() {
            self.perform_action(action);
        }

        // Local fallback while the panel has focus.
        let events = ctx.input(|i| i.events.clone());
        if self.recording.is_none() {
            for event in events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    if let Some((code, _)) = key_code_for(key) {
                        for action in Action::ALL {
                            let sc = self.shortcut_for(action);
                            if sc.is_set()
                                && sc.key_code == code
                                && sc.ctrl == modifiers.ctrl
                                && sc.alt == modifiers.alt
                                && sc.shift == modifiers.shift
                                && sc.cmd == modifiers.command
                                && sc.has_modifier()
                            {
                                self.perform_action(action);
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.screenshot else {
            return;
        };
        if job.done {
            return;
        }
        if !job.requested && self.frame_count >= 120 {
            job.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        if job.requested {
            let image = ctx.input(|i| {
                i.events.iter().find_map(|e| {
                    if let egui::Event::Screenshot { image, .. } = e {
                        Some(image.clone())
                    } else {
                        None
                    }
                })
            });
            if let Some(image) = image {
                let path = job.path.clone();
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                let saved = image::save_buffer(
                    &path,
                    image.as_raw(),
                    image.size[0] as u32,
                    image.size[1] as u32,
                    image::ColorType::Rgba8,
                );
                match saved {
                    Ok(()) => {
                        println!("SCREENSHOT_SAVED {}", path.display());
                        job.done = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(e) => {
                        eprintln!("SCREENSHOT_ERROR {e}");
                        job.done = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        } else if self.frame_count > 420 {
            eprintln!("SCREENSHOT_ERROR timed out waiting for the window");
            job.done = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for WindOverApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_count += 1;

        if self.initial_hide {
            self.initial_hide = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            platform::hide_main_window();
            self.window_visible = false;
            platform::set_window_visible(false);
        }

        if self.screenshot.is_none() {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.window_visible = false;
                platform::set_window_visible(false);
                platform::set_activation_policy(false);
                return;
            }
            let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
            platform::set_window_visible(self.window_visible && !minimized);
        }

        self.tick(ctx);

        if self.screenshot.is_some() {
            ctx.request_repaint();
        } else if self.window_visible {
            ctx.request_repaint_after(Duration::from_millis(40));
        }

        self.top_bar(ctx);
        self.tab_bar(ctx);
        self.central(ctx);
        self.recording_overlay(ctx);
        self.handle_screenshot(ctx);
    }
}

// ---------------------------------------------------------------------------
// Style and helpers
// ---------------------------------------------------------------------------

fn install_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE_2;
    visuals.extreme_bg_color = SURFACE;
    visuals.faint_bg_color = SURFACE_2;
    visuals.override_text_color = Some(TEXT);
    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.bg_fill = SURFACE_2;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = SURFACE_3;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DIM);
    visuals.widgets.active.bg_fill = SURFACE_3;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.hyperlink_color = ACCENT;
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.text_styles = [
        (egui::TextStyle::Heading, FontId::proportional(24.0)),
        (egui::TextStyle::Body, FontId::proportional(13.5)),
        (egui::TextStyle::Button, FontId::proportional(13.0)),
        (egui::TextStyle::Small, FontId::proportional(11.0)),
        (egui::TextStyle::Monospace, FontId::monospace(12.0)),
    ]
    .into();
    ctx.set_style(style);
}

fn app_icon() -> egui::IconData {
    let size = 64usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) * 4;
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let bg = rounded_rect_sdf(fx, fy, 0.0, 0.0, 64.0, 64.0, 14.0);
            if bg > 0.0 {
                let mut c = [13.0, 18.0, 26.0];
                // two overlapping window shapes
                let a = rounded_rect_sdf(fx, fy, 11.0, 19.0, 30.0, 25.0, 5.0);
                let b = rounded_rect_sdf(fx, fy, 23.0, 12.0, 30.0, 25.0, 5.0);
                if a > 0.0 && b <= 0.0 {
                    c = [45.0, 212.0, 191.0];
                }
                if b > 0.0 {
                    c = [94.0, 234.0, 212.0];
                }
                if b > 0.0 {
                    let border = rounded_rect_border(fx, fy, 23.0, 12.0, 30.0, 25.0, 5.0, 1.6);
                    if border > 0.0 {
                        c = [10.0, 13.0, 19.0];
                    }
                }
                rgba[i] = c[0] as u8;
                rgba[i + 1] = c[1] as u8;
                rgba[i + 2] = c[2] as u8;
                rgba[i + 3] = 255;
            }
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

fn rounded_rect_sdf(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let cx = (x + w / 2.0).max(0.0);
    let cy = (y + h / 2.0).max(0.0);
    let qx = (px - cx).abs() - (w / 2.0 - r);
    let qy = (py - cy).abs() - (h / 2.0 - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    -(outside + inside - r)
}

fn rounded_rect_border(
    px: f32,
    py: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    t: f32,
) -> f32 {
    let d = rounded_rect_sdf(px, py, x, y, w, h, r);
    if d.abs() <= t {
        1.0
    } else {
        0.0
    }
}

fn panel_card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn card_title(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(15.5).strong().color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !subtitle.is_empty() {
                ui.label(RichText::new(subtitle).size(11.0).color(FAINT));
            }
        });
    });
}

fn accent_button(ui: &mut egui::Ui, text: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    let fill = lerp_color(ACCENT_DIM, ACCENT, hover);
    ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(13.0),
        Color32::from_rgb(8, 20, 22),
    );
    resp
}

fn ghost_button(ui: &mut egui::Ui, text: &str) -> Response {
    let w = ui.available_width();
    ghost_button_size(ui, text, w)
}

fn ghost_button_size(ui: &mut egui::Ui, text: &str, width: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(9),
        lerp_color(SURFACE_2, SURFACE_3, hover),
    );
    ui.painter()
        .rect_stroke(rect, CornerRadius::same(9), Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(12.5),
        TEXT,
    );
    resp
}

fn keycap(ui: &mut egui::Ui, text: &str, recording: bool) -> Response {
    let w = 132.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    let fill = if recording {
        ACCENT.gamma_multiply(0.18)
    } else {
        lerp_color(SURFACE_2, SURFACE_3, hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, if recording { ACCENT } else { BORDER }),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        if recording { "Press keys…" } else { text },
        FontId::proportional(12.0),
        if recording { ACCENT } else { TEXT },
    );
    resp
}

fn switch(ui: &mut egui::Ui, on: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), Sense::click());
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = lerp_color(SURFACE_3, ACCENT_DIM, t);
    ui.painter().rect_filled(rect, CornerRadius::same(11), track);
    let cx = rect.left() + 11.0 + (rect.width() - 22.0) * t;
    ui.painter().circle_filled(
        Pos2::new(cx, rect.center().y),
        8.0,
        if *on { Color32::from_rgb(8, 20, 22) } else { MUTED },
    );
    if resp.clicked() {
        *on = !*on;
    }
    resp
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_premultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t) as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t) as u8,
    )
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(11.0),
        color,
    );
    let size = Vec2::new(galley.size().x + 18.0, 24.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), color.gamma_multiply(0.14));
    ui.painter()
        .rect_stroke(rect, CornerRadius::same(12), Stroke::new(1.0, color.gamma_multiply(0.5)), egui::StrokeKind::Inside);
    ui.painter().galley(
        Pos2::new(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
}

fn small_text(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).color(MUTED));
}

fn key_code_for(key: egui::Key) -> Option<(u32, &'static str)> {
    use egui::Key::*;
    Some(match key {
        ArrowLeft => (123, "ArrowLeft"),
        ArrowRight => (124, "ArrowRight"),
        ArrowDown => (125, "ArrowDown"),
        ArrowUp => (126, "ArrowUp"),
        A => (0, "A"),
        S => (1, "S"),
        D => (2, "D"),
        F => (3, "F"),
        H => (4, "H"),
        G => (5, "G"),
        Z => (6, "Z"),
        X => (7, "X"),
        C => (8, "C"),
        V => (9, "V"),
        B => (11, "B"),
        Q => (12, "Q"),
        W => (13, "W"),
        E => (14, "E"),
        R => (15, "R"),
        Y => (16, "Y"),
        T => (17, "T"),
        Num1 => (18, "1"),
        Num2 => (19, "2"),
        Num3 => (20, "3"),
        Num4 => (21, "4"),
        Num6 => (22, "6"),
        Num5 => (23, "5"),
        Num9 => (25, "9"),
        Num7 => (26, "7"),
        Num8 => (28, "8"),
        Num0 => (29, "0"),
        O => (31, "O"),
        U => (32, "U"),
        I => (34, "I"),
        P => (35, "P"),
        Enter => (36, "Return"),
        L => (37, "L"),
        J => (38, "J"),
        K => (40, "K"),
        N => (45, "N"),
        M => (46, "M"),
        Space => (49, "Space"),
        Escape => (53, "Escape"),
        Tab => (48, "Tab"),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// UI: top bar and tabs
// ---------------------------------------------------------------------------

impl WindOverApp {
    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top")
            .exact_height(64.0)
            .frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(22, 11)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                    draw_logo(ui.painter(), rect);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("WindOver").size(19.0).strong().color(TEXT));
                        ui.label(
                            RichText::new("Window control for every display")
                                .size(11.5)
                                .color(MUTED),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let refresh = icon_text_button(ui, "Refresh", Icon::Refresh);
                        if refresh.clicked() {
                            self.refresh_all();
                            self.set_status(StatusKind::Info, "Window list refreshed.");
                        }
                        ui.add_space(6.0);
                        if self.trusted {
                            pill(ui, "Window control ready", GREEN);
                        } else {
                            pill(ui, "Permission needed", AMBER);
                        }
                    });
                });
            });
    }

    fn tab_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("tabs")
            .exact_height(44.0)
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(18, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (Tab::Control, "Control"),
                        (Tab::Shortcuts, "Shortcuts"),
                        (Tab::Settings, "Settings"),
                        (Tab::About, "About"),
                    ] {
                        if tab_button(ui, label, self.tab == tab).clicked() {
                            self.tab = tab;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((pid, name)) = &self.last_external {
                            let _ = pid;
                            ui.label(
                                RichText::new(format!("Last app: {name}"))
                                    .size(11.0)
                                    .color(FAINT),
                            );
                        }
                    });
                });
            });
    }

    fn central(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(22, 12)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        Tab::Control => self.control_tab(ui),
                        Tab::Shortcuts => self.shortcuts_tab(ui),
                        Tab::Settings => self.settings_tab(ui),
                        Tab::About => self.about_tab(ui),
                    });
            });
    }
}

fn draw_logo(painter: &egui::Painter, rect: ERect) {
    painter.rect_filled(rect, CornerRadius::same(10), SURFACE_2);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );
    let a = ERect::from_min_size(rect.min + Vec2::new(6.0, 15.0), Vec2::new(16.0, 13.0));
    let b = ERect::from_min_size(rect.min + Vec2::new(13.0, 8.0), Vec2::new(16.0, 13.0));
    painter.rect_filled(a, CornerRadius::same(3), ACCENT_DIM);
    painter.rect_filled(b, CornerRadius::same(3), ACCENT);
    painter.rect_stroke(
        b,
        CornerRadius::same(3),
        Stroke::new(1.5, BG),
        egui::StrokeKind::Inside,
    );
}

fn tab_button(ui: &mut egui::Ui, label: &str, active: bool) -> Response {
    let w = 94.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    if active {
        ui.painter().rect_filled(
            ERect::from_min_size(
                Pos2::new(rect.left() + 8.0, rect.bottom() - 2.0),
                Vec2::new(rect.width() - 16.0, 2.0),
            ),
            CornerRadius::same(1),
            ACCENT,
        );
    }
    let color = if active {
        TEXT
    } else if hover > 0.5 {
        TEXT
    } else {
        MUTED
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        color,
    );
    resp
}

// ---------------------------------------------------------------------------
// UI: control tab
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Icon {
    Refresh,
    Display,
    Window,
    Arrow(Direction),
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    Maximize,
    Center,
    Fill,
    Next,
    Previous,
    Restore,
    Settings,
    Keyboard,
    Info,
    Check,
    Warning,
    External,
}

fn icon_text_button(ui: &mut egui::Ui, text: &str, icon: Icon) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(12.0), TEXT);
    let w = galley.size().x + 44.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(8), lerp_color(SURFACE, SURFACE_2, hover));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );
    let icon_rect = ERect::from_center_size(
        Pos2::new(rect.left() + 17.0, rect.center().y),
        Vec2::splat(15.0),
    );
    draw_icon(ui.painter(), icon_rect, icon, MUTED);
    ui.painter().text(
        Pos2::new(rect.left() + 30.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(12.0),
        TEXT,
    );
    resp
}

fn draw_icon(painter: &egui::Painter, rect: ERect, icon: Icon, color: Color32) {
    let stroke = Stroke::new(1.4, color);
    let r = CornerRadius::same(3);
    match icon {
        Icon::Refresh => {
            let c = rect.center();
            let radius = rect.width() * 0.34;
            let mut pts = Vec::new();
            for i in 0..28 {
                let a = -2.2 + i as f32 * 0.18;
                pts.push(Pos2::new(c.x + a.cos() * radius, c.y + a.sin() * radius));
            }
            painter.add(egui::Shape::line(pts, stroke));
            painter.line_segment(
                [
                    Pos2::new(rect.right() - 3.0, rect.top() + 5.0),
                    Pos2::new(rect.right() - 1.0, rect.top() + 1.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(rect.right() - 1.0, rect.top() + 1.0),
                    Pos2::new(rect.right() - 5.0, rect.top() + 1.0),
                ],
                stroke,
            );
        }
        Icon::Display => {
            painter.rect_stroke(rect.shrink(2.0), r, stroke, egui::StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(rect.center().x, rect.bottom() - 2.0),
                    Pos2::new(rect.center().x, rect.bottom() - 5.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(rect.center().x - 4.0, rect.bottom() - 5.0),
                    Pos2::new(rect.center().x + 4.0, rect.bottom() - 5.0),
                ],
                stroke,
            );
        }
        Icon::Window => {
            let a = ERect::from_min_size(rect.min + Vec2::new(0.0, 3.0), Vec2::new(11.0, 9.0));
            let b = ERect::from_min_size(rect.min + Vec2::new(3.0, 0.0), Vec2::new(11.0, 9.0));
            painter.rect_stroke(a, r, stroke, egui::StrokeKind::Inside);
            painter.rect_filled(b, r, color.gamma_multiply(0.22));
            painter.rect_stroke(b, r, stroke, egui::StrokeKind::Inside);
        }
        Icon::Arrow(dir) => {
            let c = rect.center();
            let (a, b) = match dir {
                Direction::Left => (Pos2::new(c.x + 5.0, c.y), Pos2::new(c.x - 5.0, c.y)),
                Direction::Right => (Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)),
                Direction::Up => (Pos2::new(c.x, c.y + 5.0), Pos2::new(c.x, c.y - 5.0)),
                Direction::Down => (Pos2::new(c.x, c.y - 5.0), Pos2::new(c.x, c.y + 5.0)),
            };
            painter.line_segment([a, b], stroke);
            let tip = b;
            let back = match dir {
                Direction::Left => Pos2::new(tip.x + 4.0, tip.y - 3.5),
                Direction::Right => Pos2::new(tip.x - 4.0, tip.y - 3.5),
                Direction::Up => Pos2::new(tip.x - 3.5, tip.y + 4.0),
                Direction::Down => Pos2::new(tip.x - 3.5, tip.y - 4.0),
            };
            painter.line_segment([tip, back], stroke);
            let back2 = match dir {
                Direction::Left => Pos2::new(tip.x + 4.0, tip.y + 3.5),
                Direction::Right => Pos2::new(tip.x - 4.0, tip.y + 3.5),
                Direction::Up => Pos2::new(tip.x + 3.5, tip.y + 4.0),
                Direction::Down => Pos2::new(tip.x + 3.5, tip.y - 4.0),
            };
            painter.line_segment([tip, back2], stroke);
        }
        Icon::LeftHalf | Icon::RightHalf | Icon::TopHalf | Icon::BottomHalf => {
            let box_rect = rect.shrink(2.0);
            painter.rect_stroke(box_rect, r, stroke, egui::StrokeKind::Inside);
            let fill = ACCENT.gamma_multiply(0.42);
            let half = match icon {
                Icon::LeftHalf => ERect::from_min_max(
                    box_rect.min,
                    Pos2::new(box_rect.center().x, box_rect.bottom()),
                ),
                Icon::RightHalf => ERect::from_min_max(
                    Pos2::new(box_rect.center().x, box_rect.top()),
                    box_rect.max,
                ),
                Icon::TopHalf => ERect::from_min_max(
                    box_rect.min,
                    Pos2::new(box_rect.right(), box_rect.center().y),
                ),
                _ => ERect::from_min_max(
                    Pos2::new(box_rect.left(), box_rect.center().y),
                    box_rect.max,
                ),
            };
            painter.rect_filled(half.shrink(1.0), CornerRadius::same(2), fill);
            let c = box_rect.center();
            match icon {
                Icon::LeftHalf | Icon::RightHalf => {
                    painter.line_segment(
                        [Pos2::new(c.x, box_rect.top()), Pos2::new(c.x, box_rect.bottom())],
                        Stroke::new(1.0, TEXT.gamma_multiply(0.28)),
                    );
                }
                _ => {
                    painter.line_segment(
                        [Pos2::new(box_rect.left(), c.y), Pos2::new(box_rect.right(), c.y)],
                        Stroke::new(1.0, TEXT.gamma_multiply(0.28)),
                    );
                }
            }
        }
        Icon::Maximize => {
            let b = rect.shrink(2.0);
            let len = 4.0;
            for (corner, dx, dy) in [
                (b.left_top(), 1.0, 1.0),
                (b.right_top(), -1.0, 1.0),
                (b.left_bottom(), 1.0, -1.0),
                (b.right_bottom(), -1.0, -1.0),
            ] {
                painter.line_segment(
                    [corner, Pos2::new(corner.x + dx * len, corner.y)],
                    stroke,
                );
                painter.line_segment(
                    [corner, Pos2::new(corner.x, corner.y + dy * len)],
                    stroke,
                );
            }
        }
        Icon::Center => {
            painter.rect_stroke(rect.shrink(2.0), r, stroke, egui::StrokeKind::Inside);
            painter.rect_filled(rect.shrink(5.0), CornerRadius::same(2), color.gamma_multiply(0.4));
        }
        Icon::Fill => {
            painter.rect_stroke(rect.shrink(2.0), r, Stroke::new(1.0, color.gamma_multiply(0.55)), egui::StrokeKind::Inside);
            let c = rect.center();
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                painter.line_segment(
                    [c, Pos2::new(c.x + dx * 5.0, c.y + dy * 5.0)],
                    stroke,
                );
            }
        }
        Icon::Next | Icon::Previous => {
            let dir = if matches!(icon, Icon::Next) { 1.0 } else { -1.0 };
            let c = rect.center();
            painter.line_segment(
                [
                    Pos2::new(c.x - dir * 4.0, c.y - 4.0),
                    Pos2::new(c.x + dir * 2.0, c.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + dir * 2.0, c.y),
                    Pos2::new(c.x - dir * 4.0, c.y + 4.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + dir * 6.0, c.y - 4.0),
                    Pos2::new(c.x + dir * 6.0, c.y + 4.0),
                ],
                stroke,
            );
        }
        Icon::Restore => {
            let c = rect.center();
            let radius = rect.width() * 0.32;
            let mut pts = Vec::new();
            for i in 0..24 {
                let a = 2.4 + i as f32 * 0.19;
                pts.push(Pos2::new(c.x + a.cos() * radius, c.y + a.sin() * radius));
            }
            painter.add(egui::Shape::line(pts, stroke));
            painter.line_segment(
                [
                    Pos2::new(c.x - 5.0, c.y - 2.0),
                    Pos2::new(c.x - 3.0, c.y + 3.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - 3.0, c.y + 3.0),
                    Pos2::new(c.x + 1.0, c.y + 2.0),
                ],
                stroke,
            );
        }
        Icon::Settings => {
            for (i, y) in [0.3f32, 0.5, 0.7].iter().enumerate() {
                let yy = rect.top() + rect.height() * y;
                painter.line_segment(
                    [Pos2::new(rect.left() + 2.0, yy), Pos2::new(rect.right() - 2.0, yy)],
                    stroke,
                );
                let x = rect.left() + 4.0 + (i as f32 * 3.0);
                painter.circle_filled(Pos2::new(x, yy), 2.0, color);
            }
        }
        Icon::Keyboard => {
            painter.rect_stroke(rect.shrink(1.0), r, stroke, egui::StrokeKind::Inside);
            for row in 0..2 {
                for col in 0..3 {
                    painter.circle_filled(
                        Pos2::new(
                            rect.left() + 4.0 + col as f32 * 4.0,
                            rect.top() + 4.5 + row as f32 * 4.0,
                        ),
                        1.0,
                        color,
                    );
                }
            }
        }
        Icon::Info => {
            painter.circle_stroke(rect.center(), rect.width() * 0.36, stroke);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "i",
                FontId::proportional(11.0),
                color,
            );
        }
        Icon::Check => {
            painter.line_segment(
                [
                    Pos2::new(rect.left() + 3.0, rect.center().y),
                    Pos2::new(rect.center().x - 1.0, rect.bottom() - 4.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(rect.center().x - 1.0, rect.bottom() - 4.0),
                    Pos2::new(rect.right() - 3.0, rect.top() + 4.0),
                ],
                stroke,
            );
        }
        Icon::Warning => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(rect.center().x, rect.top() + 1.0),
                    Pos2::new(rect.right() - 1.0, rect.bottom() - 2.0),
                    Pos2::new(rect.left() + 1.0, rect.bottom() - 2.0),
                ],
                color.gamma_multiply(0.2),
                stroke,
            ));
            painter.text(
                Pos2::new(rect.center().x, rect.center().y + 1.0),
                Align2::CENTER_CENTER,
                "!",
                FontId::proportional(10.0),
                color,
            );
        }
        Icon::External => {
            painter.rect_stroke(rect.shrink(2.0), r, stroke, egui::StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(rect.center().x, rect.center().y),
                    Pos2::new(rect.right() - 1.0, rect.top() + 1.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(rect.right() - 4.0, rect.top() + 1.0),
                    Pos2::new(rect.right() - 1.0, rect.top() + 1.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(rect.right() - 1.0, rect.top() + 1.0),
                    Pos2::new(rect.right() - 1.0, rect.top() + 4.0),
                ],
                stroke,
            );
        }
    }
}

fn action_tile(
    ui: &mut egui::Ui,
    width: f32,
    icon: Icon,
    title: &str,
    subtitle: &str,
    accent: bool,
) -> bool {
    let height = 58.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    let fill = if accent {
        lerp_color(ACCENT.gamma_multiply(0.08), ACCENT.gamma_multiply(0.16), hover)
    } else {
        lerp_color(SURFACE_2, SURFACE_3, hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(11), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(11),
        Stroke::new(
            1.0,
            if accent {
                ACCENT.gamma_multiply(0.38 + hover * 0.4)
            } else if hover > 0.5 {
                ACCENT_DIM.gamma_multiply(0.5)
            } else {
                BORDER
            },
        ),
        egui::StrokeKind::Inside,
    );
    let icon_rect = ERect::from_center_size(
        Pos2::new(rect.left() + 24.0, rect.center().y),
        Vec2::splat(17.0),
    );
    draw_icon(
        ui.painter(),
        icon_rect,
        icon,
        if accent { ACCENT } else { MUTED },
    );
    ui.painter().text(
        Pos2::new(rect.left() + 42.0, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.5),
        TEXT,
    );
    if !subtitle.is_empty() {
        ui.painter().text(
            Pos2::new(rect.left() + 42.0, rect.center().y + 8.0),
            Align2::LEFT_CENTER,
            subtitle,
            FontId::proportional(10.0),
            MUTED,
        );
    }
    resp.clicked()
}

impl WindOverApp {
    fn control_tab(&mut self, ui: &mut egui::Ui) {
        if !self.trusted {
            permission_banner(ui);
            ui.add_space(12.0);
        }

        let available = ui.available_size();
        let gap = 16.0;
        let left_w = (available.x * 0.54 - gap / 2.0).max(380.0);
        let right_w = (available.x - left_w - gap).max(340.0);

        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    self.display_card(ui);
                    ui.add_space(12.0);
                    self.window_card(ui);
                    ui.add_space(12.0);
                    self.more_card(ui);
                },
            );
            ui.add_space(gap);
            ui.allocate_ui_with_layout(
                Vec2::new(right_w, available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    self.move_card(ui);
                    ui.add_space(12.0);
                    self.arrange_card(ui);
                    ui.add_space(12.0);
                    self.status_line(ui);
                },
            );
        });
    }

    fn display_card(&mut self, ui: &mut egui::Ui) {
        panel_card(ui, |ui| {
            card_title(
                ui,
                "Displays",
                &format!(
                    "{} connected · click to choose a destination",
                    self.displays.len()
                ),
            );
            ui.add_space(6.0);
            let target = self
                .target_snapshot()
                .and_then(|s| self.display_of_window(s.frame));
            if let Some(selected) = display_map(ui, &self.displays, target) {
                if let Some(snap) = self.target_snapshot() {
                    if let Some(source) = self.display_of_window(snap.frame) {
                        if selected != source {
                            if let Some(_dir) = direction_between(&self.displays[source], &self.displays[selected]) {
                                let new_frame = move_to_display(
                                    snap.frame,
                                    &self.displays[source],
                                    &self.displays[selected],
                                    self.resize_mode,
                                    self.keep_visible,
                                );
                                let idx = self
                                    .windows
                                    .iter()
                                    .position(|w| (w.pid, w.cg_id) == (snap.pid, snap.cg_id));
                                if let Some(idx) = idx {
                                    if let Ok(_) = self.windows[idx].apply_frame(new_frame) {
                                        self.windows[idx].frame = new_frame;
                                        self.selected = Some((snap.pid, snap.cg_id));
                                        self.target_mode = TargetMode::Pinned;
                                        self.last_frame = Some(RestoreFrame {
                                            pid: snap.pid,
                                            cg_id: snap.cg_id,
                                            frame: snap.frame,
                                            label: snap.title.clone(),
                                        });
                                        self.set_status(
                                            StatusKind::Good,
                                            format!("Moved to {}", self.displays[selected].name()),
                                        );
                                    }
                                }
                            }
                            self.set_status(
                                StatusKind::Info,
                                "That display is not in a straight direction; use the action tiles.",
                            );
                        }
                    }
                } else {
                    self.set_status(StatusKind::Info, "Choose a window first.");
                }
                ui.ctx().request_repaint();
            }
            ui.add_space(8.0);
            if let Some(snap) = self.target_snapshot() {
                let source = self.display_of_window(snap.frame);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("From").size(11.0).color(FAINT));
                    ui.label(
                        RichText::new(
                            source
                                .map(|i| self.displays[i].name().to_string())
                                .unwrap_or_else(|| "off-screen".to_string()),
                        )
                        .size(11.5)
                        .color(TEXT),
                    );
                    ui.add_space(8.0);
                    ui.label(RichText::new("To").size(11.0).color(FAINT));
                    ui.label(
                        RichText::new(
                            source
                                .map(|i| self.displays[i].name().to_string())
                                .unwrap_or_else(|| "unknown".to_string()),
                        )
                        .size(11.5)
                        .color(ACCENT),
                    );
                });
            } else if self.trusted {
                small_text(ui, "No window selected yet.");
            } else {
                small_text(
                    ui,
                    "Window placeholders appear here as soon as window access is granted.",
                );
            }
        });
    }

    fn window_card(&mut self, ui: &mut egui::Ui) {
        panel_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Window").size(15.5).strong().color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_text_button(ui, "Refresh", Icon::Refresh).clicked() {
                        self.refresh_all();
                    }
                });
            });
            ui.add_space(4.0);
            let mut active = self.target_mode == TargetMode::Active;
            ui.horizontal(|ui| {
                if segment_button(ui, "Active app", active, 112.0).clicked() {
                    active = true;
                }
                if segment_button(ui, "Pinned", !active, 92.0).clicked() {
                    active = false;
                }
            });
            self.target_mode = if active {
                TargetMode::Active
            } else {
                TargetMode::Pinned
            };
            ui.add_space(8.0);

            if let Some(snap) = self.current.clone() {
                window_row(ui, &snap, true, self.target_mode == TargetMode::Active);
            } else {
                Frame::new()
                    .fill(SURFACE_2)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(if self.trusted {
                                "Use another app for a moment, then come back. The last active window appears here."
                            } else {
                                "1. Click Request access above.\n2. Turn WindOver on in System Settings.\n3. Come back here — the window list fills in by itself."
                            })
                            .size(11.0)
                            .color(MUTED),
                        );
                    });
            }

            if self.target_mode == TargetMode::Pinned {
                ui.add_space(6.0);
                small_text(ui, "Choose one of the open windows:");
                let mut chosen: Option<(i32, u32)> = None;
                egui::ScrollArea::vertical()
                    .max_height(150.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if self.windows.is_empty() {
                            small_text(ui, "No controllable windows were found.");
                        }
                        for w in &self.windows {
                            let snap = WindowSnapshot {
                                pid: w.pid,
                                cg_id: w.cg_id,
                                app: w.app.clone(),
                                title: w.title.clone(),
                                frame: w.frame,
                            };
                            let selected = self.selected == Some((w.pid, w.cg_id));
                            if window_row(ui, &snap, false, selected) {
                                chosen = Some((w.pid, w.cg_id));
                            }
                        }
                    });
                if let Some(id) = chosen {
                    self.selected = Some(id);
                    self.refresh_current();
                }
            } else {
                ui.add_space(6.0);
                small_text(
                    ui,
                    "Follows whichever app you used last. Global shortcuts always use the active window.",
                );
            }
        });
    }

    fn move_card(&mut self, ui: &mut egui::Ui) {
        panel_card(ui, |ui| {
            card_title(ui, "Send to another display", "the original four moves");
            ui.add_space(8.0);
            let w = (ui.available_width() - 10.0) / 2.0;
            ui.horizontal(|ui| {
                if action_tile(ui, w, Icon::Arrow(Direction::Up), "Upper screen", "One display up", true) {
                    self.perform_action(Action::MoveUp);
                }
                if action_tile(ui, w, Icon::Arrow(Direction::Down), "Lower screen", "One display down", true) {
                    self.perform_action(Action::MoveDown);
                }
            });
            ui.horizontal(|ui| {
                if action_tile(ui, w, Icon::Arrow(Direction::Left), "Left screen", "One display left", true) {
                    self.perform_action(Action::MoveLeft);
                }
                if action_tile(ui, w, Icon::Arrow(Direction::Right), "Right screen", "One display right", true) {
                    self.perform_action(Action::MoveRight);
                }
            });

            ui.add_space(10.0);
            ui.label(RichText::new("When the window moves").size(11.0).color(FAINT));
            ui.add_space(2.0);
            let mut selected = Some(match self.resize_mode {
                ResizeMode::Logical => 0,
                ResizeMode::Relative => 1,
                ResizeMode::Physical => 2,
            });
            if let Some(idx) = segmented(ui, &["Keep size", "Proportional", "Physical"], &mut selected) {
                self.resize_mode = match idx {
                    0 => ResizeMode::Logical,
                    1 => ResizeMode::Relative,
                    _ => ResizeMode::Physical,
                };
                self.save_settings();
            }
            ui.add_space(2.0);
            ui.label(
                RichText::new(self.resize_mode.help())
                    .size(10.5)
                    .color(MUTED),
            );
            ui.add_space(6.0);
            let mut keep = self.keep_visible;
            ui.horizontal(|ui| {
                if switch(ui, &mut keep).clicked() {
                    self.keep_visible = keep;
                    self.save_settings();
                }
                ui.label(
                    RichText::new("Keep window fully visible")
                        .size(12.0)
                        .color(TEXT),
                );
            });
            small_text(ui, "Oversized windows are reduced to fit the destination.");
        });
    }

    fn arrange_card(&mut self, ui: &mut egui::Ui) {
        panel_card(ui, |ui| {
            card_title(ui, "Arrange on this display", "new window layouts");
            ui.add_space(8.0);
            let w = (ui.available_width() - 10.0) / 2.0;
            ui.horizontal(|ui| {
                if action_tile(ui, w, Icon::LeftHalf, "Left half", "Snap left", false) {
                    self.perform_action(Action::LeftHalf);
                }
                if action_tile(ui, w, Icon::RightHalf, "Right half", "Snap right", false) {
                    self.perform_action(Action::RightHalf);
                }
            });
            ui.horizontal(|ui| {
                if action_tile(ui, w, Icon::TopHalf, "Top half", "Snap up", false) {
                    self.perform_action(Action::TopHalf);
                }
                if action_tile(ui, w, Icon::BottomHalf, "Bottom half", "Snap down", false) {
                    self.perform_action(Action::BottomHalf);
                }
            });
            ui.horizontal(|ui| {
                if action_tile(ui, w, Icon::Maximize, "Maximize", "Use visible area", false) {
                    self.perform_action(Action::Maximize);
                }
                if action_tile(ui, w, Icon::Center, "Center", "Keep size", false) {
                    self.perform_action(Action::Center);
                }
            });

        });
    }

    fn more_card(&mut self, ui: &mut egui::Ui) {
        panel_card(ui, |ui| {
            card_title(ui, "More ways to move", "fill, cycle and undo");
            ui.add_space(8.0);
            let third = (ui.available_width() - 16.0) / 3.0;
            ui.horizontal(|ui| {
                if compact_action(ui, third, Icon::Fill, "Fill") {
                    self.perform_action(Action::FillScreen);
                }
                if compact_action(ui, third, Icon::Previous, "Previous") {
                    self.perform_action(Action::PreviousDisplay);
                }
                if compact_action(ui, third, Icon::Next, "Next") {
                    self.perform_action(Action::NextDisplay);
                }
            });
            ui.add_space(8.0);
            if compact_action(ui, ui.available_width(), Icon::Restore, "Restore last frame") {
                self.perform_action(Action::Restore);
            }
        });
    }

    fn status_line(&mut self, ui: &mut egui::Ui) {
        if let Some(status) = &self.status {
            let (color, icon) = match status.kind {
                StatusKind::Good => (GREEN, Icon::Check),
                StatusKind::Bad => (RED, Icon::Warning),
                StatusKind::Info => (ACCENT, Icon::Info),
            };
            Frame::new()
                .fill(color.gamma_multiply(0.08))
                .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
                .corner_radius(CornerRadius::same(11))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                        draw_icon(ui.painter(), r, icon, color);
                        ui.label(RichText::new(&status.text).size(11.5).color(TEXT));
                    });
                });
        } else {
            small_text(
                ui,
                "Tip: use the Shortcuts tab to run any action from another app.",
            );
        }
    }
}

fn permission_banner(ui: &mut egui::Ui) {
    Frame::new()
        .fill(AMBER.gamma_multiply(0.08))
        .stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                draw_icon(ui.painter(), r, Icon::Warning, AMBER);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Allow Window control")
                            .size(13.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(
                        RichText::new(
                            "macOS needs Accessibility access before WindOver can move other apps' windows.",
                        )
                        .size(11.0)
                        .color(MUTED),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost_button_size(ui, "Open settings", 120.0).clicked() {
                        platform::open_accessibility_settings();
                    }
                    if ghost_button_size(ui, "Request access", 120.0).clicked() {
                        platform::request_accessibility();
                    }
                });
            });
        });
}

fn segment_button(ui: &mut egui::Ui, label: &str, active: bool, width: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    let fill = if active {
        ACCENT.gamma_multiply(0.16)
    } else {
        lerp_color(SURFACE_2, SURFACE_3, hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    if active {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0, ACCENT.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.5),
        if active { ACCENT } else { MUTED },
    );
    resp
}

fn segmented(ui: &mut egui::Ui, labels: &[&str], selected: &mut Option<usize>) -> Option<usize> {
    let gap = 6.0;
    let total = ui.available_width();
    let w = (total - gap * (labels.len().saturating_sub(1) as f32)) / labels.len() as f32;
    let mut changed = None;
    ui.horizontal(|ui| {
        for (i, label) in labels.iter().enumerate() {
            let active = *selected == Some(i);
            if segment_button(ui, label, active, w).clicked() {
                *selected = Some(i);
                changed = Some(i);
            }
            if i + 1 < labels.len() {
                ui.add_space(gap - 10.0);
            }
        }
    });
    changed
}

fn compact_action(ui: &mut egui::Ui, width: f32, icon: Icon, label: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(9), lerp_color(SURFACE_2, SURFACE_3, hover));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(9),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );
    let icon_rect = ERect::from_center_size(
        Pos2::new(rect.left() + 16.0, rect.center().y),
        Vec2::splat(14.0),
    );
    draw_icon(ui.painter(), icon_rect, icon, MUTED);
    ui.painter().text(
        Pos2::new(rect.left() + 30.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.0),
        TEXT,
    );
    resp.clicked()
}

fn window_row(ui: &mut egui::Ui, snap: &WindowSnapshot, current: bool, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 44.0),
        Sense::click(),
    );
    let hover = ui.ctx().animate_bool(resp.id, resp.hovered());
    let fill = if selected {
        ACCENT.gamma_multiply(0.1)
    } else if current {
        SURFACE_2
    } else {
        lerp_color(SURFACE, SURFACE_2, hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
    if selected {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(9),
            Stroke::new(1.0, ACCENT.gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
    }
    let initial = snap.app.chars().next().unwrap_or('A').to_uppercase().to_string();
    let app_rect = ERect::from_center_size(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Vec2::splat(26.0),
    );
    ui.painter().rect_filled(
        app_rect,
        CornerRadius::same(7),
        Color32::from_rgb(39, 52, 71),
    );
    ui.painter().text(
        app_rect.center(),
        Align2::CENTER_CENTER,
        initial,
        FontId::proportional(11.5),
        ACCENT,
    );
    ui.painter().text(
        Pos2::new(rect.left() + 42.0, rect.center().y - 7.0),
        Align2::LEFT_CENTER,
        truncate(&snap.title, 34),
        FontId::proportional(11.5),
        TEXT,
    );
    ui.painter().text(
        Pos2::new(rect.left() + 42.0, rect.center().y + 7.0),
        Align2::LEFT_CENTER,
        format!(
            "{} · {} × {}",
            snap.app,
            snap.frame.w.round() as i64,
            snap.frame.h.round() as i64
        ),
        FontId::proportional(9.5),
        MUTED,
    );
    if current {
        ui.painter().circle_filled(
            Pos2::new(rect.right() - 12.0, rect.center().y),
            3.0,
            ACCENT,
        );
    }
    resp.clicked()
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn direction_between(source: &Display, target: &Display) -> Option<Direction> {
    let s = source.frame.center();
    let t = target.frame.center();
    let dx = t.x - s.x;
    let dy = t.y - s.y;
    if dx.abs() > dy.abs() * 1.25 {
        if dx < 0.0 {
            Some(Direction::Left)
        } else {
            Some(Direction::Right)
        }
    } else if dy.abs() > dx.abs() * 1.25 {
        if dy < 0.0 {
            Some(Direction::Up)
        } else {
            Some(Direction::Down)
        }
    } else {
        None
    }
}

fn display_map(ui: &mut egui::Ui, displays: &[Display], selected: Option<usize>) -> Option<usize> {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 176.0), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(12), Color32::from_rgb(13, 18, 27));

    // dotted background
    let mut x = rect.left() + 10.0;
    while x < rect.right() - 6.0 {
        let mut y = rect.top() + 10.0;
        while y < rect.bottom() - 6.0 {
            p.circle_filled(Pos2::new(x, y), 0.7, Color32::from_rgb(29, 39, 53));
            y += 18.0;
        }
        x += 18.0;
    }

    if displays.is_empty() {
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No displays",
            FontId::proportional(12.0),
            MUTED,
        );
        return None;
    }

    let mut bbox = displays[0].frame;
    for d in &displays[1..] {
        let x0 = bbox.min_x().min(d.frame.min_x());
        let y0 = bbox.min_y().min(d.frame.min_y());
        let x1 = bbox.max_x().max(d.frame.max_x());
        let y1 = bbox.max_y().max(d.frame.max_y());
        bbox = model::Rect::new(x0, y0, x1 - x0, y1 - y0);
    }
    if bbox.w <= 0.0 || bbox.h <= 0.0 {
        return None;
    }
    let inner = rect.shrink(22.0);
    let scale = (inner.width() as f64 / bbox.w)
        .min(inner.height() as f64 / bbox.h)
        .min(1.4);
    let used_w = bbox.w * scale;
    let used_h = bbox.h * scale;
    let ox = inner.center().x as f64 - used_w / 2.0;
    let oy = inner.center().y as f64 - used_h / 2.0;

    let mut clicked = None;
    for (i, d) in displays.iter().enumerate() {
        let x = ox + (d.frame.min_x() - bbox.min_x()) * scale;
        let y = oy + (d.frame.min_y() - bbox.min_y()) * scale;
        let w = (d.frame.w * scale).max(28.0);
        let h = (d.frame.h * scale).max(18.0);
        let r = ERect::from_min_size(
            Pos2::new(x as f32, y as f32),
            Vec2::new(w as f32, h as f32),
        );
        let is_sel = selected == Some(i);
        let hover = resp
            .hover_pos()
            .map(|pos| r.contains(pos))
            .unwrap_or(false);
        p.rect_filled(
            r.translate(Vec2::new(0.0, 3.0)),
            CornerRadius::same(7),
            Color32::from_black_alpha(90),
        );
        let fill = if is_sel {
            ACCENT.gamma_multiply(0.22)
        } else if hover {
            SURFACE_3
        } else {
            Color32::from_rgb(28, 38, 53)
        };
        p.rect_filled(r, CornerRadius::same(7), fill);
        p.rect_stroke(
            r,
            CornerRadius::same(7),
            Stroke::new(
                if is_sel { 2.0 } else { 1.0 },
                if is_sel { ACCENT } else { BORDER },
            ),
            egui::StrokeKind::Inside,
        );
        // menu bar line
        p.line_segment(
            [
                Pos2::new(r.left() + 7.0, r.top() + 7.0),
                Pos2::new(r.right() - 7.0, r.top() + 7.0),
            ],
            Stroke::new(1.0, if is_sel { ACCENT.gamma_multiply(0.5) } else { FAINT.gamma_multiply(0.4) }),
        );
        if r.width() > 74.0 && r.height() > 34.0 {
            p.text(
                Pos2::new(r.left() + 9.0, r.bottom() - 18.0),
                Align2::LEFT_CENTER,
                truncate(d.name(), 18),
                FontId::proportional(9.5),
                if is_sel { TEXT } else { MUTED },
            );
            p.text(
                Pos2::new(r.left() + 9.0, r.bottom() - 7.0),
                Align2::LEFT_CENTER,
                format!("{} · {}×", d.resolution(), d.scale.round() as i64),
                FontId::proportional(8.0),
                FAINT,
            );
        } else {
            p.text(
                r.center(),
                Align2::CENTER_CENTER,
                format!("{}", i + 1),
                FontId::proportional(10.0),
                if is_sel { ACCENT } else { MUTED },
            );
        }
        if is_sel {
            p.circle_filled(Pos2::new(r.right() - 9.0, r.top() + 9.0), 3.0, ACCENT);
        }
        if hover {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if r.contains(pos) {
                    clicked = Some(i);
                }
            }
        }
    }
    if clicked.is_none() {
        if let Some(pos) = resp.interact_pointer_pos() {
            for (i, d) in displays.iter().enumerate() {
                let x = ox + (d.frame.min_x() - bbox.min_x()) * scale;
                let y = oy + (d.frame.min_y() - bbox.min_y()) * scale;
                let w = (d.frame.w * scale).max(28.0);
                let h = (d.frame.h * scale).max(18.0);
                let r = ERect::from_min_size(
                    Pos2::new(x as f32, y as f32),
                    Vec2::new(w as f32, h as f32),
                );
                if r.contains(pos) {
                    clicked = Some(i);
                }
            }
        }
    }
    clicked
}

impl WindOverApp {
    fn shortcuts_tab(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        let left_w = (available.x * 0.58).max(420.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    panel_card(ui, |ui| {
                        card_title(ui, "Global shortcuts", "work while another app is focused");
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Click a shortcut and press the new key combination. Use at least one modifier (Control, Option, Shift or Command).",
                            )
                            .size(11.0)
                            .color(MUTED),
                        );
                        ui.add_space(2.0);
                        let mut last_group = "";
                        ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for action in Action::ALL {
                            if action.group() != last_group {
                                last_group = action.group();
                                ui.add_space(9.0);
                                ui.label(
                                    RichText::new(last_group.to_uppercase())
                                        .size(9.5)
                                        .color(FAINT),
                                );
                                ui.add_space(2.0);
                            }
                            let sc = self.shortcut_for(action);
                            let is_rec = self.recording == Some(action);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(action.label())
                                        .size(12.0)
                                        .color(if is_rec { ACCENT } else { TEXT }),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if keycap(ui, &sc.display(), is_rec).clicked() {
                                        self.recording = Some(action);
                                        self.hotkeys.unregister_all();
                                    }
                                });
                            });
                        }
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ghost_button_size(ui, "Restore defaults", 150.0).clicked() {
                                for action in Action::ALL {
                                    if let Some((_, sc)) = self
                                        .shortcuts
                                        .iter_mut()
                                        .find(|(a, _)| *a == action)
                                    {
                                        *sc = action.default_shortcut();
                                    }
                                }
                                self.save_settings();
                                self.re_register_hotkeys();
                                self.set_status(StatusKind::Good, "Shortcuts restored to defaults.");
                                self.recording = None;
                            }
                            if ghost_button_size(ui, "Clear all", 100.0).clicked() {
                                for (_, sc) in &mut self.shortcuts {
                                    *sc = Shortcut::default();
                                }
                                self.save_settings();
                                self.re_register_hotkeys();
                                self.set_status(StatusKind::Info, "All shortcuts cleared.");
                                self.recording = None;
                            }
                        });
                    });
                },
            );
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(
                Vec2::new(available.x - left_w - 16.0, available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    panel_card(ui, |ui| {
                        card_title(ui, "How shortcuts behave", "");
                        ui.add_space(6.0);
                        let rows = [
                            (
                                "Active window",
                                "The original app moved the window you were just using. Shortcuts do the same: they act on the last app you used, not on WindOver.",
                            ),
                            (
                                "Conflicts",
                                "If a combination is already owned by macOS or another app, WindOver reports it here and leaves it unassigned.",
                            ),
                            (
                                "Local keys",
                                "The same combinations also work while this panel is focused.",
                            ),
                        ];
                        for (head, body) in rows {
                            ui.label(RichText::new(head).size(12.0).strong().color(TEXT));
                            ui.label(RichText::new(body).size(10.5).color(MUTED));
                            ui.add_space(8.0);
                        }
                        if !self.hotkey_errors.is_empty() {
                            Frame::new()
                                .fill(AMBER.gamma_multiply(0.08))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new("Some shortcuts could not be registered:")
                                            .size(10.5)
                                            .color(AMBER),
                                    );
                                    for e in &self.hotkey_errors {
                                        ui.label(RichText::new(e).size(10.0).color(MUTED));
                                    }
                                });
                        }
                    });
                },
            );
        });
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        let w = (available.x * 0.52).max(430.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(w, available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    panel_card(ui, |ui| {
                        card_title(ui, "General", "");
                        ui.add_space(4.0);
                        let mut login = self.start_at_login;
                        ui.horizontal(|ui| {
                            if switch(ui, &mut login).clicked() {
                                match platform::set_login_item(login) {
                                    Ok(()) => {
                                        self.start_at_login = login;
                                        self.set_status(
                                            StatusKind::Good,
                                            if login {
                                                "WindOver will start in the menu bar at login."
                                            } else {
                                                "WindOver will not open at login."
                                            },
                                        );
                                    }
                                    Err(e) => self.set_status(StatusKind::Bad, e),
                                }
                            }
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Open at login").size(12.5).color(TEXT));
                                ui.label(
                                    RichText::new("Starts WindOver in the menu bar at login.")
                                        .size(10.5)
                                        .color(MUTED),
                                );
                            });
                        });
                        ui.add_space(12.0);
                        ui.label(RichText::new("Window behavior").size(11.0).color(FAINT));
                        ui.add_space(2.0);
                        let mut selected = Some(match self.resize_mode {
                            ResizeMode::Logical => 0,
                            ResizeMode::Relative => 1,
                            ResizeMode::Physical => 2,
                        });
                        if let Some(idx) =
                            segmented(ui, &["Same size", "Proportional", "Physical"], &mut selected)
                        {
                            self.resize_mode = match idx {
                                0 => ResizeMode::Logical,
                                1 => ResizeMode::Relative,
                                _ => ResizeMode::Physical,
                            };
                            self.save_settings();
                        }
                        ui.add_space(4.0);
                        let mut keep = self.keep_visible;
                        ui.horizontal(|ui| {
                            if switch(ui, &mut keep).clicked() {
                                self.keep_visible = keep;
                                self.save_settings();
                            }
                            ui.label(RichText::new("Keep window fully visible").size(12.0).color(TEXT));
                        });
                        ui.add_space(12.0);
                        ui.label(RichText::new("Settings file").size(11.0).color(FAINT));
                        ui.label(
                            RichText::new(platform::config_path().display().to_string())
                                .size(9.5)
                                .color(MUTED),
                        );
                    });
                },
            );
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(
                Vec2::new(available.x - w - 16.0, available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    panel_card(ui, |ui| {
                        card_title(ui, "Accessibility", "");
                        ui.add_space(6.0);
                        let (color, text) = if self.trusted {
                            (GREEN, "WindOver can move other apps' windows.")
                        } else {
                            (AMBER, "WindOver cannot move other apps' windows yet.")
                        };
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            draw_icon(
                                ui.painter(),
                                r,
                                if self.trusted { Icon::Check } else { Icon::Warning },
                                color,
                            );
                            ui.label(RichText::new(text).size(11.0).color(MUTED));
                        });
                        ui.add_space(8.0);
                        if !self.trusted && ghost_button(ui, "Request access").clicked() {
                            platform::request_accessibility();
                        }
                        if ghost_button(ui, "Open Accessibility settings").clicked() {
                            platform::open_accessibility_settings();
                        }
                        ui.add_space(4.0);
                        if ghost_button(ui, "Check permission").clicked() {
                            self.trusted = platform::is_trusted();
                            if self.trusted {
                                self.refresh_all();
                            }
                            self.set_status(
                                if self.trusted { StatusKind::Good } else { StatusKind::Info },
                                if self.trusted {
                                    "Accessibility access is on."
                                } else {
                                    "Still waiting for Accessibility access."
                                },
                            );
                        }
                        if !self.trusted {
                            ui.add_space(4.0);
                            if ghost_button(ui, "Repair permission…").clicked() {
                                match platform::reset_accessibility() {
                                    Ok(()) => {
                                        platform::request_accessibility();
                                        self.trusted = platform::is_trusted();
                                        self.set_status(
                                            StatusKind::Info,
                                            "Permission reset. Turn WindOver on in System Settings, then return here.",
                                        );
                                    }
                                    Err(e) => self.set_status(StatusKind::Bad, e),
                                }
                            }
                            small_text(
                                ui,
                                "Already enabled in System Settings but still blocked? That grant belongs to an older build. Repair it, then enable WindOver again.",
                            );
                        }
                        ui.add_space(12.0);
                        if ghost_button(ui, "Open Display settings").clicked() {
                            platform::open_display_settings();
                        }
                        ui.add_space(8.0);
                        small_text(
                            ui,
                            "The original app also opened the system display arrangement panel. This build keeps that link.",
                        );
                    });
                    ui.add_space(12.0);
                    panel_card(ui, |ui| {
                        card_title(ui, "Display arrangement", "");
                        ui.add_space(4.0);
                        small_text(
                            ui,
                            "Moves use the macOS display layout, so keep the arrangement in System Settings up to date.",
                        );
                        ui.add_space(8.0);
                        if ghost_button(ui, "Arrange displays…").clicked() {
                            platform::open_display_settings();
                        }
                    });
                },
            );
        });
    }

    fn about_tab(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new((available.x * 0.5).max(420.0), available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    panel_card(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
                            draw_logo(ui.painter(), r);
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("WindOver").size(22.0).strong().color(TEXT));
                                ui.label(
                                    RichText::new("Version 0.2 · macOS · Rust + egui")
                                        .size(11.0)
                                        .color(MUTED),
                                );
                            });
                        });
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(
                                "A small window manager that started from the original's four screen-to-screen moves and adds halves, maximize, center, fill and display cycling.",
                            )
                            .size(12.0)
                            .color(TEXT),
                        );
                        ui.add_space(10.0);
                        small_text(
                            ui,
                            "Runs locally. No account, no network calls and no update checker.",
                        );
                        ui.add_space(16.0);
                        let chips = [
                            format!("{} displays detected", self.displays.len()),
                            format!("{} windows listed", self.windows.len()),
                            if self.trusted {
                                "Accessibility ready".to_string()
                            } else {
                                "Accessibility off".to_string()
                            },
                        ];
                        for c in chips {
                            ui.label(RichText::new(format!("• {c}")).size(11.0).color(MUTED));
                        }
                    });
                    ui.add_space(12.0);
                    panel_card(ui, |ui| {
                        card_title(ui, "Known limits", "");
                        ui.add_space(4.0);
                        for line in [
                            "WindOver lives in the menu bar; closing this window hides it and keeps shortcuts active.",
                            "Moving other apps needs Accessibility permission, which macOS can reset after a rebuild.",
                            "There is no automatic update checker or network connection.",
                        ] {
                            ui.label(RichText::new(format!("• {line}")).size(10.5).color(MUTED));
                            ui.add_space(2.0);
                        }
                    });
                },
            );
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(
                Vec2::new(available.x * 0.5 - 16.0, available.y),
                Layout::top_down(Align::Min),
                |ui| {
                    panel_card(ui, |ui| {
                        card_title(ui, "What is preserved", "");
                        ui.add_space(4.0);
                        for line in [
                            "Four directions: left, right, upper and lower screen.",
                            "Three sizing modes: keep size, proportional, physical.",
                            "Keep fully visible clamps the window into the destination.",
                            "Window position keeps its relative place, including partly off-screen windows.",
                            "Last-used app is the target; a window can also be pinned.",
                        ] {
                            ui.label(RichText::new(format!("• {line}")).size(10.8).color(MUTED));
                            ui.add_space(2.0);
                        }
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(
                                "The original was menu-bar only. This build keeps the menu bar and adds a main window for control, shortcuts and settings.",
                            )
                            .size(10.5)
                            .color(FAINT),
                        );
                    });
                    ui.add_space(12.0);
                    panel_card(ui, |ui| {
                        card_title(ui, "Keyboard helpers", "");
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Click any shortcut on the Shortcuts tab to change it. Escape cancels recording; Delete clears it.",
                            )
                            .size(10.5)
                            .color(MUTED),
                        );
                    });
                },
            );
        });
    }

    fn recording_overlay(&mut self, ctx: &egui::Context) {
        let Some(action) = self.recording else {
            return;
        };
        egui::Window::new("Record shortcut")
            .id(egui::Id::new("record_shortcut"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .frame(
                Frame::new()
                    .fill(SURFACE_2)
                    .stroke(Stroke::new(1.0, ACCENT.gamma_multiply(0.5)))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(
                    RichText::new(format!("Press a shortcut for “{}”", action.label()))
                        .size(14.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Include Control, Option, Shift or Command. Escape cancels, Delete clears.")
                        .size(10.5)
                        .color(MUTED),
                );
                ui.add_space(8.0);
                ui.label(RichText::new("Waiting for keys…").size(11.0).color(ACCENT));
            });

        let events = ctx.input(|i| i.events.clone());
        for event in events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                if key == egui::Key::Escape {
                    self.recording = None;
                    self.re_register_hotkeys();
                    return;
                }
                if key == egui::Key::Backspace || key == egui::Key::Delete {
                    if let Some((_, sc)) = self.shortcuts.iter_mut().find(|(a, _)| *a == action) {
                        *sc = Shortcut::default();
                    }
                    self.save_settings();
                    self.recording = None;
                    self.re_register_hotkeys();
                    self.set_status(StatusKind::Info, "Shortcut cleared.");
                    return;
                }
                if let Some((code, name)) = key_code_for(key) {
                    let has_mod = modifiers.ctrl || modifiers.alt || modifiers.shift || modifiers.command;
                    if !has_mod {
                        continue;
                    }
                    if let Some((_, sc)) = self.shortcuts.iter_mut().find(|(a, _)| *a == action) {
                        *sc = Shortcut {
                            key_code: code,
                            key: name.to_string(),
                            ctrl: modifiers.ctrl,
                            alt: modifiers.alt,
                            shift: modifiers.shift,
                            cmd: modifiers.command,
                        };
                    }
                    self.save_settings();
                    self.recording = None;
                    self.re_register_hotkeys();
                    self.set_status(
                        StatusKind::Good,
                        format!("{} is now {}", action.label(), key_display(name, &modifiers)),
                    );
                    return;
                }
            }
        }
    }
}

fn key_display(name: &str, mods: &egui::Modifiers) -> String {
    let mut s = String::new();
    if mods.ctrl {
        s.push_str("Ctrl+");
    }
    if mods.alt {
        s.push_str("Opt+");
    }
    if mods.shift {
        s.push_str("Shift+");
    }
    if mods.command {
        s.push_str("Cmd+");
    }
    s.push_str(match name {
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        other => other,
    });
    s
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn parse_screenshot_arg() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--screenshot" {
            if i + 1 < args.len() {
                return Some(PathBuf::from(&args[i + 1]));
            }
            return Some(PathBuf::from("shot.png"));
        }
        i += 1;
    }
    None
}

fn main() {
    let screenshot = parse_screenshot_arg();
    let background = std::env::args().any(|arg| arg == "--background");
    let start_hidden = background && screenshot.is_none();
    let icon = Arc::new(app_icon());
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 900.0])
        .with_min_inner_size([940.0, 700.0])
        .with_title("WindOver")
        .with_icon(icon)
        .with_visible(!start_hidden)
        .with_active(!start_hidden && screenshot.is_none());
    #[cfg(target_os = "windows")]
    {
        viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
    }

    let mut options = eframe::NativeOptions {
        viewport,
        vsync: true,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        renderer: eframe::Renderer::Glow,
        run_and_return: true,
        ..Default::default()
    };

    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        let activate_on_launch = !start_hidden;
        options.event_loop_builder = Some(Box::new(move |builder| {
            builder.with_activate_ignoring_other_apps(activate_on_launch);
        }));
    }

    let initial_external = platform::frontmost_external_app();
    let result = eframe::run_native(
        "WindOver",
        options,
        Box::new(move |cc| {
            Ok(Box::new(WindOverApp::new(
                cc,
                screenshot.clone(),
                initial_external.clone(),
                start_hidden,
            )))
        }),
    );
    if let Err(e) = result {
        eprintln!("WindOver could not start: {e}");
        std::process::exit(1);
    }
}

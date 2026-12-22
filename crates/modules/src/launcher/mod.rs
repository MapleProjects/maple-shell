//! Launcher module: the SUPER+D app launcher, inside maple-shell.
//!
//! Ported from the standalone `maple-launcher` binary. The look and the
//! behaviour are the same — a dock anchored to the bottom of the screen with
//! the result list above a search pill, sliding in from below — but it now
//! paints with `maple_theme` tokens and runs on `maple_core::LayerApp`, so it
//! follows the shell's colours, transparency, rounding, scale and animations
//! like every other module.
//!
//! What the standalone had that is kept:
//!   * fuzzy app search with launch-frequency ranking and favourites;
//!   * `>` command mode (calculator, wallpaper, lock/suspend/reboot…);
//!   * `:` field-scoped app search (`:i firefox`, `:c Network`…);
//!   * real application icons, resolved through `maple_core::appicon`;
//!   * keyboard navigation (arrows, Tab, PageUp/Down, Home/End, ctrl+u/n/p);
//!   * mouse hover, click, wheel scroll and click-outside-to-close.
//!
//! What changed because it is now part of the shell:
//!   * the theme comes from `Theme`, not from a `material_colors.scss` parse;
//!   * the wallpaper action publishes `wallpaper.set` on the bus instead of
//!     calling end4-pC's `switchwall.sh`;
//!   * the animation uses `maple_core::anim::Anim`, the same engine as the
//!     bar and the settings panel.

pub mod apps;
pub mod search;

use apps::AppRegistry;
use maple_core::anim::{Anim, Clock};
use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, stroke_rounded};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use search::{
    ActionKind, BuiltinAction, ResultItem, SearchMode, apply_wallpaper, copy_to_clipboard,
    default_actions, detect_mode, eval_qalc, run_action, scan_wallpapers, search_actions,
    search_apps, search_wallpapers,
};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::path::PathBuf;

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-launcher",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
    )
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    // 16 ms tick while the slide-in runs; the handler returns Idle once it
    // settles, so an idle launcher costs nothing.
    .tick(std::time::Duration::from_millis(16))
    .topics(&["launcher.", "theme."])
}

/// A clickable rectangle recorded while drawing.
#[derive(Debug, Clone, Copy, Default)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

pub struct Launcher {
    config: maple_config::LauncherConfig,
    registry: AppRegistry,
    actions: Vec<BuiltinAction>,
    wallpapers: Vec<(String, PathBuf)>,
    wallpapers_loaded: bool,

    visible: bool,
    query: String,
    /// Byte offset into `query`, always on a char boundary.
    cursor: usize,
    results: Vec<ResultItem>,
    selected: usize,
    hovered: Option<usize>,
    scroll: usize,
    mode: SearchMode,
    calc_result: String,
    calc_pending: bool,
    calc_seq: u64,
    /// Channel to the calculator worker: `qalc` is a fork and must not run on
    /// the UI thread.
    calc_tx: std::sync::mpsc::Sender<(u64, String)>,
    calc_rx: std::sync::mpsc::Receiver<(u64, String)>,

    /// Slide-in progress 0..1.
    anim: Anim,
    clock: Clock,

    /// Geometry recorded during the last draw.
    dock: Rect,
    items: Vec<(usize, Rect)>,
    clear_btn: Rect,
    /// Screen height of the last draw, for the visible-row cap.
    screen_h: f64,
    /// Set when the launcher must terminate (Escape, click outside, focus
    /// lost). The module is on-demand, so closing it means exiting.
    exit: bool,
}

impl Launcher {
    pub fn new() -> Self {
        let config = maple_config::Config::load()
            .map(|c| c.modules.launcher)
            .unwrap_or_default();
        let registry = AppRegistry::load(&config);
        let actions = default_actions(&config);
        let (calc_tx, calc_rx) = std::sync::mpsc::channel();
        Launcher {
            config,
            registry,
            actions,
            wallpapers: Vec::new(),
            wallpapers_loaded: false,
            visible: false,
            query: String::new(),
            cursor: 0,
            results: Vec::new(),
            selected: 0,
            hovered: None,
            scroll: 0,
            mode: SearchMode::Apps,
            calc_result: String::new(),
            calc_pending: false,
            calc_seq: 0,
            calc_tx,
            calc_rx,
            anim: Anim::new(0.0),
            clock: Clock::new(),
            dock: Rect::default(),
            items: Vec::new(),
            clear_btn: Rect::default(),
            screen_h: 1080.0,
            exit: false,
        }
    }

    /// How many rows fit on screen.
    fn visible_cap(&self) -> usize {
        let item_h = 50.0;
        let spacing = 4.0;
        let max_list_h = (self.screen_h * 0.50 - 76.0).max(item_h);
        let fit = ((max_list_h + spacing) / (item_h + spacing)).floor().max(1.0) as usize;
        self.config.max_shown.min(fit)
    }

    fn clamp_selection(&mut self) {
        let cap = self.visible_cap();
        if self.results.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.selected >= self.results.len() {
            self.selected = self.results.len() - 1;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + cap {
            self.scroll = self.selected + 1 - cap;
        }
        let max_scroll = self.results.len().saturating_sub(cap);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    fn open(&mut self) {
        if self.visible {
            return;
        }
        self.visible = true;
        self.reset_search();
        self.anim.snap(0.0);
        self.anim.to(1.0, 160);
        self.clock.reset();
    }

    fn close(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.anim.snap(0.0);
        self.hovered = None;
        self.wallpapers.clear();
        self.wallpapers_loaded = false;
    }

    fn reset_search(&mut self) {
        self.query.clear();
        self.cursor = 0;
        self.selected = 0;
        self.hovered = None;
        self.scroll = 0;
        self.calc_result.clear();
        self.calc_pending = false;
        self.refresh_results();
    }

    fn refresh_results(&mut self) {
        self.mode = detect_mode(&self.query, &self.config);
        match self.mode {
            SearchMode::Apps => {
                self.results = search_apps(&self.query, &self.registry.apps, &self.config);
            }
            SearchMode::Actions => {
                self.results = search_actions(&self.query, &self.actions, &self.config);
            }
            SearchMode::Calc => {
                let prefix = format!("{}calc", self.config.action_prefix);
                let expr = self
                    .query
                    .strip_prefix(&prefix)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                self.results = vec![ResultItem::Calc {
                    expr: expr.clone(),
                    result: self.calc_result.clone(),
                }];
                if expr.is_empty() {
                    self.calc_result.clear();
                    self.calc_pending = false;
                } else {
                    // `qalc` is a fork: evaluate off the UI thread and pick the
                    // answer up on a later tick.
                    self.calc_seq += 1;
                    self.calc_pending = true;
                    let seq = self.calc_seq;
                    let tx = self.calc_tx.clone();
                    std::thread::spawn(move || {
                        let out = eval_qalc(&expr);
                        let _ = tx.send((seq, out));
                    });
                }
            }
            SearchMode::Wallpaper => {
                if !self.wallpapers_loaded {
                    let dir = self
                        .config
                        .wallpaper_dir
                        .clone()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| apps::home_dir().join("Imagenes/wallpapers"));
                    self.wallpapers = scan_wallpapers(&dir);
                    self.wallpapers_loaded = true;
                }
                self.results = search_wallpapers(&self.query, &self.wallpapers, &self.config);
            }
        }
        self.selected = 0;
        self.scroll = 0;
    }

    fn activate(&mut self, idx: usize) {
        let Some(item) = self.results.get(idx).cloned() else { return };
        match item {
            ResultItem::App { app_idx, .. } => {
                self.registry.launch(app_idx, &self.config);
                self.close();
                self.exit = true;
            }
            ResultItem::Action(act) => match act.kind {
                ActionKind::Autocomplete(sub) => {
                    self.query = format!("{}{} ", self.config.action_prefix, sub);
                    self.cursor = self.query.len();
                    self.refresh_results();
                }
                ActionKind::Command(cmd) => {
                    run_action(&cmd);
                    self.close();
                    self.exit = true;
                }
            },
            ResultItem::Calc { result, .. } => {
                if !result.is_empty() {
                    copy_to_clipboard(&result);
                    self.close();
                    self.exit = true;
                }
            }
            ResultItem::Wallpaper { path, .. } => {
                apply_wallpaper(&path);
                self.close();
                self.exit = true;
            }
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.results.is_empty() {
            return;
        }
        let len = self.results.len() as isize;
        let next = (self.selected as isize + delta).rem_euclid(len);
        self.selected = next as usize;
    }

    fn handle_key(&mut self, keysym: smithay_client_toolkit::seat::keyboard::Keysym, mods: smithay_client_toolkit::seat::keyboard::Modifiers) {
        use smithay_client_toolkit::seat::keyboard::Keysym;
        let ctrl = mods.ctrl;
        let shift = mods.shift;

        match keysym {
            Keysym::Escape => {
                // On-demand module: closing means exiting, the same way the
                // settings panel and the sidebar do. Merely setting
                // `visible = false` left the last frame painted on screen
                // because `draw()` returns early without clearing.
                self.close();
                self.exit = true;
                return;
            }
            Keysym::Return | Keysym::KP_Enter => {
                self.activate(self.selected);
                return;
            }
            Keysym::Down | Keysym::KP_Down => {
                self.move_selection(1);
                return;
            }
            Keysym::Up | Keysym::KP_Up => {
                self.move_selection(-1);
                return;
            }
            Keysym::Tab => {
                self.move_selection(if shift { -1 } else { 1 });
                return;
            }
            Keysym::ISO_Left_Tab => {
                self.move_selection(-1);
                return;
            }
            Keysym::Page_Down => {
                let cap = self.visible_cap() as isize;
                if !self.results.is_empty() {
                    self.selected = (self.selected + cap as usize).min(self.results.len() - 1);
                }
                return;
            }
            Keysym::Page_Up => {
                let cap = self.visible_cap();
                self.selected = self.selected.saturating_sub(cap);
                return;
            }
            Keysym::BackSpace => {
                if self.cursor > 0 {
                    if ctrl {
                        let before = &self.query[..self.cursor];
                        let trimmed = before.trim_end();
                        let new_pos = trimmed
                            .rfind(char::is_whitespace)
                            .map(|i| i + 1)
                            .unwrap_or(0);
                        self.query.drain(new_pos..self.cursor);
                        self.cursor = new_pos;
                    } else {
                        let prev = self.query[..self.cursor]
                            .char_indices()
                            .last()
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        self.query.drain(prev..self.cursor);
                        self.cursor = prev;
                    }
                    self.refresh_results();
                }
                return;
            }
            Keysym::Delete => {
                if self.cursor < self.query.len() {
                    let next = self.query[self.cursor..]
                        .chars()
                        .next()
                        .map(|c| self.cursor + c.len_utf8())
                        .unwrap_or(self.cursor);
                    self.query.drain(self.cursor..next);
                    self.refresh_results();
                }
                return;
            }
            Keysym::Left => {
                if self.cursor > 0 {
                    self.cursor = self.query[..self.cursor]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                }
                return;
            }
            Keysym::Right => {
                if self.cursor < self.query.len() {
                    if let Some(ch) = self.query[self.cursor..].chars().next() {
                        self.cursor += ch.len_utf8();
                    }
                }
                return;
            }
            Keysym::Home => {
                self.cursor = 0;
                return;
            }
            Keysym::End => {
                self.cursor = self.query.len();
                return;
            }
            _ => {}
        }

        if ctrl {
            if keysym == Keysym::u || keysym == Keysym::U {
                self.reset_search();
                return;
            }
            if keysym == Keysym::n
                || keysym == Keysym::N
                || (self.config.vim_keybinds && (keysym == Keysym::j || keysym == Keysym::J))
            {
                self.move_selection(1);
                return;
            }
            if keysym == Keysym::p
                || keysym == Keysym::P
                || (self.config.vim_keybinds && (keysym == Keysym::k || keysym == Keysym::K))
            {
                self.move_selection(-1);
                return;
            }
            return;
        }

        if let Some(ch) = keysym.key_char() {
            if !ch.is_control() {
                self.query.insert(self.cursor, ch);
                self.cursor += ch.len_utf8();
                self.refresh_results();
            }
        }
    }
}

impl Module for Launcher {
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        if self.visible {
            InputRegion::Full
        } else {
            InputRegion::Empty
        }
    }

    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {
        self.registry.reload(&self.config);
        self.actions = default_actions(&self.config);
        // The module is spawned on demand by `maple-shell toggle-launcher`, so
        // starting it means "show the launcher": without this the process ran
        // with `visible == false` and painted nothing.
        self.open();
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let theme = &theme.for_component("launcher");
        if !self.visible {
            return;
        }
        let screen_w = size.width as f64;
        let screen_h = size.height as f64;
        self.screen_h = screen_h;

        let pad = theme.px(16.0);
        let item_h = theme.px(50.0);
        let item_gap = theme.px(4.0);
        let search_h = theme.px(44.0);

        let dock_w = theme.px(630.0).min((screen_w - theme.px(32.0)).max(theme.px(320.0)));
        let dock_x = ((screen_w - dock_w) * 0.5).round();

        let visible_cap = self.visible_cap();
        self.clamp_selection();

        let shown_count = if self.results.is_empty() {
            1
        } else {
            self.results.len().min(visible_cap)
        };
        let list_h = if self.results.is_empty() {
            theme.px(56.0)
        } else {
            shown_count as f64 * item_h + (shown_count.saturating_sub(1)) as f64 * item_gap
        };

        let dock_h = pad + list_h + theme.px(12.0) + search_h + pad;
        let base_y = screen_h - dock_h;
        let progress = self.anim.value_f64();
        let slide_offset = (dock_h + theme.px(24.0)) * (1.0 - progress);
        let dock_y = (base_y + slide_offset).round();
        let alpha = progress.clamp(0.0, 1.0);

        self.items.clear();
        self.dock = Rect { x: dock_x, y: dock_y, w: dock_w, h: dock_h };
        if alpha <= 0.001 || dock_y >= screen_h {
            self.dock = Rect::default();
            return;
        }

        // Dock background: rounded on top, flush with the bottom edge.
        fill_rounded(
            cr,
            dock_x,
            dock_y,
            dock_w,
            dock_h + 2.0,
            theme.rounding.large as f64,
            theme.surface_for("launcher", 1).with_alpha((1.0 - theme.transparency_for("launcher")) * alpha as f32),
        );
        stroke_rounded(
            cr,
            dock_x,
            dock_y,
            dock_w,
            dock_h + 2.0,
            theme.rounding.large as f64,
            1.0,
            theme.colors.primary.with_alpha((0.25 * alpha) as f32),
        );

        let list_x = dock_x + pad;
        let list_y = dock_y + pad;
        let list_w = dock_w - pad * 2.0;

        if self.results.is_empty() {
            let (icon, msg, sub) = if self.mode == SearchMode::Wallpaper {
                (
                    "wallpaper",
                    "Sin fondos",
                    "Revisa la carpeta de fondos en Ajustes",
                )
            } else {
                ("manage_search", "Sin resultados", "Prueba con otra búsqueda")
            };
            let cx = list_x + list_w * 0.5 - theme.px(120.0);
            draw_icon(
                cr,
                theme,
                icon,
                theme.px(28.0),
                theme.colors.on_layer1,
                0.7 * alpha,
                cx + theme.px(14.0),
                list_y + list_h * 0.5,
            );
            draw_text(
                cr,
                msg,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                alpha,
                cx + theme.px(40.0),
                list_y + theme.px(10.0),
                Some(theme.px(220.0)),
                true,
            );
            draw_text(
                cr,
                sub,
                &theme.fonts.family.main,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.6 * alpha,
                cx + theme.px(40.0),
                list_y + theme.px(30.0),
                Some(theme.px(280.0)),
                true,
            );
        } else {
            let end = (self.scroll + visible_cap).min(self.results.len());
            let has_scrollbar = self.results.len() > visible_cap;
            let row_w = if has_scrollbar { list_w - theme.px(10.0) } else { list_w };

            for (vis_idx, real_idx) in (self.scroll..end).enumerate() {
                let ry = list_y + vis_idx as f64 * (item_h + item_gap);
                let rect = Rect { x: list_x, y: ry, w: row_w, h: item_h };
                self.items.push((real_idx, rect));

                let is_selected = real_idx == self.selected;
                let is_hovered = self.hovered == Some(real_idx);
                if is_selected || is_hovered {
                    fill_rounded(
                        cr,
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h,
                        theme.rounding.normal as f64,
                        theme.colors.on_layer1.with_alpha(
                            (if is_selected { 0.10 } else { 0.05 }) * alpha as f32,
                        ),
                    );
                }

                let item = &self.results[real_idx];
                match item {
                    ResultItem::App {
                        name,
                        sub,
                        icon_name,
                        is_fav,
                        ..
                    } => {
                        let icon_size = theme.px(34.0);
                        let ix = rect.x + theme.px(10.0);
                        let iy = rect.y + (item_h - icon_size) * 0.5;
                        // Real icon through the shell's resolver; falls back to
                        // a Material Symbol when the app ships none.
                        if !maple_core::appicon::draw_app_icon(
                            cr,
                            icon_name,
                            name,
                            icon_size,
                            ix + icon_size * 0.5,
                            iy + icon_size * 0.5,
                        ) {
                            draw_icon(
                                cr,
                                theme,
                                "apps",
                                theme.px(24.0),
                                theme.colors.on_layer1,
                                0.7 * alpha,
                                ix + icon_size * 0.5,
                                rect.y + item_h * 0.5,
                            );
                        }

                        let fav_w = if *is_fav { theme.px(28.0) } else { 0.0 };
                        let text_x = ix + icon_size + theme.px(12.0);
                        let text_max_w =
                            (rect.w - (text_x - rect.x) - theme.px(16.0) - fav_w).max(theme.px(60.0));

                        draw_text(
                            cr,
                            name,
                            &theme.fonts.family.main,
                            theme.fonts.size.small as f64,
                            pango::Weight::Medium,
                            theme.colors.on_layer1,
                            alpha,
                            text_x,
                            rect.y + theme.px(8.0),
                            Some(text_max_w),
                            true,
                        );
                        draw_text(
                            cr,
                            sub,
                            &theme.fonts.family.main,
                            theme.fonts.size.smallest as f64,
                            pango::Weight::Normal,
                            theme.colors.on_layer1,
                            0.6 * alpha,
                            text_x,
                            rect.y + theme.px(27.0),
                            Some(text_max_w),
                            true,
                        );

                        if *is_fav {
                            draw_icon(
                                cr,
                                theme,
                                "favorite",
                                theme.px(16.0),
                                theme.colors.primary,
                                alpha,
                                rect.x + rect.w - theme.px(18.0),
                                rect.y + item_h * 0.5,
                            );
                        }
                    }
                    ResultItem::Action(action) => {
                        let ix = rect.x + theme.px(12.0);
                        draw_icon(
                            cr,
                            theme,
                            &action.icon,
                            theme.px(24.0),
                            theme.colors.on_layer1,
                            0.7 * alpha,
                            ix + theme.px(12.0),
                            rect.y + item_h * 0.5,
                        );
                        let text_x = ix + theme.px(36.0);
                        let text_max_w =
                            (rect.w - (text_x - rect.x) - theme.px(12.0)).max(theme.px(60.0));
                        draw_text(
                            cr,
                            &action.name,
                            &theme.fonts.family.main,
                            theme.fonts.size.small as f64,
                            pango::Weight::Medium,
                            theme.colors.on_layer1,
                            alpha,
                            text_x,
                            rect.y + theme.px(8.0),
                            Some(text_max_w),
                            true,
                        );
                        draw_text(
                            cr,
                            &action.desc,
                            &theme.fonts.family.main,
                            theme.fonts.size.smallest as f64,
                            pango::Weight::Normal,
                            theme.colors.on_layer1,
                            0.6 * alpha,
                            text_x,
                            rect.y + theme.px(27.0),
                            Some(text_max_w),
                            true,
                        );
                    }
                    ResultItem::Calc { expr, result } => {
                        let ix = rect.x + theme.px(12.0);
                        draw_icon(
                            cr,
                            theme,
                            "calculate",
                            theme.px(24.0),
                            theme.colors.on_layer1,
                            0.7 * alpha,
                            ix + theme.px(12.0),
                            rect.y + item_h * 0.5,
                        );
                        let has_expr = !expr.trim().is_empty();
                        let label = if !has_expr {
                            "Escribe una expresión".to_string()
                        } else if self.calc_pending {
                            "Calculando…".to_string()
                        } else if result.is_empty() {
                            "Sin resultado".to_string()
                        } else {
                            result.clone()
                        };
                        let color = if !has_expr {
                            theme.colors.on_layer1
                        } else if label.starts_with("error:") || label.starts_with("warning:") {
                            theme.colors.error
                        } else {
                            theme.colors.on_layer1
                        };
                        let text_x = ix + theme.px(36.0);
                        let badge_w = if !result.is_empty() && has_expr {
                            theme.px(70.0)
                        } else {
                            0.0
                        };
                        let text_max_w =
                            (rect.w - (text_x - rect.x) - theme.px(14.0) - badge_w).max(theme.px(60.0));
                        draw_text(
                            cr,
                            &label,
                            &theme.fonts.family.main,
                            theme.fonts.size.small as f64,
                            pango::Weight::Medium,
                            color,
                            if has_expr { alpha } else { 0.6 * alpha },
                            text_x,
                            rect.y + theme.px(14.0),
                            Some(text_max_w),
                            true,
                        );
                        if !result.is_empty() && has_expr {
                            let bw = theme.px(64.0);
                            let bh = theme.px(26.0);
                            let bx = rect.x + rect.w - bw - theme.px(10.0);
                            let by = rect.y + (item_h - bh) * 0.5;
                            fill_rounded(
                                cr,
                                bx,
                                by,
                                bw,
                                bh,
                                bh / 2.0,
                                theme.colors.tertiary.with_alpha(alpha as f32),
                            );
                            draw_text(
                                cr,
                                "Copiar",
                                &theme.fonts.family.main,
                                theme.fonts.size.smallest as f64,
                                pango::Weight::Medium,
                                theme.colors.on_tertiary,
                                alpha,
                                bx + theme.px(12.0),
                                by + theme.px(5.0),
                                None,
                                false,
                            );
                        }
                    }
                    ResultItem::Wallpaper { name, path } => {
                        let tx = rect.x + theme.px(10.0);
                        draw_icon(
                            cr,
                            theme,
                            "image",
                            theme.px(24.0),
                            theme.colors.on_layer1,
                            0.7 * alpha,
                            tx + theme.px(14.0),
                            rect.y + item_h * 0.5,
                        );
                        let text_x = tx + theme.px(40.0);
                        let text_max_w =
                            (rect.w - (text_x - rect.x) - theme.px(12.0)).max(theme.px(60.0));
                        draw_text(
                            cr,
                            name,
                            &theme.fonts.family.main,
                            theme.fonts.size.small as f64,
                            pango::Weight::Medium,
                            theme.colors.on_layer1,
                            alpha,
                            text_x,
                            rect.y + theme.px(8.0),
                            Some(text_max_w),
                            true,
                        );
                        draw_text(
                            cr,
                            &path.to_string_lossy(),
                            &theme.fonts.family.main,
                            theme.fonts.size.smallest as f64,
                            pango::Weight::Normal,
                            theme.colors.on_layer1,
                            0.55 * alpha,
                            text_x,
                            rect.y + theme.px(27.0),
                            Some(text_max_w),
                            true,
                        );
                    }
                }
            }

            // Scrollbar.
            if has_scrollbar {
                let track_x = list_x + list_w - theme.px(4.0);
                let total = self.results.len() as f64;
                let vis = visible_cap as f64;
                let thumb_h = (list_h * (vis / total)).max(theme.px(24.0));
                let max_scroll = (self.results.len() - visible_cap) as f64;
                let frac = if max_scroll > 0.0 {
                    self.scroll as f64 / max_scroll
                } else {
                    0.0
                };
                let thumb_y = list_y + (list_h - thumb_h) * frac;
                fill_rounded(
                    cr,
                    track_x,
                    thumb_y,
                    theme.px(3.0),
                    thumb_h,
                    theme.px(1.5),
                    theme.colors.on_layer1.with_alpha((0.45 * alpha) as f32),
                );
            }
        }

        // ---- Search pill ----
        let sb_y = list_y + list_h + theme.px(12.0);
        let sb = Rect { x: list_x, y: sb_y, w: list_w, h: search_h };
        fill_rounded(
            cr,
            sb.x,
            sb.y,
            sb.w,
            sb.h,
            sb.h / 2.0,
            theme.surface_for("launcher", 2).with_alpha((0.72 * alpha) as f32),
        );
        stroke_rounded(
            cr,
            sb.x,
            sb.y,
            sb.w,
            sb.h,
            sb.h / 2.0,
            1.0,
            theme.colors.outline_variant.with_alpha((0.35 * alpha) as f32),
        );

        draw_icon(
            cr,
            theme,
            "search",
            theme.px(18.0),
            theme.colors.on_layer1,
            0.7 * alpha,
            sb.x + theme.px(24.0),
            sb.y + search_h * 0.5,
        );

        let input_x = sb.x + theme.px(44.0);
        let clear_reserve = if self.query.is_empty() {
            theme.px(16.0)
        } else {
            theme.px(42.0)
        };
        let input_max_w = (sb.w - theme.px(44.0) - clear_reserve).max(theme.px(40.0));

        if self.query.is_empty() {
            let ph = format!("Escribe \"{}\" para comandos", self.config.action_prefix);
            draw_text(
                cr,
                &ph,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.55 * alpha,
                input_x,
                sb.y + theme.px(12.0),
                Some(input_max_w),
                true,
            );
            fill_rounded(
                cr,
                input_x,
                sb.y + theme.px(13.0),
                theme.px(1.5),
                search_h - theme.px(26.0),
                0.75,
                theme.colors.primary.with_alpha((0.9 * alpha) as f32),
            );
        } else {
            // Caret position from pango, so it lands between the right glyphs.
            let layout = pangocairo::functions::create_layout(cr);
            let mut desc = pango::FontDescription::from_string(&theme.fonts.family.main);
            desc.set_weight(pango::Weight::Normal);
            desc.set_absolute_size(theme.fonts.size.small as f64 * pango::SCALE as f64);
            layout.set_font_description(Some(&desc));
            layout.set_text(&self.query);
            let (_tw, th) = layout.pixel_size();
            let caret_pos = layout.index_to_pos(self.cursor.min(self.query.len()) as i32);
            let caret_x_in_text = caret_pos.x() as f64 / pango::SCALE as f64;
            let scroll_x = if caret_x_in_text > input_max_w - 4.0 {
                caret_x_in_text - (input_max_w - 4.0)
            } else {
                0.0
            };

            cr.save().ok();
            cr.rectangle(input_x, sb.y, input_max_w, search_h);
            cr.clip();
            let text_y = sb.y + (search_h - th as f64) * 0.5;
            cr.move_to(input_x - scroll_x, text_y);
            cr.set_source_rgba(
                theme.colors.on_layer1.r as f64,
                theme.colors.on_layer1.g as f64,
                theme.colors.on_layer1.b as f64,
                alpha,
            );
            pangocairo::functions::show_layout(cr, &layout);
            let cx = (input_x - scroll_x + caret_x_in_text).clamp(input_x, input_x + input_max_w - 2.0);
            fill_rounded(
                cr,
                cx,
                sb.y + theme.px(12.0),
                theme.px(1.5),
                search_h - theme.px(24.0),
                0.75,
                theme.colors.primary.with_alpha((0.95 * alpha) as f32),
            );
            cr.restore().ok();

            // Clear button.
            let cbtn = Rect {
                x: sb.x + sb.w - theme.px(36.0),
                y: sb.y + theme.px(6.0),
                w: theme.px(32.0),
                h: theme.px(32.0),
            };
            self.clear_btn = cbtn;
            draw_icon(
                cr,
                theme,
                "close",
                theme.px(17.0),
                theme.colors.on_layer1,
                0.7 * alpha,
                cbtn.x + cbtn.w * 0.5,
                cbtn.y + cbtn.h * 0.5,
            );
        }
        if self.query.is_empty() {
            self.clear_btn = Rect::default();
        }
        let _ = measure_text("x", &theme.fonts.family.main, 10.0, pango::Weight::Normal);
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Tick => {
                let dt = self.clock.tick();
                let mut dirty = self.anim.advance(dt);
                // Pick up a calculator answer that landed.
                if let Ok((seq, out)) = self.calc_rx.try_recv() {
                    if seq == self.calc_seq {
                        self.calc_pending = false;
                        self.calc_result = out;
                        if let Some(ResultItem::Calc { expr, .. }) = self.results.first().cloned() {
                            self.results = vec![ResultItem::Calc {
                                expr,
                                result: self.calc_result.clone(),
                            }];
                        }
                        dirty = true;
                    }
                }
                if dirty {
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            ModuleEvent::Bus(msg) if msg.topic == "launcher.toggle" => {
                if self.visible {
                    self.close();
                } else {
                    self.open();
                }
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "launcher.open" => {
                self.open();
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "launcher.close" => {
                self.close();
                Flow::Redraw
            }
            ModuleEvent::Bus(msg) if msg.topic == "launcher.reload" => {
                self.registry.reload(&self.config);
                self.actions = default_actions(&self.config);
                self.wallpapers_loaded = false;
                if self.visible {
                    self.refresh_results();
                }
                Flow::Redraw
            }
            ModuleEvent::Key(keysym, mods) => {
                if !self.visible {
                    return Flow::Idle;
                }
                self.handle_key(keysym, mods);
                if self.exit {
                    return Flow::Exit;
                }
                Flow::Redraw
            }
            ModuleEvent::PointerMove(x, y) => {
                if !self.visible {
                    return Flow::Idle;
                }
                let new_hover = self
                    .items
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(i, _)| *i);
                if new_hover != self.hovered {
                    self.hovered = new_hover;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::PointerPress(1, x, y) => {
                if !self.visible {
                    return Flow::Idle;
                }
                if !self.dock.contains(x, y) {
                    self.close();
                    return Flow::Exit;
                }
                if self.clear_btn.contains(x, y) && !self.query.is_empty() {
                    self.reset_search();
                    return Flow::Redraw;
                }
                if let Some((idx, _)) = self
                    .items
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .copied()
                {
                    self.selected = idx;
                    self.activate(idx);
                    if self.exit {
                        return Flow::Exit;
                    }
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            ModuleEvent::Scroll(delta) => {
                if !self.visible || self.results.is_empty() {
                    return Flow::Idle;
                }
                let cap = self.visible_cap();
                let max_scroll = self.results.len().saturating_sub(cap);
                if delta > 0.0 {
                    self.scroll = (self.scroll + 1).min(max_scroll);
                } else {
                    self.scroll = self.scroll.saturating_sub(1);
                }
                if self.selected < self.scroll {
                    self.selected = self.scroll;
                } else if self.selected >= self.scroll + cap {
                    self.selected = self.scroll + cap - 1;
                }
                Flow::Redraw
            }
            ModuleEvent::FocusLost => {
                // Clicking anywhere else closes the launcher, like a popup.
                if self.visible {
                    self.close();
                    return Flow::Exit;
                }
                Flow::Idle
            }
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

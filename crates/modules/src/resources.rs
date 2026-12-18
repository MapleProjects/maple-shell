//! Resources panel: detailed system usage shown next to the bar when the
//! resource ring is clicked. CPU, RAM, swap, disk, temperature and the top
//! processes by CPU.

use maple_core::render::{draw_icon, draw_text, fill_rounded, measure_text, paint_progress, stroke_rounded};
use maple_core::{Flow, InputRegion, Module, ModuleEvent, SurfaceSize};
use maple_theme::Theme;
use pangocairo::cairo::Context;
use pangocairo::pango;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};

/// Width of the bar, so the panel starts right after it.
fn bar_width() -> i32 {
    maple_config::Config::load()
        .map(|c| {
            let t = c.theme();
            t.pxi(t.sizes.vertical_bar_width as f64) as i32
        })
        .unwrap_or(46)
}

pub fn spec() -> maple_core::Spec {
    maple_core::Spec::new(
        "maple-resources",
        Layer::Overlay,
        Anchor::TOP | Anchor::LEFT,
    )
    .size(Some(330), Some(430))
    .keyboard(KeyboardInteractivity::OnDemand)
    .exclusive_zone(-1)
    // Sit to the right of the bar instead of underneath it.
    .margin(0, 0, 0, bar_width())
    .tick(std::time::Duration::from_secs(2))
    .topics(&["resources.", "theme."])
}

#[derive(Debug, Clone, Default)]
struct Stats {
    cpu: f64,
    mem: f64,
    mem_used_gb: f64,
    mem_total_gb: f64,
    swap: f64,
    disk: f64,
    temp: Option<f64>,
    processes: Vec<(String, f64)>,
}

pub struct ResourcesPanel {
    stats: Stats,
}

impl ResourcesPanel {
    pub fn new() -> Self {
        ResourcesPanel { stats: Stats::default() }
    }

    /// Top processes by CPU, read from `ps` (cheap enough every 2s).
    fn top_processes() -> Vec<(String, f64)> {
        let Ok(out) = std::process::Command::new("ps")
            .args(["-eo", "comm=,pcpu=", "--sort=-pcpu"])
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .take(6)
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let name = it.next()?.to_string();
                let cpu: f64 = it.next()?.parse().ok()?;
                Some((name, cpu))
            })
            .collect()
    }
}

impl Module for ResourcesPanel {
    fn input_region(&self, _theme: &Theme, _size: SurfaceSize) -> InputRegion {
        InputRegion::Full
    }

    fn init(&mut self, _theme: &Theme, _size: SurfaceSize) {
        self.stats.processes = Self::top_processes();
    }

    fn draw(&mut self, cr: &Context, theme: &Theme, size: SurfaceSize) {
        let w = size.width as f64;
        let h = size.height as f64;
        let margin = theme.sizes.hyprland_gaps_out as f64;
        let radius = theme.rounding.large as f64;

        // The surface is already positioned to the right of the bar (see
        // `spec`), so the panel starts a small margin in.
        let px = margin;
        let pw = w - margin * 2.0;
        fill_rounded(cr, px, margin, pw, h - margin * 2.0, radius, theme.colors.layer1_base);
        stroke_rounded(cr, px, margin, pw, h - margin * 2.0, radius, 1.0, theme.colors.layer0_border);

        let mut y = margin + theme.px(14.0);
        let x = px + theme.px(16.0);
        let cw = pw - theme.px(32.0);

        // Header.
        draw_icon(cr, theme, "monitoring", theme.px(18.0), theme.colors.primary, 1.0, x + theme.px(9.0), y + theme.px(9.0));
        draw_text(
            cr,
            "Recursos del sistema",
            &theme.fonts.family.title,
            theme.fonts.size.normal as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            1.0,
            x + theme.px(24.0),
            y,
            Some(cw - theme.px(24.0)),
            true,
        );
        y += theme.px(30.0);

        // Bars: CPU, RAM, swap, disk.
        let rows: [(&str, &str, f64, String); 4] = [
            ("memory", "CPU", self.stats.cpu, format!("{:.0}%", self.stats.cpu * 100.0)),
            (
                "developer_board",
                "RAM",
                self.stats.mem,
                format!("{:.1}/{:.1} GB", self.stats.mem_used_gb, self.stats.mem_total_gb),
            ),
            ("swap_horiz", "Swap", self.stats.swap, format!("{:.0}%", self.stats.swap * 100.0)),
            ("hard_drive", "Disco", self.stats.disk, format!("{:.0}%", self.stats.disk * 100.0)),
        ];
        for (icon, label, value, detail) in rows {
            draw_icon(cr, theme, icon, theme.px(15.0), theme.colors.on_layer1, 0.8, x + theme.px(7.0), y + theme.px(8.0));
            draw_text(
                cr,
                label,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Medium,
                theme.colors.on_layer1,
                1.0,
                x + theme.px(20.0),
                y,
                Some(cw * 0.4),
                true,
            );
            let (dw, _) = measure_text(&detail, &theme.fonts.family.numbers, theme.fonts.size.small as f64, pango::Weight::Normal);
            draw_text(
                cr,
                &detail,
                &theme.fonts.family.numbers,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.7,
                x + cw - dw,
                y,
                None,
                false,
            );
            y += theme.px(20.0);
            paint_progress(cr, theme, x, y, cw, theme.px(5.0), theme.px(2.5), value);
            y += theme.px(16.0);
        }

        // Temperature.
        if let Some(t) = self.stats.temp {
            let color = if t >= 85.0 { theme.colors.error } else { theme.colors.on_layer1 };
            draw_icon(cr, theme, "thermostat", theme.px(15.0), color, 0.8, x + theme.px(7.0), y + theme.px(8.0));
            let text = format!("Temperatura  {t:.0} °C");
            draw_text(
                cr,
                &text,
                &theme.fonts.family.main,
                theme.fonts.size.small as f64,
                pango::Weight::Normal,
                color,
                0.9,
                x + theme.px(20.0),
                y,
                Some(cw),
                true,
            );
            y += theme.px(26.0);
        }

        // Divider.
        fill_rounded(cr, x, y, cw, 1.0, 0.5, theme.colors.outline_variant);
        y += theme.px(12.0);

        // Top processes.
        draw_text(
            cr,
            "Procesos con más CPU",
            &theme.fonts.family.main,
            theme.fonts.size.smallest as f64,
            pango::Weight::Semibold,
            theme.colors.on_layer1,
            0.6,
            x,
            y,
            Some(cw),
            true,
        );
        y += theme.px(18.0);
        for (name, cpu) in &self.stats.processes {
            if y + theme.px(18.0) > h - margin {
                break;
            }
            let short = if name.len() > 18 { &name[..18] } else { name };
            draw_text(
                cr,
                short,
                &theme.fonts.family.monospace,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.on_layer1,
                0.85,
                x,
                y,
                Some(cw * 0.7),
                true,
            );
            let val = format!("{cpu:.1}%");
            let (vw, _) = measure_text(&val, &theme.fonts.family.numbers, theme.fonts.size.smallest as f64, pango::Weight::Normal);
            draw_text(
                cr,
                &val,
                &theme.fonts.family.numbers,
                theme.fonts.size.smallest as f64,
                pango::Weight::Normal,
                theme.colors.primary,
                0.9,
                x + cw - vw,
                y,
                None,
                false,
            );
            y += theme.px(17.0);
        }
    }

    fn event(&mut self, ev: ModuleEvent, _theme: &Theme) -> Flow {
        match ev {
            ModuleEvent::Bus(msg) if msg.topic == "resources.state" => {
                let p = &msg.payload;
                self.stats.cpu = p["cpu_percent"].as_f64().unwrap_or(0.0) / 100.0;
                self.stats.mem = p["mem_percent"].as_f64().unwrap_or(0.0) / 100.0;
                self.stats.mem_used_gb = p["mem_used_kb"].as_f64().unwrap_or(0.0) / 1_048_576.0;
                self.stats.mem_total_gb = p["mem_total_kb"].as_f64().unwrap_or(0.0) / 1_048_576.0;
                self.stats.swap = p["swap_percent"].as_f64().unwrap_or(0.0) / 100.0;
                self.stats.disk = p["disk_percent"].as_f64().unwrap_or(0.0) / 100.0;
                self.stats.temp = p["cpu_temp"].as_f64();
                Flow::Redraw
            }
            ModuleEvent::Tick => {
                self.stats.processes = Self::top_processes();
                Flow::Redraw
            }
            ModuleEvent::Key(keysym, _) => {
                if keysym == smithay_client_toolkit::seat::keyboard::Keysym::Escape {
                    return Flow::Exit;
                }
                Flow::Idle
            }
            ModuleEvent::PointerPress(3, _, _) => return Flow::Exit,
            ModuleEvent::Configure(_) | ModuleEvent::ThemeChanged(_) => Flow::Redraw,
            _ => Flow::Idle,
        }
    }
}

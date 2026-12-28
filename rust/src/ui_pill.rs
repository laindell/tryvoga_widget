use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};

use crate::api::{format_duration_lang, AlertLevel, RegionStatus, SimpleDateTime};
use crate::d2d::{pt, rectf, D2dContext, LayeredSurface};
use crate::map_renderer::draw_ukraine_map;
use crate::provider::TerritoryAlertState;
use crate::regions::region_by_id;
use crate::taskbar::TaskbarLayout;
use crate::theme_sync::{Rgba, TaskbarAppearance};
use windows::Win32::Foundation::HWND;

pub(crate) fn draw_status_bar(
    d2d: &D2dContext,
    bar: D2D_RECT_F,
    rad: f32,
    horizontal_bar: bool,
    level: AlertLevel,
    line_col: Rgba,
    is_light: bool,
) {
    if level != AlertLevel::Nearby {
        d2d.fill_rr(bar, rad, line_col);
        return;
    }
    let green = if is_light {
        Rgba::hex(0x137333, 1.0)
    } else {
        Rgba::hex(0x42ba7c, 1.0)
    };
    d2d.fill_rr(bar, rad, green);

    let (start, end) = if horizontal_bar {
        (pt(bar.left, bar.top), pt(bar.left + (bar.right - bar.left) * 0.72, bar.top))
    } else {
        (pt(bar.left, bar.top), pt(bar.left, bar.top + (bar.bottom - bar.top) * 0.72))
    };
    let c0 = Rgba {
        a: if is_light { 0.84 } else { 0.80 },
        ..line_col
    };
    let c1 = Rgba { a: 0.0, ..line_col };
    if let Some(gb) = d2d.linear_gradient_brush(start, end, c0, c1) {
        unsafe {
            d2d.dc_rt.FillRoundedRectangle(
                &windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                    rect: bar,
                    radiusX: rad,
                    radiusY: rad,
                },
                &gb,
            );
        }
    }
}

pub struct PillRenderer {
    pub surface: LayeredSurface,
}

impl PillRenderer {
    pub fn new() -> Self {
        Self {
            surface: LayeredSurface::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        d2d: &D2dContext,
        hwnd: HWND,
        layout: &TaskbarLayout,
        status: &RegionStatus,
        alerts: &HashMap<&'static str, bool>,
        states: Option<&HashMap<&'static str, TerritoryAlertState>>,
        fetched_at: Option<SimpleDateTime>,
        appearance: &TaskbarAppearance,
        collapsed: bool,
        hovered: bool,
        en: bool,
    ) {
        let (px, py, pw, ph) = layout.to_phys(layout.pill_log);
        if !self.surface.ensure(pw, ph) {
            return;
        }
        if !self.surface.begin_draw(d2d, layout.dpr) {
            return;
        }

        let lw = layout.pill_log.w as f32;
        let lh = layout.pill_log.h as f32;
        let r = rectf(0.8, 0.8, lw - 1.6, lh - 1.6);
        let is_light = appearance.is_light;

        let line_col = match status.level {
            AlertLevel::Alert => {
                if is_light { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xff5a52, 1.0) }
            }
            AlertLevel::Nearby => status.nearby_threat.accent_color(is_light),
            AlertLevel::Warning => {
                if is_light { Rgba::hex(0x8a5a00, 1.0) } else { Rgba::hex(0xf2c14e, 1.0) }
            }
            AlertLevel::Uncertain => {
                if is_light { Rgba::hex(0xbe185d, 1.0) } else { Rgba::hex(0xf472b6, 1.0) }
            }
            AlertLevel::Clear => {
                if is_light { Rgba::hex(0x137333, 1.0) } else { Rgba::hex(0x56c288, 1.0) }
            }
            AlertLevel::NoData | AlertLevel::Error => {
                if is_light { Rgba::hex(0x737373, 1.0) } else { Rgba::hex(0x85858b, 1.0) }
            }
        };

        // Borderless indicator: only subtle neutral hover wash, no colored outline or fill!
        if hovered {
            let hf = if is_light { Rgba::u8(0, 0, 0, 16) } else { Rgba::u8(255, 255, 255, 22) };
            d2d.fill_rr(r, 6.0, hf);
        }

        if collapsed {
            let bar = if layout.is_vertical {
                let bw = (r.right - r.left - 14.0).max(16.0);
                let bh = 3.5;
                rectf((lw - bw) / 2.0, (lh - bh) / 2.0, bw, bh)
            } else {
                let bw = 3.5;
                let bh = (r.bottom - r.top - 10.0).max(12.0);
                rectf((lw - bw) / 2.0, (lh - bh) / 2.0, bw, bh)
            };
            draw_status_bar(d2d, bar, 1.75, layout.is_vertical, status.level, line_col, is_light);
            self.surface.end_draw_and_present(d2d, hwnd, px, py);
            return;
        }

        let fg_pri = if is_light { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xf3f3f3, 1.0) };
        let fg_sub = match status.level {
            AlertLevel::Alert => {
                if is_light { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xff7b72, 1.0) }
            }
            AlertLevel::Nearby => status.nearby_threat.accent_color(is_light),
            AlertLevel::Warning => {
                if is_light { Rgba::hex(0x8a5a00, 1.0) } else { Rgba::hex(0xf5c451, 1.0) }
            }
            AlertLevel::Uncertain => {
                if is_light { Rgba::hex(0xbe185d, 1.0) } else { Rgba::hex(0xf472b6, 1.0) }
            }
            _ => {
                if is_light { Rgba::hex(0x525252, 1.0) } else { Rgba::hex(0xb0b5bd, 1.0) }
            }
        };

        let mut region_short = region_by_id(status.region_id)
            .map(|i| i.display_short(en).to_string())
            .unwrap_or_else(|| if en { "Ukraine" } else { "Україна" }.to_string());
        let dur_txt = format_duration_lang(&status.changed_at, None, en);

        if layout.is_vertical {
            let v_bar = rectf(r.left + 10.0, r.top + 2.0, (r.right - r.left) - 20.0, 2.8);
            draw_status_bar(d2d, v_bar, 1.4, true, status.level, line_col, is_light);
            let map_h = ((r.bottom - r.top) * 0.42).clamp(20.0, 28.0);
            let map_rect = rectf(r.left + 4.0, r.top + 7.0, (r.right - r.left) - 8.0, map_h);
            draw_ukraine_map(d2d, map_rect, alerts, states, status.region_id, None, None, true, is_light, 2.0, false, false, 1.0, 0.0, 0.0, en);

            let tf = d2d.make_text_format("Segoe UI", 10.0, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let ty = map_rect.bottom + 1.0;
            d2d.draw_text(&region_short, &tf, rectf(r.left + 2.0, ty, (r.right - r.left) - 4.0, 14.0), fg_pri);

            let st_txt = match status.level {
                AlertLevel::Alert => {
                    let t = dur_txt.replace(" год ", "г ").replace(" хв", "хв");
                    if t.is_empty() || t.chars().count() > 8 {
                        if en { "Alert".to_string() } else { "Тривога".to_string() }
                    } else {
                        t
                    }
                }
                AlertLevel::Nearby => if en { "Nearby" } else { "Поруч" }.to_string(),
                AlertLevel::Warning => if en { "Yellow" } else { "Жовтий" }.to_string(),
                AlertLevel::Uncertain => if en { "Mixed" } else { "Спірно" }.to_string(),
                AlertLevel::Clear => if en { "Clear" } else { "Тихо" }.to_string(),
                AlertLevel::NoData => if en { "N/A" } else { "Н/Д" }.to_string(),
                AlertLevel::Error => "...".to_string(),
            };
            let sw = if matches!(status.level, AlertLevel::Alert | AlertLevel::Warning | AlertLevel::Nearby | AlertLevel::Uncertain) { DWRITE_FONT_WEIGHT_MEDIUM } else { DWRITE_FONT_WEIGHT_NORMAL };
            let sf = d2d.make_text_format("Segoe UI", 9.5, sw, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(&st_txt, &sf, rectf(r.left + 2.0, ty + 14.0, (r.right - r.left) - 4.0, 13.0), fg_sub);

            self.surface.end_draw_and_present(d2d, hwnd, px, py);
            return;
        }

        // Horizontal borderless pill
        let h_bar = rectf(r.left + 2.0, r.top + 6.0, 3.0, (r.bottom - r.top) - 12.0);
        draw_status_bar(d2d, h_bar, 1.5, false, status.level, line_col, is_light);
        let compact = (r.bottom - r.top) < 31.0;
        let map_pv = if compact { 2.0 } else { 4.0 };
        let map_rect = rectf(r.left + 9.0, r.top + map_pv, if compact { 40.0 } else { 42.0 }, (r.bottom - r.top) - 2.0 * map_pv);
        draw_ukraine_map(d2d, map_rect, alerts, states, status.region_id, None, None, true, is_light, 2.0, false, false, 1.0, 0.0, 0.0, en);

        if region_short.chars().count() > 9 {
            region_short = format!("{}.", region_short.chars().take(8).collect::<String>());
        }
        let (top_text, sub_text) = match status.level {
            AlertLevel::Alert => {
                let top = if !dur_txt.is_empty() {
                    format!("{region_short} · {dur_txt}")
                } else {
                    region_short.clone()
                };
                let sub = if en {
                    format!("Alert ({})", status.total_active)
                } else {
                    format!("Тривога ({})", status.total_active)
                };
                (top, sub)
            }
            AlertLevel::Nearby => {
                let top = if en { format!("{region_short} · nearby") } else { format!("{region_short} · поруч") };
                let sub = if let Some(&first) = status.nearby_regions.first() {
                    let n = region_by_id(first).map(|i| i.display_short(en)).unwrap_or(first);
                    if status.nearby_regions.len() > 1 {
                        format!("{n} +{}", status.nearby_regions.len() - 1)
                    } else {
                        n.to_string()
                    }
                } else {
                    if en { "Neighbor region" } else { "Сусідній регіон" }.to_string()
                };
                (top, sub)
            }
            AlertLevel::Warning => {
                let top = if en { format!("{region_short} · yellow") } else { format!("{region_short} · жовтий") };
                let sub = if en { "Yellow alert" } else { "Жовтий рівень" }.to_string();
                (top, sub)
            }
            AlertLevel::Uncertain => {
                let top = if en { format!("{region_short} · conflict") } else { format!("{region_short} · конфлікт") };
                let sub = if en { "Sources disagree" } else { "Джерела розходяться" }.to_string();
                (top, sub)
            }
            AlertLevel::Clear => {
                let top = if en { format!("{region_short} · clear") } else { format!("{region_short} · тихо") };
                let sub = fetched_at.map(|d| d.format_hhmm()).unwrap_or_else(|| if en { "Calm" } else { "Спокійно" }.to_string());
                (top, sub)
            }
            AlertLevel::NoData => (region_short, if en { "No data" } else { "Немає даних" }.to_string()),
            AlertLevel::Error => (region_short, if en { "Updating" } else { "Оновлення" }.to_string()),
        };

        let tx = map_rect.right + 5.0;
        let tw = (r.right - tx - 6.0).max(10.0);
        let cy = lh / 2.0;

        let tf = d2d.make_text_format("Segoe UI", if compact { 10.5 } else { 11.5 }, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        d2d.draw_text(&top_text, &tf, rectf(tx, cy - if compact { 12.0 } else { 14.0 }, tw, if compact { 13.0 } else { 15.0 }), fg_pri);

        let sw = if matches!(status.level, AlertLevel::Alert | AlertLevel::Nearby | AlertLevel::Uncertain) { DWRITE_FONT_WEIGHT_MEDIUM } else { DWRITE_FONT_WEIGHT_NORMAL };
        let sf = d2d.make_text_format("Segoe UI", if compact { 9.0 } else { 10.0 }, sw, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        d2d.draw_text(&sub_text, &sf, rectf(tx, cy + if compact { 0.0 } else { 1.0 }, tw, if compact { 11.0 } else { 13.0 }), fg_sub);

        self.surface.end_draw_and_present(d2d, hwnd, px, py);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::NearbyThreatKind;

    #[test]
    fn test_nearby_status_bar_halfway_gradient_pixels() {
        let d2d = D2dContext::new().expect("d2d init");
        let mut surface = LayeredSurface::new();
        assert!(surface.ensure(20, 36));
        let bar = rectf(6.0, 4.0, 4.0, 28.0); // end y = 24.16

        for kind in [NearbyThreatKind::Red, NearbyThreatKind::Yellow] {
            assert!(surface.begin_draw(&d2d, 1.0));
            draw_status_bar(
                &d2d,
                bar,
                1.5,
                false,
                AlertLevel::Nearby,
                kind.accent_color(false),
                false,
            );
            unsafe {
                let _ = d2d.dc_rt.EndDraw(None, None);
            }
            let px = surface.copy_bgra_pixels().expect("bgra pixels");
            let at = |x: usize, y: usize| {
                let i = (y * 20 + x) * 4;
                (px[i + 2], px[i + 1], px[i], px[i + 3]) // (R, G, B, A)
            };

            let (tr, tg, _tb, ta) = at(8, 6);
            assert!(ta >= 240, "{kind:?} top pixel alpha={ta}");
            assert!(tr > 130, "{kind:?} top pixel should be warm-tinted: R={tr}, G={tg}");
            assert!(tg > 90, "{kind:?} top pixel should still retain green underneath: R={tr}, G={tg}");

            let (br, bg, _bb, ba) = at(8, 26);
            assert!(ba >= 240, "{kind:?} bottom pixel alpha={ba}");
            assert!(bg > br + 90 && br < 85 && bg > 165, "{kind:?} bottom pixel should be pure green: R={br}, G={bg}");
        }
    }
}

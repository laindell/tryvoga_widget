use windows::core::PCWSTR;
use windows::Win32::Foundation::{POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D1_FILL_MODE_ALTERNATE, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1LinearGradientBrush,
    ID2D1PathGeometry, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::config::to_wide_null;
use crate::theme_sync::Rgba;

pub const AC_SRC_OVER: u8 = 0x00;
pub const AC_SRC_ALPHA: u8 = 0x01;

#[inline]
pub fn d2d_color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

#[inline]
pub fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

#[inline]
pub fn rectf(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub struct D2dContext {
    pub factory: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub dc_rt: ID2D1DCRenderTarget,
    pub round_stroke: ID2D1StrokeStyle,
}

impl D2dContext {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory failed: {e}"))?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let dc_rt = factory
                .CreateDCRenderTarget(&props)
                .map_err(|e| format!("CreateDCRenderTarget failed: {e}"))?;
            dc_rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 4.0,
                ..Default::default()
            };
            let round_stroke = factory
                .CreateStrokeStyle(&stroke_props, None)
                .map_err(|e| format!("CreateStrokeStyle failed: {e}"))?;

            Ok(Self {
                factory,
                dwrite,
                dc_rt,
                round_stroke,
            })
        }
    }

    pub fn make_text_format(
        &self,
        family: &str,
        px: f32,
        weight: DWRITE_FONT_WEIGHT,
        align: DWRITE_TEXT_ALIGNMENT,
        valign: DWRITE_PARAGRAPH_ALIGNMENT,
    ) -> IDWriteTextFormat {
        let fam_w = to_wide_null(family);
        let loc_w = to_wide_null("uk-UA");
        unsafe {
            let tf = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(fam_w.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    px,
                    PCWSTR(loc_w.as_ptr()),
                )
                .expect("CreateTextFormat failed");
            let _ = tf.SetTextAlignment(align);
            let _ = tf.SetParagraphAlignment(valign);
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            tf
        }
    }

    pub fn brush(&self, c: Rgba) -> ID2D1SolidColorBrush {
        unsafe { self.dc_rt.CreateSolidColorBrush(&d2d_color(c), None).expect("brush") }
    }

    pub fn linear_gradient_brush(
        &self,
        start: D2D_POINT_2F,
        end: D2D_POINT_2F,
        c0: Rgba,
        c1: Rgba,
    ) -> Option<ID2D1LinearGradientBrush> {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: d2d_color(c0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: d2d_color(c1),
            },
        ];
        unsafe {
            let collection = self
                .dc_rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .ok()?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: start,
                endPoint: end,
            };
            self.dc_rt
                .CreateLinearGradientBrush(&props, None, &collection)
                .ok()
        }
    }

    pub fn fill_rr(&self, r: D2D_RECT_F, rad: f32, fill: Rgba) {
        let b = self.brush(fill);
        unsafe {
            self.dc_rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: rad,
                    radiusY: rad,
                },
                &b,
            );
        }
    }

    pub fn stroke_rr(&self, r: D2D_RECT_F, rad: f32, stroke: Rgba, width: f32) {
        let b = self.brush(stroke);
        unsafe {
            self.dc_rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: rad,
                    radiusY: rad,
                },
                &b,
                width,
                Some(&self.round_stroke),
            );
        }
    }

    pub fn draw_text(&self, text: &str, tf: &IDWriteTextFormat, r: D2D_RECT_F, col: Rgba) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let b = self.brush(col);
        unsafe {
            self.dc_rt
                .DrawText(&wide, tf, &r, &b, windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP, windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    pub fn build_polygon(&self, pts: &[(f32, f32)], closed: bool) -> Option<ID2D1PathGeometry> {
        if pts.len() < 2 {
            return None;
        }
        unsafe {
            let geom = self.factory.CreatePathGeometry().ok()?;
            let sink = geom.Open().ok()?;
            sink.BeginFigure(
                pt(pts[0].0, pts[0].1),
                if closed { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW },
            );
            for p in &pts[1..] {
                sink.AddLine(pt(p.0, p.1));
            }
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close().ok()?;
            Some(geom)
        }
    }

    pub fn build_polygon_with_holes(
        &self,
        exterior: &[(f32, f32)],
        holes: &[Vec<(f32, f32)>],
    ) -> Option<ID2D1PathGeometry> {
        if exterior.len() < 3 {
            return None;
        }
        unsafe {
            let geom = self.factory.CreatePathGeometry().ok()?;
            let sink = geom.Open().ok()?;
            sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
            sink.BeginFigure(pt(exterior[0].0, exterior[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for p in &exterior[1..] {
                sink.AddLine(pt(p.0, p.1));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            for hole in holes {
                if hole.len() < 3 {
                    continue;
                }
                sink.BeginFigure(pt(hole[0].0, hole[0].1), D2D1_FIGURE_BEGIN_FILLED);
                for p in &hole[1..] {
                    sink.AddLine(pt(p.0, p.1));
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
            sink.Close().ok()?;
            Some(geom)
        }
    }

    // Crisp vector icon primitives (always native physical pixels via Direct2D!)
    pub fn draw_crosshair(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        let r = s * 0.27;
        unsafe {
            self.dc_rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r }, &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx - s * 0.45, cy), pt(cx - r, cy), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx + r, cy), pt(cx + s * 0.45, cy), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx, cy - s * 0.45), pt(cx, cy - r), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx, cy + r), pt(cx, cy + s * 0.45), &b, sw, Some(&self.round_stroke));
            let rd = sw * 0.65;
            self.dc_rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: rd, radiusY: rd }, &b);
        }
    }

    pub fn draw_refresh(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let r = s * 0.34;
        let mut arc = Vec::with_capacity(28);
        // 45 deg down counter-clockwise 275 deg
        for i in 0..=26 {
            let deg = 45.0f32 + (i as f32) * (275.0 / 26.0);
            let rad = deg.to_radians();
            arc.push((cx + r * rad.cos(), cy - r * rad.sin()));
        }
        let b = self.brush(col);
        if let Some(geom) = self.build_polygon(&arc, false) {
            unsafe {
                self.dc_rt.DrawGeometry(&geom, &b, sw, Some(&self.round_stroke));
            }
        }
        let ax = cx + r * 0.7071;
        let ay = cy - r * 0.7071;
        unsafe {
            self.dc_rt.DrawLine(pt(ax, ay - s * 0.17), pt(ax, ay), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(ax - s * 0.17, ay), pt(ax, ay), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_sliders(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        for (dy, kx) in [(-0.28f32, -0.15f32), (0.0, 0.17), (0.28, -0.05)] {
            let y = cy + dy * s;
            unsafe {
                self.dc_rt.DrawLine(pt(cx - s * 0.39, y), pt(cx + s * 0.39, y), &b, sw * 0.9, Some(&self.round_stroke));
                self.dc_rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx + kx * s, y), radiusX: s * 0.115, radiusY: s * 0.115 }, &b);
            }
        }
    }

    pub fn draw_close(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        let r = s * 0.27;
        unsafe {
            self.dc_rt.DrawLine(pt(cx - r, cy - r), pt(cx + r, cy + r), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx + r, cy - r), pt(cx - r, cy + r), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_plus(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        let r = s * 0.30;
        unsafe {
            self.dc_rt.DrawLine(pt(cx - r, cy), pt(cx + r, cy), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx, cy - r), pt(cx, cy + r), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_minus(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        let r = s * 0.30;
        unsafe {
            self.dc_rt.DrawLine(pt(cx - r, cy), pt(cx + r, cy), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_chevron_left(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        unsafe {
            self.dc_rt.DrawLine(pt(cx + s * 0.13, cy - s * 0.26), pt(cx - s * 0.12, cy), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx - s * 0.12, cy), pt(cx + s * 0.13, cy + s * 0.26), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_chevron_right(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        unsafe {
            self.dc_rt.DrawLine(pt(cx - s * 0.13, cy - s * 0.26), pt(cx + s * 0.12, cy), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx + s * 0.12, cy), pt(cx - s * 0.13, cy + s * 0.26), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_checkmark(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        unsafe {
            self.dc_rt.DrawLine(pt(cx - s * 0.26, cy + s * 0.02), pt(cx - s * 0.06, cy + s * 0.22), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx - s * 0.06, cy + s * 0.22), pt(cx + s * 0.28, cy - s * 0.20), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_chevron_down(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        unsafe {
            self.dc_rt.DrawLine(pt(cx - s * 0.24, cy - s * 0.10), pt(cx, cy + s * 0.14), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx, cy + s * 0.14), pt(cx + s * 0.24, cy - s * 0.10), &b, sw, Some(&self.round_stroke));
        }
    }

    /// Filled vector icon renderer for all 11 unified [`crate::threat_categories::ThreatIcon`] variants
    /// matching the crisp silhouette style of the Legend panel.
    pub fn draw_threat_icon(
        &self,
        icon: crate::threat_categories::ThreatIcon,
        cx: f32,
        cy: f32,
        s: f32,
        col: Rgba,
        sw: f32,
    ) {
        use crate::threat_categories::ThreatIcon;
        let b = self.brush(col);
        let h = s * 0.5;
        unsafe {
            match icon {
                ThreatIcon::DeltaDrone => {
                    // Filled swept delta wing pointing up (Shahed)
                    let pts = [
                        (cx, cy - h * 0.90),
                        (cx + h * 0.80, cy + h * 0.58),
                        (cx + h * 0.14, cy + h * 0.28),
                        (cx, cy + h * 0.62),
                        (cx - h * 0.14, cy + h * 0.28),
                        (cx - h * 0.80, cy + h * 0.58),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::JetDrone => {
                    // Sharper swept jet delta with rear notch (Jet Shahed)
                    let pts = [
                        (cx, cy - h * 0.92),
                        (cx + h * 0.72, cy + h * 0.34),
                        (cx + h * 0.24, cy + h * 0.26),
                        (cx + h * 0.16, cy + h * 0.64),
                        (cx, cy + h * 0.42),
                        (cx - h * 0.16, cy + h * 0.64),
                        (cx - h * 0.24, cy + h * 0.26),
                        (cx - h * 0.72, cy + h * 0.34),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::MiniCruise => {
                    // Compact winged munition with straight mid-wings + tail stabilizer (Banderol)
                    let pts = [
                        (cx, cy - h * 0.86),
                        (cx + h * 0.18, cy - h * 0.48),
                        (cx + h * 0.18, cy - h * 0.16),
                        (cx + h * 0.82, cy - h * 0.08),
                        (cx + h * 0.82, cy + h * 0.14),
                        (cx + h * 0.18, cy + h * 0.14),
                        (cx + h * 0.18, cy + h * 0.52),
                        (cx + h * 0.44, cy + h * 0.66),
                        (cx + h * 0.44, cy + h * 0.82),
                        (cx - h * 0.44, cy + h * 0.82),
                        (cx - h * 0.44, cy + h * 0.66),
                        (cx - h * 0.18, cy + h * 0.52),
                        (cx - h * 0.18, cy + h * 0.14),
                        (cx - h * 0.82, cy + h * 0.14),
                        (cx - h * 0.82, cy - h * 0.08),
                        (cx - h * 0.18, cy - h * 0.16),
                        (cx - h * 0.18, cy - h * 0.48),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::QuadFpv => {
                    // X-frame arms + 4 filled corner rotors + center hub
                    let off = h * 0.54;
                    let rr = h * 0.25;
                    self.dc_rt.DrawLine(pt(cx - off, cy - off), pt(cx + off, cy + off), &b, sw * 1.15, Some(&self.round_stroke));
                    self.dc_rt.DrawLine(pt(cx + off, cy - off), pt(cx - off, cy + off), &b, sw * 1.15, Some(&self.round_stroke));
                    for (rx, ry) in [(-off, -off), (off, -off), (-off, off), (off, off)] {
                        self.dc_rt.FillEllipse(
                            &D2D1_ELLIPSE { point: pt(cx + rx, cy + ry), radiusX: rr, radiusY: rr },
                            &b,
                        );
                    }
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE { point: pt(cx, cy), radiusX: h * 0.22, radiusY: h * 0.22 },
                        &b,
                    );
                }
                ThreatIcon::ReconWing => {
                    // High-aspect straight glider wing + slender tail boom (Recon UAV)
                    let pts = [
                        (cx, cy - h * 0.62),
                        (cx + h * 0.14, cy - h * 0.22),
                        (cx + h * 0.92, cy - h * 0.14),
                        (cx + h * 0.92, cy + h * 0.08),
                        (cx + h * 0.12, cy + h * 0.08),
                        (cx + h * 0.12, cy + h * 0.56),
                        (cx + h * 0.38, cy + h * 0.66),
                        (cx + h * 0.38, cy + h * 0.80),
                        (cx - h * 0.38, cy + h * 0.80),
                        (cx - h * 0.38, cy + h * 0.66),
                        (cx - h * 0.12, cy + h * 0.56),
                        (cx - h * 0.12, cy + h * 0.08),
                        (cx - h * 0.92, cy + h * 0.08),
                        (cx - h * 0.92, cy - h * 0.14),
                        (cx - h * 0.14, cy - h * 0.22),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::Aircraft => {
                    // Filled fighter jet silhouette pointing up
                    let pts = [
                        (cx, cy - h * 0.90),
                        (cx + h * 0.15, cy - h * 0.30),
                        (cx + h * 0.84, cy + h * 0.20),
                        (cx + h * 0.84, cy + h * 0.38),
                        (cx + h * 0.18, cy + h * 0.22),
                        (cx + h * 0.14, cy + h * 0.52),
                        (cx + h * 0.44, cy + h * 0.72),
                        (cx + h * 0.44, cy + h * 0.86),
                        (cx, cy + h * 0.72),
                        (cx - h * 0.44, cy + h * 0.86),
                        (cx - h * 0.44, cy + h * 0.72),
                        (cx - h * 0.14, cy + h * 0.52),
                        (cx - h * 0.18, cy + h * 0.22),
                        (cx - h * 0.84, cy + h * 0.38),
                        (cx - h * 0.84, cy + h * 0.20),
                        (cx - h * 0.15, cy - h * 0.30),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::CruiseMissile => {
                    // Vertical cruise missile with mid-wings and tail fins
                    let pts = [
                        (cx, cy - h * 0.90),
                        (cx + h * 0.16, cy - h * 0.56),
                        (cx + h * 0.16, cy - h * 0.08),
                        (cx + h * 0.76, cy + h * 0.12),
                        (cx + h * 0.76, cy + h * 0.28),
                        (cx + h * 0.16, cy + h * 0.20),
                        (cx + h * 0.16, cy + h * 0.58),
                        (cx + h * 0.42, cy + h * 0.76),
                        (cx + h * 0.42, cy + h * 0.88),
                        (cx - h * 0.42, cy + h * 0.88),
                        (cx - h * 0.42, cy + h * 0.76),
                        (cx - h * 0.16, cy + h * 0.58),
                        (cx - h * 0.16, cy + h * 0.20),
                        (cx - h * 0.76, cy + h * 0.28),
                        (cx - h * 0.76, cy + h * 0.12),
                        (cx - h * 0.16, cy - h * 0.08),
                        (cx - h * 0.16, cy - h * 0.56),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::BallisticArc => {
                    // Tall ballistic rocket nose-up with rear fins
                    let pts = [
                        (cx, cy - h * 0.92),
                        (cx + h * 0.24, cy - h * 0.44),
                        (cx + h * 0.24, cy + h * 0.42),
                        (cx + h * 0.52, cy + h * 0.74),
                        (cx + h * 0.52, cy + h * 0.88),
                        (cx + h * 0.18, cy + h * 0.72),
                        (cx + h * 0.10, cy + h * 0.90),
                        (cx - h * 0.10, cy + h * 0.90),
                        (cx - h * 0.18, cy + h * 0.72),
                        (cx - h * 0.52, cy + h * 0.88),
                        (cx - h * 0.52, cy + h * 0.74),
                        (cx - h * 0.24, cy + h * 0.42),
                        (cx - h * 0.24, cy - h * 0.44),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::HighSpeedChevron => {
                    // Sharp filled dart/arrowhead pointing up
                    let pts = [
                        (cx, cy - h * 0.88),
                        (cx + h * 0.74, cy + h * 0.72),
                        (cx, cy + h * 0.34),
                        (cx - h * 0.74, cy + h * 0.72),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                }
                ThreatIcon::GuidedBomb => {
                    // Guided bomb (KAB) nose-DOWN with tail stabilizer on top
                    let pts = [
                        (cx - h * 0.36, cy - h * 0.84),
                        (cx + h * 0.36, cy - h * 0.84),
                        (cx + h * 0.22, cy - h * 0.56),
                        (cx + h * 0.24, cy + h * 0.26),
                        (cx, cy + h * 0.88),
                        (cx - h * 0.24, cy + h * 0.26),
                        (cx - h * 0.22, cy - h * 0.56),
                    ];
                    if let Some(g) = self.build_polygon(&pts, true) {
                        self.dc_rt.FillGeometry(&g, &b, None);
                    }
                    // Glide wing crossbar
                    self.dc_rt.DrawLine(
                        pt(cx - h * 0.44, cy - h * 0.22),
                        pt(cx + h * 0.44, cy - h * 0.22),
                        &b,
                        sw * 1.15,
                        Some(&self.round_stroke),
                    );
                }
                ThreatIcon::UnknownRadar => {
                    let r = h * 0.78;
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r },
                        &b,
                    );
                    let lum = col.r * 0.299 + col.g * 0.587 + col.b * 0.114;
                    let inner_col = if lum > 0.55 {
                        Rgba::hex(0x18181b, 1.0)
                    } else {
                        Rgba::hex(0xffffff, 1.0)
                    };
                    let ib = self.brush(inner_col);
                    let q_arc = [
                        (cx - h * 0.24, cy - h * 0.20),
                        (cx - h * 0.14, cy - h * 0.40),
                        (cx + h * 0.14, cy - h * 0.40),
                        (cx + h * 0.24, cy - h * 0.20),
                        (cx, cy + h * 0.04),
                        (cx, cy + h * 0.18),
                    ];
                    if let Some(g) = self.build_polygon(&q_arc, false) {
                        self.dc_rt.DrawGeometry(&g, &ib, sw * 1.05, Some(&self.round_stroke));
                    }
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE { point: pt(cx, cy + h * 0.42), radiusX: sw * 0.58, radiusY: sw * 0.58 },
                        &ib,
                    );
                }
            }
        }
    }

    pub fn draw_interception_cross(&self, cx: f32, cy: f32, s: f32, col: Rgba, sw: f32) {
        let b = self.brush(col);
        let r = s * 0.36;
        unsafe {
            self.dc_rt.DrawLine(pt(cx - r, cy - r), pt(cx + r, cy + r), &b, sw, Some(&self.round_stroke));
            self.dc_rt.DrawLine(pt(cx + r, cy - r), pt(cx - r, cy + r), &b, sw, Some(&self.round_stroke));
        }
    }

    pub fn draw_home_marker(&self, cx: f32, cy: f32, r: f32, light: bool) {
        let fill = self.brush(if light { Rgba::hex(0x16a34a, 1.0) } else { Rgba::hex(0x4ade80, 1.0) });
        let ring = self.brush(if light { Rgba::hex(0x111827, 0.9) } else { Rgba::hex(0xffffff, 0.95) });
        unsafe {
            let el = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r };
            self.dc_rt.FillEllipse(&el, &fill);
            self.dc_rt.DrawEllipse(&el, &ring, 1.6, Some(&self.round_stroke));
        }
    }

    pub fn text_fonts_helper() -> (DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT) {
        (
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_FONT_WEIGHT_DEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        )
    }
}

/// Reusable 32-bit premultiplied BGRA DIB backing surface for `UpdateLayeredWindow`.
pub struct LayeredSurface {
    hdc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    bits_ptr: *mut u8,
    pub phys_w: i32,
    pub phys_h: i32,
}

impl LayeredSurface {
    pub fn new() -> Self {
        Self {
            hdc: HDC::default(),
            hbmp: HBITMAP::default(),
            old_obj: HGDIOBJ::default(),
            bits_ptr: std::ptr::null_mut(),
            phys_w: 0,
            phys_h: 0,
        }
    }

    pub fn ensure(&mut self, phys_w: i32, phys_h: i32) -> bool {
        let w = phys_w.max(1);
        let h = phys_h.max(1);
        if !self.hdc.0.is_null() && self.phys_w == w && self.phys_h == h {
            return true;
        }
        self.release();
        unsafe {
            let hdc = CreateCompatibleDC(HDC::default());
            if hdc.0.is_null() {
                return false;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(hdc);
                return false;
            };
            let old = SelectObject(hdc, hbmp);
            self.hdc = hdc;
            self.hbmp = hbmp;
            self.old_obj = old;
            self.bits_ptr = bits as *mut u8;
            self.phys_w = w;
            self.phys_h = h;
            true
        }
    }

    pub fn copy_bgra_pixels(&self) -> Option<Vec<u8>> {
        if self.bits_ptr.is_null() || self.phys_w <= 0 || self.phys_h <= 0 {
            return None;
        }
        let len = (self.phys_w as usize).checked_mul(self.phys_h as usize)?.checked_mul(4)?;
        let mut out = vec![0u8; len];
        unsafe {
            std::ptr::copy_nonoverlapping(self.bits_ptr, out.as_mut_ptr(), len);
        }
        Some(out)
    }

    pub fn release(&mut self) {
        unsafe {
            if !self.hdc.0.is_null() {
                if !self.old_obj.0.is_null() {
                    SelectObject(self.hdc, self.old_obj);
                    self.old_obj = HGDIOBJ::default();
                }
                if !self.hbmp.0.is_null() {
                    let _ = DeleteObject(self.hbmp);
                    self.hbmp = HBITMAP::default();
                }
                let _ = DeleteDC(self.hdc);
                self.hdc = HDC::default();
            }
            self.bits_ptr = std::ptr::null_mut();
            self.phys_w = 0;
            self.phys_h = 0;
        }
    }

    pub fn begin_draw(&self, d2d: &D2dContext, dpr: f32) -> bool {
        if self.hdc.0.is_null() {
            return false;
        }
        let rc = RECT {
            left: 0,
            top: 0,
            right: self.phys_w,
            bottom: self.phys_h,
        };
        unsafe {
            if d2d.dc_rt.BindDC(self.hdc, &rc).is_err() {
                return false;
            }
            d2d.dc_rt.SetDpi(96.0 * dpr, 96.0 * dpr);
            d2d.dc_rt.BeginDraw();
            d2d.dc_rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            true
        }
    }

    pub fn end_draw_and_present(&self, d2d: &D2dContext, hwnd: HWND, win_x: i32, win_y: i32) {
        unsafe {
            let _ = d2d.dc_rt.EndDraw(None, None);
            let dst = POINT { x: win_x, y: win_y };
            let size = SIZE {
                cx: self.phys_w,
                cy: self.phys_h,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                HDC::default(),
                Some(&dst),
                Some(&size),
                self.hdc,
                Some(&src),
                None,
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        self.release();
    }
}

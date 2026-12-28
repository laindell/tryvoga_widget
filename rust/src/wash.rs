use crate::api::{AlertLevel, NearbyThreatKind};

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge0 - edge1).abs() < 1e-6 {
        return 0.0;
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash2(ix: i32, iy: i32, seed: i32) -> f32 {
    let mut n = ix
        .wrapping_mul(374761393)
        .wrapping_add(iy.wrapping_mul(668265263))
        .wrapping_add(seed.wrapping_mul(2147483647)) as u32;
    n = (n ^ (n >> 13)).wrapping_mul(1274126177);
    n ^= n >> 16;
    n as f32 / 4294967295.0
}

#[inline]
fn value_noise(x: f32, y: f32, seed: i32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy, seed);
    let b = hash2(ix + 1, iy, seed);
    let c = hash2(ix, iy + 1, seed);
    let d = hash2(ix + 1, iy + 1, seed);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

fn fbm(x: f32, y: f32, seed: i32, octaves: usize) -> f32 {
    let mut val = 0.0f32;
    let mut amp = 0.5f32;
    let mut norm = 0.0f32;
    let mut freq = 1.0f32;
    for i in 0..octaves {
        val += amp * value_noise(x * freq, y * freq, seed + (i as i32) * 31);
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    val / norm
}

/// Generate a premultiplied BGRA textured diagonal brush wash (lower-left -> upper-right)
/// with native full-res grain. For `AlertLevel::Nearby`, blends emerald green with the
/// active neighboring alert tint (yellow / orange / red).
pub fn generate_wash_bgra(level: AlertLevel, width: u32, height: u32, is_light: bool) -> Option<Vec<u8>> {
    generate_wash_bgra_with_nearby(level, NearbyThreatKind::Orange, width, height, is_light)
}

pub fn generate_wash_bgra_with_nearby(
    level: AlertLevel,
    nearby_kind: NearbyThreatKind,
    width: u32,
    height: u32,
    is_light: bool,
) -> Option<Vec<u8>> {
    if matches!(level, AlertLevel::Error | AlertLevel::NoData | AlertLevel::Uncertain) || width == 0 || height == 0 {
        return None;
    }
    // Render at half-res (super crisp & 4x less RAM/time in Rust)
    let gw = (width / 2).max(160);
    let gh = (height / 2).max(120);
    let inv_w = 1.0 / (gw.saturating_sub(1).max(1)) as f32;
    let inv_h = 1.0 / (gh.saturating_sub(1).max(1)) as f32;
    let mut out = vec![0u8; (gw * gh * 4) as usize];

    let inv_s2 = 0.70710678f32;
    let mut idx = 0usize;
    for y in 0..gh {
        let v = y as f32 * inv_h; // 0 top -> 1 bottom
        let dv = v - 1.0;
        for x in 0..gw {
            let u = x as f32 * inv_w; // 0 left -> 1 right
            let du = u;
            let s = du * 0.788 - dv * 0.616; // along stroke BL -> TR
            let t = du * 0.616 + dv * 0.788; // signed perp offset (- TL, + BR)

            let (mut r_col, mut g_col, mut b_col, mut a_f) = match level {
                AlertLevel::Nearby => {
                    // Emerald-green base blended with translucent yellow/orange/red nearby threat tint
                    let edge_n = fbm(u * 5.2, v * 5.2, 11, 3) - 0.5;
                    let tip_n = fbm(s * 4.5, t * 14.0, 23, 3) - 0.5;
                    let bloom = fbm(u * 8.2 + 1.3, v * 8.2 - 0.7, 29, 3);
                    let micro = value_noise(u * 19.0, v * 19.0, 53);
                    let ul = smoothstep(-0.44, -0.31, t + edge_n * 0.10);
                    let lr_limit = 0.37 - 0.16 * smoothstep(0.50, 0.86, s);
                    let lr = smoothstep(lr_limit + 0.09, lr_limit - 0.06, t + edge_n * 0.10);
                    let end = smoothstep(0.86, 0.64, s + tip_n * 0.16);
                    let grad = 1.0 - 0.42 * smoothstep(0.05, 0.82, s);
                    let mask = ul * lr * end * grad;
                    let tex = 0.66 + 0.38 * bloom + 0.18 * (micro - 0.5);
                    let peak = if is_light { 87.0 } else { 124.0 };
                    let a = (mask * tex * peak).clamp(0.0, 255.0);
                    let hex = nearby_kind.tint_rgb_hex(is_light);
                    let tr = ((hex >> 16) & 0xFF) as f32;
                    let tg = ((hex >> 8) & 0xFF) as f32;
                    let tb = (hex & 0xFF) as f32;
                    let (gr, gg, gb) = if is_light { (24.0, 152.0, 88.0) } else { (48.0, 182.0, 114.0) };
                    let mix = (0.66 * (1.0 - smoothstep(0.02, 0.60, s))).clamp(0.0, 0.66);
                    (
                        gr * (1.0 - mix) + tr * mix,
                        gg * (1.0 - mix) + tg * mix,
                        gb * (1.0 - mix) + tb * mix,
                        a,
                    )
                }
                AlertLevel::Warning => {
                    // Warm yellow wash reserved strictly for Alerts.in.ua yellow threat level
                    let edge_n = fbm(u * 5.2, v * 5.2, 13, 3) - 0.5;
                    let tip_n = fbm(s * 4.5, t * 14.0, 25, 3) - 0.5;
                    let bloom = fbm(u * 8.2 + 1.3, v * 8.2 - 0.7, 31, 3);
                    let micro = value_noise(u * 19.0, v * 19.0, 59);
                    let ul = smoothstep(-0.44, -0.31, t + edge_n * 0.10);
                    let lr_limit = 0.37 - 0.16 * smoothstep(0.50, 0.86, s);
                    let lr = smoothstep(lr_limit + 0.09, lr_limit - 0.06, t + edge_n * 0.10);
                    let end = smoothstep(0.86, 0.64, s + tip_n * 0.16);
                    let grad = 1.0 - 0.42 * smoothstep(0.05, 0.82, s);
                    let mask = ul * lr * end * grad;
                    let tex = 0.66 + 0.38 * bloom + 0.18 * (micro - 0.5);
                    let peak = if is_light { 104.0 } else { 142.0 };
                    let a = (mask * tex * peak).clamp(0.0, 255.0);
                    if is_light {
                        (222.0, 162.0, 20.0, a)
                    } else {
                        let sc = s.min(1.0);
                        (238.0 + 14.0 * (1.0 - sc), 182.0 + 26.0 * (1.0 - sc), 36.0 + 24.0 * bloom * (1.0 - 0.35 * sc), a)
                    }
                }
                AlertLevel::Alert => {
                    let streak = fbm(s * 2.8, t * 14.0, 61, 3);
                    let coarse = fbm(u * 4.0, v * 4.0, 97, 2) - 0.5;
                    let bristle = value_noise(s * 8.5, t * 30.0, 131);
                    let tip_n = (streak - 0.5) * 0.22 + coarse * 0.12;
                    let ul = smoothstep(-0.44, -0.30, t + coarse * 0.10 + (streak - 0.5) * 0.07);
                    let lr_limit = 0.38 - 0.16 * smoothstep(0.50, 0.86, s);
                    let lr = smoothstep(lr_limit + 0.09, lr_limit - 0.06, t + coarse * 0.10 + (streak - 0.5) * 0.07);
                    let end = smoothstep(0.87, 0.62, s + tip_n);
                    let grad = 1.0 - 0.40 * smoothstep(0.05, 0.84, s);
                    let mask = ul * lr * end * grad;
                    let tex = 0.58 + 0.46 * streak + 0.22 * (bristle - 0.5);
                    let peak = if is_light { 108.0 } else { 148.0 };
                    let a = (mask * tex * peak).clamp(0.0, 255.0);
                    if is_light {
                        (216.0, 46.0, 38.0, a)
                    } else {
                        let sc = s.min(1.0);
                        (208.0 + 28.0 * (1.0 - sc), 36.0 + 24.0 * streak * (1.0 - 0.4 * sc), 36.0 + 18.0 * (1.0 - sc), a)
                    }
                }
                AlertLevel::Clear => {
                    let mist = fbm(u * 3.4, v * 3.4, 163, 2);
                    let ul = smoothstep(-0.42, -0.24, t + (mist - 0.5) * 0.10);
                    let lr = smoothstep(0.42, 0.22, t + (mist - 0.5) * 0.10);
                    let end = smoothstep(0.82, 0.46, s + (mist - 0.5) * 0.12);
                    let grad = 1.0 - 0.45 * smoothstep(0.05, 0.80, s);
                    let mask = ul * lr * end * grad;
                    let tex = 0.72 + 0.36 * mist;
                    let peak = if is_light { 48.0 } else { 60.0 };
                    let a = (mask * tex * peak).clamp(0.0, 255.0);
                    if is_light {
                        (24.0, 148.0, 82.0, a)
                    } else {
                        (72.0, 198.0, 132.0, a)
                    }
                }
                AlertLevel::Error | AlertLevel::NoData | AlertLevel::Uncertain => unreachable!(),
            };

            if a_f > 0.5 {
                // Fine tactile paper / dry-brush grain composited directly inside the wash
                let (gr, gg, gb, ga) = match level {
                    AlertLevel::Nearby => {
                        let p = value_noise(x as f32 * 0.35, y as f32 * 0.35, 17);
                        let fine = hash2(x as i32, y as i32, 101);
                        let g = p * 0.65 + fine * 0.35;
                        if g >= 0.5 {
                            (255.0, 232.0, 185.0, (g - 0.5) * 0.15)
                        } else {
                            (18.0, 48.0, 34.0, (0.5 - g) * 0.15)
                        }
                    }
                    AlertLevel::Warning => {
                        let p = value_noise(x as f32 * 0.35, y as f32 * 0.35, 19);
                        let fine = hash2(x as i32, y as i32, 107);
                        let g = p * 0.65 + fine * 0.35;
                        if g >= 0.5 {
                            (255.0, 240.0, 175.0, (g - 0.5) * 0.16)
                        } else {
                            (58.0, 42.0, 8.0, (0.5 - g) * 0.15)
                        }
                    }
                    AlertLevel::Alert => {
                        let sx = (x as f32 - y as f32) * inv_s2;
                        let ty = (x as f32 + y as f32) * inv_s2;
                        let fiber = value_noise(sx * 0.11, ty * 1.0, 43);
                        let coarse = value_noise(sx * 0.06, ty * 0.38, 79);
                        let speck = hash2(x as i32, y as i32, 211);
                        let g = fiber * 0.52 + coarse * 0.28 + speck * 0.20;
                        if g >= 0.5 {
                            (255.0, 152.0, 142.0, (g - 0.5) * 0.22)
                        } else {
                            (48.0, 8.0, 8.0, (0.5 - g) * 0.26)
                        }
                    }
                    _ => {
                        let fine = hash2(x as i32, y as i32, 307);
                        (255.0, 255.0, 255.0, (fine - 0.5).abs() * 0.05)
                    }
                };
                r_col = r_col * (1.0 - ga) + gr * ga;
                g_col = g_col * (1.0 - ga) + gg * ga;
                b_col = b_col * (1.0 - ga) + gb * ga;
                a_f = a_f.clamp(0.0, 255.0);
            }

            let af = a_f / 255.0;
            out[idx] = (b_col * af).round().clamp(0.0, 255.0) as u8;
            out[idx + 1] = (g_col * af).round().clamp(0.0, 255.0) as u8;
            out[idx + 2] = (r_col * af).round().clamp(0.0, 255.0) as u8;
            out[idx + 3] = a_f.round() as u8;
            idx += 4;
        }
    }
    Some(out)
}

pub fn wash_grid_size(width: u32, height: u32) -> (u32, u32) {
    ((width / 2).max(160), (height / 2).max(120))
}

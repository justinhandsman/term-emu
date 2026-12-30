use gpui_kit::{
    Bounds, Hsla, LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels, StrokeOptions, point,
    px, size,
};

/// Returns `true` for Powerline & Powerline Extra vector separator glyphs (`U+E0B0..=U+E0BF`).
#[cfg(test)]
#[inline]
pub fn is_powerline_sprite(c: char) -> bool {
    matches!(c, '\u{E0B0}'..='\u{E0BF}')
}

/// Returns `true` for glyphs rendered procedurally as smooth antialiased vector paths
/// via [`sprite_path`] / [`sprite_path_translated`]:
/// - Rounded box-drawing arc corners (`╭╮╯╰`, `U+256D..=U+2570`)
/// - Powerline triangles, chevrons, semicircles, and slanted wedges (`U+E0B0..=U+E0BF`)
#[inline]
pub fn is_vector_sprite(c: char) -> bool {
    matches!(c, '\u{256D}'..='\u{2570}' | '\u{E0B0}'..='\u{E0BF}')
}

/// Returns `true` for Unicode box-drawing, block-element, and Legacy Computing sextant
/// glyphs rendered procedurally as device-pixel-snapped, strictly disjoint quads.
#[inline]
pub fn is_quad_sprite(c: char) -> bool {
    matches!(
        c,
        '\u{2500}'..='\u{256C}'
            | '\u{2571}'..='\u{257F}'
            | '\u{2580}'..='\u{259F}'
            | '\u{1FB00}'..='\u{1FB3B}'
    )
}

/// Returns `true` for all procedural terminal sprites (quad sprites and smooth vector sprites):
/// box-drawing (`U+2500..=U+257F`), block elements (`U+2580..=U+259F`), Legacy Computing
/// sextants (`U+1FB00..=U+1FB3B`), and Powerline separators (`U+E0B0..=U+E0BF`).
#[inline]
pub fn is_procedural_sprite(c: char) -> bool {
    is_quad_sprite(c) || is_vector_sprite(c)
}

#[inline]
fn snap_i32(v: f32, scale: f32) -> i32 {
    (v * scale).round() as i32
}

/// Snaps a logical coordinate to the nearest device pixel (`(v * scale).round() / scale`).
#[inline]
pub fn snap_to_device_pixel(v: f32, scale: f32) -> f32 {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (v * s).round() / s
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arm {
    None,
    Light,
    Heavy,
}

impl Arm {
    #[inline]
    fn weight(self) -> u8 {
        match self {
            Arm::None => 0,
            Arm::Light => 1,
            Arm::Heavy => 2,
        }
    }
}

/// Integer device-pixel rectangle `[x0, x1) × [y0, y1)`.
type IRect = (i32, i32, i32, i32);

/// Computes a strictly disjoint, minimally merged set of integer device-pixel rectangles
/// covering the exact union of `rects`, clipped to `[clip_x0, clip_x1) × [clip_y0, clip_y1)`.
fn disjoint_union_rects(
    rects: &[IRect],
    clip_x0: i32,
    clip_y0: i32,
    clip_x1: i32,
    clip_y1: i32,
) -> Vec<IRect> {
    if rects.is_empty() || clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
        return Vec::new();
    }

    let mut clipped: Vec<IRect> = Vec::with_capacity(rects.len());
    let mut xs: Vec<i32> = Vec::with_capacity(rects.len() * 2);
    let mut ys: Vec<i32> = Vec::with_capacity(rects.len() * 2);

    for &(x0, y0, x1, y1) in rects {
        let cx0 = x0.max(clip_x0);
        let cy0 = y0.max(clip_y0);
        let cx1 = x1.min(clip_x1);
        let cy1 = y1.min(clip_y1);
        if cx0 < cx1 && cy0 < cy1 {
            clipped.push((cx0, cy0, cx1, cy1));
            xs.push(cx0);
            xs.push(cx1);
            ys.push(cy0);
            ys.push(cy1);
        }
    }

    if clipped.is_empty() {
        return Vec::new();
    }
    if clipped.len() == 1 {
        return clipped;
    }

    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();

    let nx = xs.len().saturating_sub(1);
    let ny = ys.len().saturating_sub(1);
    if nx == 0 || ny == 0 {
        return Vec::new();
    }

    // Extract maximal horizontal runs per Y-band, then merge identical X-spans vertically.
    let mut active_runs: Vec<IRect> = Vec::with_capacity(8);
    let mut out: Vec<IRect> = Vec::with_capacity(clipped.len() + 2);
    let mut row_spans: Vec<(i32, i32)> = Vec::with_capacity(4);
    let mut next_active: Vec<IRect> = Vec::with_capacity(8);

    for yi in 0..ny {
        let y0 = ys[yi];
        let y1 = ys[yi + 1];
        row_spans.clear();

        let mut run_start: Option<i32> = None;
        let mut run_end: i32 = 0;

        for xi in 0..nx {
            let x0 = xs[xi];
            let x1 = xs[xi + 1];
            let covered = clipped
                .iter()
                .any(|&(rx0, ry0, rx1, ry1)| rx0 <= x0 && rx1 >= x1 && ry0 <= y0 && ry1 >= y1);
            if covered {
                match run_start {
                    Some(_) if run_end == x0 => run_end = x1,
                    Some(rs) => {
                        row_spans.push((rs, run_end));
                        run_start = Some(x0);
                        run_end = x1;
                    }
                    None => {
                        run_start = Some(x0);
                        run_end = x1;
                    }
                }
            } else if let Some(rs) = run_start.take() {
                row_spans.push((rs, run_end));
            }
        }
        if let Some(rs) = run_start.take() {
            row_spans.push((rs, run_end));
        }

        // Extend matching active runs vertically; flush non-continuing runs to `out`.
        next_active.clear();
        for &(ax0, ay0, ax1, ay1) in &active_runs {
            if ay1 == y0 && row_spans.contains(&(ax0, ax1)) {
                next_active.push((ax0, ay0, ax1, y1));
            } else {
                out.push((ax0, ay0, ax1, ay1));
            }
        }
        for &(sx0, sx1) in &row_spans {
            if !next_active
                .iter()
                .any(|&(nx0, _, nx1, ny1)| nx0 == sx0 && nx1 == sx1 && ny1 == y1)
            {
                next_active.push((sx0, y0, sx1, y1));
            }
        }
        std::mem::swap(&mut active_runs, &mut next_active);
    }

    out.extend(active_runs);
    out
}

#[derive(Clone, Copy)]
struct CellGrid {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    w: i32,
    h: i32,
    light: i32,
    // Light center bands
    cx_l0: i32,
    cx_l1: i32,
    cy_l0: i32,
    cy_l1: i32,
    // Heavy center bands
    cx_h0: i32,
    cx_h1: i32,
    cy_h0: i32,
    cy_h1: i32,
    // Double center bands (left/right vertical, top/bottom horizontal)
    cx_d0: i32,
    cx_d1: i32,
    cx_d2: i32,
    cx_d3: i32,
    cy_d0: i32,
    cy_d1: i32,
    cy_d2: i32,
    cy_d3: i32,
}

impl CellGrid {
    fn new(cell_x: f32, cell_y: f32, cell_w: f32, cell_h: f32, scale: f32) -> Self {
        let x0 = snap_i32(cell_x, scale);
        let y0 = snap_i32(cell_y, scale);
        let x1 = snap_i32(cell_x + cell_w, scale).max(x0 + 1);
        let y1 = snap_i32(cell_y + cell_h, scale).max(y0 + 1);
        let w = x1 - x0;
        let h = y1 - y0;

        let light = ((cell_w * 0.125).max(1.0) * scale).round().max(1.0) as i32;
        let light = light.min(w).min(h).max(1);
        let heavy = (light * 2).max(light + 1).min(w).min(h);

        let cx_l0 = x0 + (w - light) / 2;
        let cx_l1 = cx_l0 + light;
        let cy_l0 = y0 + (h - light) / 2;
        let cy_l1 = cy_l0 + light;

        let cx_h0 = x0 + (w - heavy) / 2;
        let cx_h1 = cx_h0 + heavy;
        let cy_h0 = y0 + (h - heavy) / 2;
        let cy_h1 = cy_h0 + heavy;

        // Double strokes: two light strokes separated by a crisp >=1px gap.
        let d_stroke_x = if w >= light * 3 {
            light
        } else {
            (w / 3).max(1)
        };
        let d_gap_x = (light.max(1)).min((w - 2 * d_stroke_x).max(0));
        let d_total_x = 2 * d_stroke_x + d_gap_x;
        let cx_d0 = x0 + (w - d_total_x) / 2;
        let cx_d1 = (cx_d0 + d_stroke_x).min(x1);
        let cx_d2 = (cx_d1 + d_gap_x).min(x1);
        let cx_d3 = (cx_d2 + d_stroke_x).min(x1);

        let d_stroke_y = if h >= light * 3 {
            light
        } else {
            (h / 3).max(1)
        };
        let d_gap_y = (light.max(1)).min((h - 2 * d_stroke_y).max(0));
        let d_total_y = 2 * d_stroke_y + d_gap_y;
        let cy_d0 = y0 + (h - d_total_y) / 2;
        let cy_d1 = (cy_d0 + d_stroke_y).min(y1);
        let cy_d2 = (cy_d1 + d_gap_y).min(y1);
        let cy_d3 = (cy_d2 + d_stroke_y).min(y1);

        Self {
            x0,
            y0,
            x1,
            y1,
            w,
            h,
            light,
            cx_l0,
            cx_l1,
            cy_l0,
            cy_l1,
            cx_h0,
            cx_h1,
            cy_h0,
            cy_h1,
            cx_d0,
            cx_d1,
            cx_d2,
            cx_d3,
            cy_d0,
            cy_d1,
            cy_d2,
            cy_d3,
        }
    }

    #[inline]
    fn h_band(&self, arm: Arm) -> (i32, i32) {
        match arm {
            Arm::Heavy => (self.cy_h0, self.cy_h1),
            _ => (self.cy_l0, self.cy_l1),
        }
    }

    #[inline]
    fn v_band(&self, arm: Arm) -> (i32, i32) {
        match arm {
            Arm::Heavy => (self.cx_h0, self.cx_h1),
            _ => (self.cx_l0, self.cx_l1),
        }
    }
}

/// Emits disjoint quads for light/heavy orthogonal box-drawing combinations (no Double arms).
fn box_light_heavy(g: &CellGrid, left: Arm, right: Arm, up: Arm, down: Arm, raw: &mut Vec<IRect>) {
    let has_v = up != Arm::None || down != Arm::None;
    let has_h = left != Arm::None || right != Arm::None;

    let (vx0, vx1) = if up == Arm::Heavy || down == Arm::Heavy {
        (g.cx_h0, g.cx_h1)
    } else if has_v {
        (g.cx_l0, g.cx_l1)
    } else {
        let mid = g.x0 + g.w / 2;
        (mid, mid)
    };

    let (hy0, hy1) = if left == Arm::Heavy || right == Arm::Heavy {
        (g.cy_h0, g.cy_h1)
    } else if has_h {
        (g.cy_l0, g.cy_l1)
    } else {
        let mid = g.y0 + g.h / 2;
        (mid, mid)
    };

    if left != Arm::None {
        let (y0, y1) = g.h_band(left);
        let end_x = if has_v {
            if right == Arm::None || left.weight() >= right.weight() {
                vx1
            } else {
                vx0
            }
        } else if right == Arm::None {
            if left == Arm::Heavy { g.cx_h1 } else { g.cx_l1 }
        } else if left == right {
            g.x1
        } else {
            g.x0 + g.w / 2
        };
        raw.push((g.x0, y0, end_x, y1));
    }

    if right != Arm::None {
        let (y0, y1) = g.h_band(right);
        let start_x = if has_v {
            if left == Arm::None || right.weight() >= left.weight() {
                vx0
            } else {
                vx1
            }
        } else if left == Arm::None {
            if right == Arm::Heavy { g.cx_h0 } else { g.cx_l0 }
        } else if left == right {
            g.x0
        } else {
            g.x0 + g.w / 2
        };
        raw.push((start_x, y0, g.x1, y1));
    }

    if up != Arm::None {
        let (x0, x1) = g.v_band(up);
        let end_y = if has_h {
            if down == Arm::None || up.weight() >= down.weight() {
                hy1
            } else {
                hy0
            }
        } else if down == Arm::None {
            if up == Arm::Heavy { g.cy_h1 } else { g.cy_l1 }
        } else if up == down {
            g.y1
        } else {
            g.y0 + g.h / 2
        };
        raw.push((x0, g.y0, x1, end_y));
    }

    if down != Arm::None {
        let (x0, x1) = g.v_band(down);
        let start_y = if has_h {
            if up == Arm::None || down.weight() >= up.weight() {
                hy0
            } else {
                hy1
            }
        } else if up == Arm::None {
            if down == Arm::Heavy { g.cy_h0 } else { g.cy_l0 }
        } else if up == down {
            g.y0
        } else {
            g.y0 + g.h / 2
        };
        raw.push((x0, start_y, x1, g.y1));
    }
}

/// Emits raw rectangles for double and mixed single/double box-drawing chars (`U+2550..=U+256C`).
fn box_double(g: &CellGrid, c: char, raw: &mut Vec<IRect>) {
    match c {
        // ═ horizontal double
        '\u{2550}' => {
            raw.push((g.x0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.x1, g.cy_d3));
        }
        // ║ vertical double
        '\u{2551}' => {
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.y1));
        }
        // ╒ down single, right double
        '\u{2552}' => {
            raw.push((g.cx_l0, g.cy_d0, g.cx_l1, g.y1));
            raw.push((g.cx_l0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.cx_l0, g.cy_d2, g.x1, g.cy_d3));
        }
        // ╓ down double, right single
        '\u{2553}' => {
            raw.push((g.cx_d0, g.cy_l0, g.x1, g.cy_l1));
            raw.push((g.cx_d0, g.cy_l0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.cy_l0, g.cx_d3, g.y1));
        }
        // ╔ down double, right double
        '\u{2554}' => {
            raw.push((g.cx_d0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.cx_d0, g.cy_d0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.cy_d2, g.x1, g.cy_d3));
            raw.push((g.cx_d2, g.cy_d2, g.cx_d3, g.y1));
        }
        // ╕ down single, left double
        '\u{2555}' => {
            raw.push((g.cx_l0, g.cy_d0, g.cx_l1, g.y1));
            raw.push((g.x0, g.cy_d0, g.cx_l1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.cx_l1, g.cy_d3));
        }
        // ╖ down double, left single
        '\u{2556}' => {
            raw.push((g.x0, g.cy_l0, g.cx_d3, g.cy_l1));
            raw.push((g.cx_d0, g.cy_l0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.cy_l0, g.cx_d3, g.y1));
        }
        // ╗ down double, left double
        '\u{2557}' => {
            raw.push((g.x0, g.cy_d0, g.cx_d3, g.cy_d1));
            raw.push((g.cx_d2, g.cy_d0, g.cx_d3, g.y1));
            raw.push((g.x0, g.cy_d2, g.cx_d1, g.cy_d3));
            raw.push((g.cx_d0, g.cy_d2, g.cx_d1, g.y1));
        }
        // ╘ up single, right double
        '\u{2558}' => {
            raw.push((g.cx_l0, g.y0, g.cx_l1, g.cy_d3));
            raw.push((g.cx_l0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.cx_l0, g.cy_d2, g.x1, g.cy_d3));
        }
        // ╙ up double, right single
        '\u{2559}' => {
            raw.push((g.cx_d0, g.cy_l0, g.x1, g.cy_l1));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_l1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_l1));
        }
        // ╚ up double, right double
        '\u{255A}' => {
            raw.push((g.cx_d0, g.cy_d2, g.x1, g.cy_d3));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_d3));
            raw.push((g.cx_d2, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_d1));
        }
        // ╛ up single, left double
        '\u{255B}' => {
            raw.push((g.cx_l0, g.y0, g.cx_l1, g.cy_d3));
            raw.push((g.x0, g.cy_d0, g.cx_l1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.cx_l1, g.cy_d3));
        }
        // ╜ up double, left single
        '\u{255C}' => {
            raw.push((g.x0, g.cy_l0, g.cx_d3, g.cy_l1));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_l1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_l1));
        }
        // ╝ up double, left double
        '\u{255D}' => {
            raw.push((g.x0, g.cy_d2, g.cx_d3, g.cy_d3));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_d3));
            raw.push((g.x0, g.cy_d0, g.cx_d1, g.cy_d1));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_d1));
        }
        // ╞ vertical single, right double
        '\u{255E}' => {
            raw.push((g.cx_l0, g.y0, g.cx_l1, g.y1));
            raw.push((g.cx_l1, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.cx_l1, g.cy_d2, g.x1, g.cy_d3));
        }
        // ╟ vertical double, right single
        '\u{255F}' => {
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.y1));
            raw.push((g.cx_d3, g.cy_l0, g.x1, g.cy_l1));
        }
        // ╠ vertical double, right double
        '\u{2560}' => {
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_d1));
            raw.push((g.cx_d2, g.cy_d2, g.cx_d3, g.y1));
            raw.push((g.cx_d2, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.cx_d2, g.cy_d2, g.x1, g.cy_d3));
        }
        // ╡ vertical single, left double
        '\u{2561}' => {
            raw.push((g.cx_l0, g.y0, g.cx_l1, g.y1));
            raw.push((g.x0, g.cy_d0, g.cx_l0, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.cx_l0, g.cy_d3));
        }
        // ╢ vertical double, left single
        '\u{2562}' => {
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.y1));
            raw.push((g.x0, g.cy_l0, g.cx_d0, g.cy_l1));
        }
        // ╣ vertical double, left double
        '\u{2563}' => {
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.y1));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_d1));
            raw.push((g.cx_d0, g.cy_d2, g.cx_d1, g.y1));
            raw.push((g.x0, g.cy_d0, g.cx_d1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.cx_d1, g.cy_d3));
        }
        // ╤ down single, horizontal double
        '\u{2564}' => {
            raw.push((g.x0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.x1, g.cy_d3));
            raw.push((g.cx_l0, g.cy_d3, g.cx_l1, g.y1));
        }
        // ╥ down double, horizontal single
        '\u{2565}' => {
            raw.push((g.x0, g.cy_l0, g.x1, g.cy_l1));
            raw.push((g.cx_d0, g.cy_l1, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.cy_l1, g.cx_d3, g.y1));
        }
        // ╦ down double, horizontal double
        '\u{2566}' => {
            raw.push((g.x0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.cx_d1, g.cy_d3));
            raw.push((g.cx_d2, g.cy_d2, g.x1, g.cy_d3));
            raw.push((g.cx_d0, g.cy_d2, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.cy_d2, g.cx_d3, g.y1));
        }
        // ╧ up single, horizontal double
        '\u{2567}' => {
            raw.push((g.x0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.x1, g.cy_d3));
            raw.push((g.cx_l0, g.y0, g.cx_l1, g.cy_d0));
        }
        // ╨ up double, horizontal single
        '\u{2568}' => {
            raw.push((g.x0, g.cy_l0, g.x1, g.cy_l1));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_l0));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_l0));
        }
        // ╩ up double, horizontal double
        '\u{2569}' => {
            raw.push((g.x0, g.cy_d2, g.x1, g.cy_d3));
            raw.push((g.x0, g.cy_d0, g.cx_d1, g.cy_d1));
            raw.push((g.cx_d2, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_d1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_d1));
        }
        // ╪ vertical single, horizontal double
        '\u{256A}' => {
            raw.push((g.cx_l0, g.y0, g.cx_l1, g.y1));
            raw.push((g.x0, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.x1, g.cy_d3));
        }
        // ╫ vertical double, horizontal single
        '\u{256B}' => {
            raw.push((g.x0, g.cy_l0, g.x1, g.cy_l1));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.y1));
        }
        // ╬ vertical double, horizontal double (open center box)
        '\u{256C}' => {
            raw.push((g.x0, g.cy_d0, g.cx_d1, g.cy_d1));
            raw.push((g.cx_d2, g.cy_d0, g.x1, g.cy_d1));
            raw.push((g.x0, g.cy_d2, g.cx_d1, g.cy_d3));
            raw.push((g.cx_d2, g.cy_d2, g.x1, g.cy_d3));
            raw.push((g.cx_d0, g.y0, g.cx_d1, g.cy_d1));
            raw.push((g.cx_d2, g.y0, g.cx_d3, g.cy_d1));
            raw.push((g.cx_d0, g.cy_d2, g.cx_d1, g.y1));
            raw.push((g.cx_d2, g.cy_d2, g.cx_d3, g.y1));
        }
        _ => {}
    }
}

fn box_dashed(g: &CellGrid, horizontal: bool, count: i32, heavy: bool, raw: &mut Vec<IRect>) {
    let n = count.max(2);
    if horizontal {
        let (y0, y1) = if heavy {
            (g.cy_h0, g.cy_h1)
        } else {
            (g.cy_l0, g.cy_l1)
        };
        let span = g.w.max(1);
        for i in 0..n {
            let p0 = g.x0 + (i * span) / n;
            let p1 = g.x0 + ((i + 1) * span) / n;
            let seg_len = (p1 - p0).max(1);
            let gap = if seg_len >= 2 {
                (seg_len / 3).max(1)
            } else {
                0
            };
            let d1 = (p1 - gap).max(p0 + 1).min(g.x1);
            if p0 < d1 {
                raw.push((p0, y0, d1, y1));
            }
        }
    } else {
        let (x0, x1) = if heavy {
            (g.cx_h0, g.cx_h1)
        } else {
            (g.cx_l0, g.cx_l1)
        };
        let span = g.h.max(1);
        for i in 0..n {
            let p0 = g.y0 + (i * span) / n;
            let p1 = g.y0 + ((i + 1) * span) / n;
            let seg_len = (p1 - p0).max(1);
            let gap = if seg_len >= 2 {
                (seg_len / 3).max(1)
            } else {
                0
            };
            let d1 = (p1 - gap).max(p0 + 1).min(g.y1);
            if p0 < d1 {
                raw.push((x0, p0, x1, d1));
            }
        }
    }
}

/// Builds an antialiased vector [`Path`] for rounded box corners (`╭╮╯╰`, `U+256D..=U+2570`)
/// and Powerline separator glyphs (`U+E0B0..=U+E0BF`), snapped to the exact same device-pixel
/// [`CellGrid`] as [`sprite_quads`] and optionally translated by `(translate_x, translate_y)`.
pub fn sprite_path_translated(
    c: char,
    cell_x: f32,
    cell_y: f32,
    cell_w: f32,
    cell_h: f32,
    scale: f32,
    translate_x: f32,
    translate_y: f32,
) -> Option<Path> {
    if !is_vector_sprite(c) || cell_w <= 0.0 || cell_h <= 0.0 {
        return None;
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let g = CellGrid::new(cell_x, cell_y, cell_w, cell_h, scale);
    let inv = 1.0 / scale;

    let x0 = g.x0 as f32 * inv;
    let y0 = g.y0 as f32 * inv;
    let x1 = g.x1 as f32 * inv;
    let y1 = g.y1 as f32 * inv;
    let stroke_w = (g.light as f32 * inv).max(inv);
    let half_s = stroke_w * 0.5;
    let ym = (y0 + y1) * 0.5;
    let rx = (x1 - x0).max(inv);
    let ry = ((y1 - y0) * 0.5).max(inv);
    // Standard cubic Bezier approximation constant for a 90° circular/elliptical arc:
    // 4/3 * (sqrt(2) - 1) ≈ 0.55228475.
    const K: f32 = 0.55228475;

    let make_stroke = || {
        PathBuilder::stroke(px(stroke_w)).with_style(PathStyle::Stroke(StrokeOptions {
            line_width: stroke_w,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Round,
            miter_limit: 4.0,
        }))
    };

    let mut pb = match c {
        // ── Smooth Antialiased Rounded Box Corners (U+256D..=U+2570) ────────
        // Terminated flush at the exact device-pixel midpoints of `─` (`cy`) and `│` (`cx`)
        // with `LineCap::Butt` so adjacent box-drawing cells join seamlessly at any DPI.
        '\u{256D}' | '\u{256E}' | '\u{256F}' | '\u{2570}' => {
            let cx = (g.cx_l0 + g.cx_l1) as f32 * 0.5 * inv;
            let cy = (g.cy_l0 + g.cy_l1) as f32 * 0.5 * inv;
            let mut pb = PathBuilder::stroke(px(stroke_w));
            match c {
                // ╭ right + down
                '\u{256D}' => {
                    let r = (x1 - cx).min(y1 - cy).max(0.0);
                    pb.move_to(point(px(x1), px(cy)));
                    if x1 - (cx + r) > 1e-4 {
                        pb.line_to(point(px(cx + r), px(cy)));
                    }
                    if r > 1e-4 {
                        pb.cubic_bezier_to(
                            point(px(cx), px(cy + r)),
                            point(px(cx + r * (1.0 - K)), px(cy)),
                            point(px(cx), px(cy + r * (1.0 - K))),
                        );
                    }
                    if y1 - (cy + r) > 1e-4 {
                        pb.line_to(point(px(cx), px(y1)));
                    }
                }
                // ╮ left + down
                '\u{256E}' => {
                    let r = (cx - x0).min(y1 - cy).max(0.0);
                    pb.move_to(point(px(x0), px(cy)));
                    if (cx - r) - x0 > 1e-4 {
                        pb.line_to(point(px(cx - r), px(cy)));
                    }
                    if r > 1e-4 {
                        pb.cubic_bezier_to(
                            point(px(cx), px(cy + r)),
                            point(px(cx - r * (1.0 - K)), px(cy)),
                            point(px(cx), px(cy + r * (1.0 - K))),
                        );
                    }
                    if y1 - (cy + r) > 1e-4 {
                        pb.line_to(point(px(cx), px(y1)));
                    }
                }
                // ╯ left + up
                '\u{256F}' => {
                    let r = (cx - x0).min(cy - y0).max(0.0);
                    pb.move_to(point(px(x0), px(cy)));
                    if (cx - r) - x0 > 1e-4 {
                        pb.line_to(point(px(cx - r), px(cy)));
                    }
                    if r > 1e-4 {
                        pb.cubic_bezier_to(
                            point(px(cx), px(cy - r)),
                            point(px(cx - r * (1.0 - K)), px(cy)),
                            point(px(cx), px(cy - r * (1.0 - K))),
                        );
                    }
                    if (cy - r) - y0 > 1e-4 {
                        pb.line_to(point(px(cx), px(y0)));
                    }
                }
                // ╰ right + up
                '\u{2570}' => {
                    let r = (x1 - cx).min(cy - y0).max(0.0);
                    pb.move_to(point(px(x1), px(cy)));
                    if x1 - (cx + r) > 1e-4 {
                        pb.line_to(point(px(cx + r), px(cy)));
                    }
                    if r > 1e-4 {
                        pb.cubic_bezier_to(
                            point(px(cx), px(cy - r)),
                            point(px(cx + r * (1.0 - K)), px(cy)),
                            point(px(cx), px(cy - r * (1.0 - K))),
                        );
                    }
                    if (cy - r) - y0 > 1e-4 {
                        pb.line_to(point(px(cx), px(y0)));
                    }
                }
                _ => unreachable!(),
            }
            pb
        }

        // ── Powerline Triangles & Chevrons (U+E0B0..=U+E0B3) ────────────────
        // U+E0B0: Rightwards black arrowhead (filled right triangle)
        '\u{E0B0}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x0), px(y0)));
            pb.line_to(point(px(x1), px(ym)));
            pb.line_to(point(px(x0), px(y1)));
            pb.close();
            pb
        }
        // U+E0B1: Rightwards chevron outline
        '\u{E0B1}' => {
            let mut pb = make_stroke();
            pb.move_to(point(px(x0), px(y0)));
            pb.line_to(point(px((x1 - half_s).max(x0)), px(ym)));
            pb.line_to(point(px(x0), px(y1)));
            pb
        }
        // U+E0B2: Leftwards black arrowhead (filled left triangle)
        '\u{E0B2}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x1), px(y0)));
            pb.line_to(point(px(x0), px(ym)));
            pb.line_to(point(px(x1), px(y1)));
            pb.close();
            pb
        }
        // U+E0B3: Leftwards chevron outline
        '\u{E0B3}' => {
            let mut pb = make_stroke();
            pb.move_to(point(px(x1), px(y0)));
            pb.line_to(point(px((x0 + half_s).min(x1)), px(ym)));
            pb.line_to(point(px(x1), px(y1)));
            pb
        }

        // ── Powerline Extra Semicircles (U+E0B4..=U+E0B7) ───────────────────
        // U+E0B4: Filled right half-circle
        '\u{E0B4}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x0), px(y0)));
            pb.cubic_bezier_to(
                point(px(x1), px(ym)),
                point(px(x0 + rx * K), px(y0)),
                point(px(x1), px(ym - ry * K)),
            );
            pb.cubic_bezier_to(
                point(px(x0), px(y1)),
                point(px(x1), px(ym + ry * K)),
                point(px(x0 + rx * K), px(y1)),
            );
            pb.close();
            pb
        }
        // U+E0B5: Right half-circle outline
        '\u{E0B5}' => {
            let mut pb = make_stroke();
            let y0_in = (y0 + half_s).min(ym);
            let y1_in = (y1 - half_s).max(ym);
            let x1_in = (x1 - half_s).max(x0);
            let rx_in = (x1_in - x0).max(inv);
            let ry_in = ((y1_in - y0_in) * 0.5).max(inv);
            pb.move_to(point(px(x0), px(y0_in)));
            pb.cubic_bezier_to(
                point(px(x1_in), px(ym)),
                point(px(x0 + rx_in * K), px(y0_in)),
                point(px(x1_in), px(ym - ry_in * K)),
            );
            pb.cubic_bezier_to(
                point(px(x0), px(y1_in)),
                point(px(x1_in), px(ym + ry_in * K)),
                point(px(x0 + rx_in * K), px(y1_in)),
            );
            pb
        }
        // U+E0B6: Filled left half-circle
        '\u{E0B6}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x1), px(y0)));
            pb.cubic_bezier_to(
                point(px(x0), px(ym)),
                point(px(x1 - rx * K), px(y0)),
                point(px(x0), px(ym - ry * K)),
            );
            pb.cubic_bezier_to(
                point(px(x1), px(y1)),
                point(px(x0), px(ym + ry * K)),
                point(px(x1 - rx * K), px(y1)),
            );
            pb.close();
            pb
        }
        // U+E0B7: Left half-circle outline
        '\u{E0B7}' => {
            let mut pb = make_stroke();
            let y0_in = (y0 + half_s).min(ym);
            let y1_in = (y1 - half_s).max(ym);
            let x0_in = (x0 + half_s).min(x1);
            let rx_in = (x1 - x0_in).max(inv);
            let ry_in = ((y1_in - y0_in) * 0.5).max(inv);
            pb.move_to(point(px(x1), px(y0_in)));
            pb.cubic_bezier_to(
                point(px(x0_in), px(ym)),
                point(px(x1 - rx_in * K), px(y0_in)),
                point(px(x0_in), px(ym - ry_in * K)),
            );
            pb.cubic_bezier_to(
                point(px(x1), px(y1_in)),
                point(px(x0_in), px(ym + ry_in * K)),
                point(px(x1 - rx_in * K), px(y1_in)),
            );
            pb
        }

        // ── Powerline Extra Slanted Wedges & Dividers (U+E0B8..=U+E0BF) ─────
        // U+E0B8: Lower-left filled triangle
        '\u{E0B8}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x0), px(y0)));
            pb.line_to(point(px(x1), px(y1)));
            pb.line_to(point(px(x0), px(y1)));
            pb.close();
            pb
        }
        // U+E0B9 / U+E0BF: Backslash divider (`\`)
        '\u{E0B9}' | '\u{E0BF}' => {
            let mut pb = make_stroke();
            pb.move_to(point(px(x0), px(y0)));
            pb.line_to(point(px(x1), px(y1)));
            pb
        }
        // U+E0BA: Lower-right filled triangle
        '\u{E0BA}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x1), px(y0)));
            pb.line_to(point(px(x1), px(y1)));
            pb.line_to(point(px(x0), px(y1)));
            pb.close();
            pb
        }
        // U+E0BB / U+E0BD: Forward slash divider (`/`)
        '\u{E0BB}' | '\u{E0BD}' => {
            let mut pb = make_stroke();
            pb.move_to(point(px(x1), px(y0)));
            pb.line_to(point(px(x0), px(y1)));
            pb
        }
        // U+E0BC: Upper-left filled triangle
        '\u{E0BC}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x0), px(y0)));
            pb.line_to(point(px(x1), px(y0)));
            pb.line_to(point(px(x0), px(y1)));
            pb.close();
            pb
        }
        // U+E0BE: Upper-right filled triangle
        '\u{E0BE}' => {
            let mut pb = PathBuilder::fill();
            pb.move_to(point(px(x0), px(y0)));
            pb.line_to(point(px(x1), px(y0)));
            pb.line_to(point(px(x1), px(y1)));
            pb.close();
            pb
        }
        _ => return None,
    };

    if translate_x != 0.0 || translate_y != 0.0 {
        pb.translate(point(px(translate_x), px(translate_y)));
    }
    pb.build().ok()
}

/// Builds an antialiased vector [`Path`] for a vector sprite glyph at `(cell_x, cell_y)`.
#[cfg(test)]
#[inline]
pub fn sprite_path(
    c: char,
    cell_x: f32,
    cell_y: f32,
    cell_w: f32,
    cell_h: f32,
    scale: f32,
) -> Option<Path> {
    sprite_path_translated(c, cell_x, cell_y, cell_w, cell_h, scale, 0.0, 0.0)
}

/// Stepped disjoint horizontal slices for `╱`, `╲`, `╳` (merging center overlap on `╳`).
fn box_diagonal(g: &CellGrid, up_right: bool, down_right: bool, raw: &mut Vec<IRect>) {
    let steps = (g.h / g.light.max(1)).clamp(1, 24);
    let half_w = ((g.w as f32 / steps as f32).max(g.light as f32) * 0.5).max(0.5);

    for i in 0..steps {
        let sy0 = g.y0 + (i * g.h) / steps;
        let sy1 = g.y0 + ((i + 1) * g.h) / steps;
        if sy0 >= sy1 {
            continue;
        }
        let t = (i as f32 + 0.5) / steps as f32;

        let span_ur = up_right.then(|| {
            let cx = g.x0 as f32 + (1.0 - t) * g.w as f32;
            let sx0 = (cx - half_w).floor() as i32;
            let sx1 = (cx + half_w).ceil() as i32;
            (sx0.max(g.x0), sx1.min(g.x1).max(sx0.max(g.x0) + 1).min(g.x1))
        });
        let span_dr = down_right.then(|| {
            let cx = g.x0 as f32 + t * g.w as f32;
            let sx0 = (cx - half_w).floor() as i32;
            let sx1 = (cx + half_w).ceil() as i32;
            (sx0.max(g.x0), sx1.min(g.x1).max(sx0.max(g.x0) + 1).min(g.x1))
        });

        match (span_ur, span_dr) {
            (Some((a0, a1)), Some((b0, b1))) => {
                if a0 <= b1 && b0 <= a1 {
                    raw.push((a0.min(b0), sy0, a1.max(b1), sy1));
                } else {
                    if a0 < a1 {
                        raw.push((a0, sy0, a1, sy1));
                    }
                    if b0 < b1 {
                        raw.push((b0, sy0, b1, sy1));
                    }
                }
            }
            (Some((a0, a1)), None) | (None, Some((a0, a1))) => {
                if a0 < a1 {
                    raw.push((a0, sy0, a1, sy1));
                }
            }
            (None, None) => {}
        }
    }
}

/// Maps light/heavy box-drawing code points to `(left, right, up, down)`.
fn box_arms(c: char) -> Option<(Arm, Arm, Arm, Arm)> {
    use Arm::{Heavy as H, Light as L, None as N};
    let arms = match c {
        '\u{2500}' => (L, L, N, N), // ─
        '\u{2501}' => (H, H, N, N), // ━
        '\u{2502}' => (N, N, L, L), // │
        '\u{2503}' => (N, N, H, H), // ┃
        '\u{250C}' => (N, L, N, L), // ┌
        '\u{250D}' => (N, H, N, L), // ┍
        '\u{250E}' => (N, L, N, H), // ┎
        '\u{250F}' => (N, H, N, H), // ┏
        '\u{2510}' => (L, N, N, L), // ┐
        '\u{2511}' => (H, N, N, L), // ┑
        '\u{2512}' => (L, N, N, H), // ┒
        '\u{2513}' => (H, N, N, H), // ┓
        '\u{2514}' => (N, L, L, N), // └
        '\u{2515}' => (N, H, L, N), // ┕
        '\u{2516}' => (N, L, H, N), // ┖
        '\u{2517}' => (N, H, H, N), // ┗
        '\u{2518}' => (L, N, L, N), // ┘
        '\u{2519}' => (H, N, L, N), // ┙
        '\u{251A}' => (L, N, H, N), // ┚
        '\u{251B}' => (H, N, H, N), // ┛
        '\u{251C}' => (N, L, L, L), // ├
        '\u{251D}' => (N, H, L, L), // ┝
        '\u{251E}' => (N, L, H, L), // ┞
        '\u{251F}' => (N, L, L, H), // ┟
        '\u{2520}' => (N, L, H, H), // ┠
        '\u{2521}' => (N, H, H, L), // ┡
        '\u{2522}' => (N, H, L, H), // ┢
        '\u{2523}' => (N, H, H, H), // ┣
        '\u{2524}' => (L, N, L, L), // ┤
        '\u{2525}' => (H, N, L, L), // ┥
        '\u{2526}' => (L, N, H, L), // ┦
        '\u{2527}' => (L, N, L, H), // ┧
        '\u{2528}' => (L, N, H, H), // ┨
        '\u{2529}' => (H, N, H, L), // ┩
        '\u{252A}' => (H, N, L, H), // ┪
        '\u{252B}' => (H, N, H, H), // ┫
        '\u{252C}' => (L, L, N, L), // ┬
        '\u{252D}' => (H, L, N, L), // ┭
        '\u{252E}' => (L, H, N, L), // ┮
        '\u{252F}' => (H, H, N, L), // ┯
        '\u{2530}' => (L, L, N, H), // ┰
        '\u{2531}' => (H, L, N, H), // ┱
        '\u{2532}' => (L, H, N, H), // ┲
        '\u{2533}' => (H, H, N, H), // ┳
        '\u{2534}' => (L, L, L, N), // ┴
        '\u{2535}' => (H, L, L, N), // ┵
        '\u{2536}' => (L, H, L, N), // ┶
        '\u{2537}' => (H, H, L, N), // ┷
        '\u{2538}' => (L, L, H, N), // ┸
        '\u{2539}' => (H, L, H, N), // ┹
        '\u{253A}' => (L, H, H, N), // ┺
        '\u{253B}' => (H, H, H, N), // ┻
        '\u{253C}' => (L, L, L, L), // ┼
        '\u{253D}' => (H, L, L, L), // ┽
        '\u{253E}' => (L, H, L, L), // ┾
        '\u{253F}' => (H, H, L, L), // ┿
        '\u{2540}' => (L, L, H, L), // ╀
        '\u{2541}' => (L, L, L, H), // ╁
        '\u{2542}' => (L, L, H, H), // ╂
        '\u{2543}' => (H, L, H, L), // ╃
        '\u{2544}' => (L, H, H, L), // ╄
        '\u{2545}' => (H, L, L, H), // ╅
        '\u{2546}' => (L, H, L, H), // ╆
        '\u{2547}' => (H, H, H, L), // ╇
        '\u{2548}' => (H, H, L, H), // ╈
        '\u{2549}' => (H, L, H, H), // ╉
        '\u{254A}' => (L, H, H, H), // ╊
        '\u{254B}' => (H, H, H, H), // ╋
        '\u{2574}' => (L, N, N, N), // ╴
        '\u{2575}' => (N, N, L, N), // ╵
        '\u{2576}' => (N, L, N, N), // ╶
        '\u{2577}' => (N, N, N, L), // ╷
        '\u{2578}' => (H, N, N, N), // ╸
        '\u{2579}' => (N, N, H, N), // ╹
        '\u{257A}' => (N, H, N, N), // ╺
        '\u{257B}' => (N, N, N, H), // ╻
        '\u{257C}' => (L, H, N, N), // ╼
        '\u{257D}' => (N, N, L, H), // ╽
        '\u{257E}' => (H, L, N, N), // ╾
        '\u{257F}' => (N, N, H, L), // ╿
        _ => return None,
    };
    Some(arms)
}

#[inline]
fn emit_irects(rects: &[IRect], scale: f32, color: Hsla) -> Vec<(Bounds<Pixels>, Hsla)> {
    let inv = 1.0 / scale;
    let mut out = Vec::with_capacity(rects.len());
    for &(x0, y0, x1, y1) in rects {
        if x1 > x0 && y1 > y0 {
            out.push((
                Bounds::new(
                    point(px(x0 as f32 * inv), px(y0 as f32 * inv)),
                    size(px((x1 - x0) as f32 * inv), px((y1 - y0) as f32 * inv)),
                ),
                color,
            ));
        }
    }
    out
}

/// Decodes a Legacy Computing Sextant (`U+1FB00..=U+1FB3B`) into its 6-bit pattern:
/// bit 0 = top-left, bit 1 = top-right, bit 2 = mid-left, bit 3 = mid-right,
/// bit 4 = bottom-left, bit 5 = bottom-right.
#[inline]
fn sextant_mask(c: char) -> Option<u8> {
    let cp = c as u32;
    if !(0x1FB00..=0x1FB3B).contains(&cp) {
        return None;
    }
    let idx = (cp - 0x1FB00) as u8;
    // Skip 0 (space), 21 (▌ left half), 42 (▐ right half), and 63 (█ full block).
    let mask = if idx < 20 {
        idx + 1
    } else if idx < 40 {
        idx + 2
    } else {
        idx + 3
    };
    Some(mask)
}

/// Generates device-pixel-snapped, strictly disjoint quads for a procedural sprite glyph.
///
/// Adjacent cells share snapped edge coordinates (`snap(cell_x + cell_w) == snap(next_cell_x)`)
/// so lines, blocks, shades, and sextants abut with zero hairline gaps or double-alpha seams.
pub fn sprite_quads(
    c: char,
    cell_x: f32,
    cell_y: f32,
    cell_w: f32,
    cell_h: f32,
    scale: f32,
    color: Hsla,
) -> Vec<(Bounds<Pixels>, Hsla)> {
    if !is_quad_sprite(c) || cell_w <= 0.0 || cell_h <= 0.0 {
        return Vec::new();
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let g = CellGrid::new(cell_x, cell_y, cell_w, cell_h, scale);

    // 1. Legacy Computing Sextants (U+1FB00..=U+1FB3B): 2×3 grid merging identical adjacent rows.
    if let Some(mask) = sextant_mask(c) {
        let xs = [g.x0, g.x0 + (g.w + 1) / 2, g.x1];
        let ys = [g.y0, g.y0 + (g.h + 1) / 3, g.y0 + (2 * g.h + 1) / 3, g.y1];
        let row_pats = [mask & 0b11, (mask >> 2) & 0b11, (mask >> 4) & 0b11];

        let mut merged: Vec<IRect> = Vec::with_capacity(3);
        let mut r = 0usize;
        while r < 3 {
            let pat = row_pats[r];
            if pat == 0 {
                r += 1;
                continue;
            }
            let r_start = r;
            while r + 1 < 3 && row_pats[r + 1] == pat {
                r += 1;
            }
            let (rx0, rx1) = match pat {
                0b01 => (xs[0], xs[1]),
                0b10 => (xs[1], xs[2]),
                0b11 => (xs[0], xs[2]),
                _ => unreachable!(),
            };
            let ry0 = ys[r_start];
            let ry1 = ys[r + 1];
            if rx1 > rx0 && ry1 > ry0 {
                merged.push((rx0, ry0, rx1, ry1));
            }
            r += 1;
        }
        return emit_irects(&merged, scale, color);
    }

    // 2. Block Elements (U+2580..=U+259F).
    if ('\u{2580}'..='\u{259F}').contains(&c) {
        let mut rects: Vec<IRect> = Vec::with_capacity(2);
        let mut effective_color = color;

        let frac_x = |num: i32, den: i32| g.x0 + ((g.w * num + den / 2) / den);
        let frac_y = |num: i32, den: i32| g.y0 + ((g.h * num + den / 2) / den);

        match c {
            // ▀ Upper half block
            '\u{2580}' => rects.push((g.x0, g.y0, g.x1, frac_y(1, 2))),
            // ▁▂▃▄▅▆▇ Lower 1/8 .. 7/8 blocks
            '\u{2581}'..='\u{2587}' => {
                let eighths = (c as i32) - 0x2580; // 1..=7
                let top = frac_y(8 - eighths, 8).min(g.y1 - 1);
                rects.push((g.x0, top, g.x1, g.y1));
            }
            // █ Full block
            '\u{2588}' => rects.push((g.x0, g.y0, g.x1, g.y1)),
            // ▉▊▋▌▍▎▏ Left 7/8 .. 1/8 blocks
            '\u{2589}'..='\u{258F}' => {
                let eighths = 8 - ((c as i32) - 0x2588); // 7 down to 1
                let right = frac_x(eighths, 8).max(g.x0 + 1);
                rects.push((g.x0, g.y0, right, g.y1));
            }
            // ▐ Right half block
            '\u{2590}' => rects.push((frac_x(1, 2), g.y0, g.x1, g.y1)),
            // ░▒▓ Light / Medium / Dark shade (alpha multiplier 0.25 / 0.50 / 0.75)
            '\u{2591}' => {
                effective_color = Hsla {
                    a: (color.a * 0.25).clamp(0.0, 1.0),
                    ..color
                };
                rects.push((g.x0, g.y0, g.x1, g.y1));
            }
            '\u{2592}' => {
                effective_color = Hsla {
                    a: (color.a * 0.50).clamp(0.0, 1.0),
                    ..color
                };
                rects.push((g.x0, g.y0, g.x1, g.y1));
            }
            '\u{2593}' => {
                effective_color = Hsla {
                    a: (color.a * 0.75).clamp(0.0, 1.0),
                    ..color
                };
                rects.push((g.x0, g.y0, g.x1, g.y1));
            }
            // ▔ Upper one eighth block
            '\u{2594}' => {
                let bot = frac_y(1, 8).max(g.y0 + 1);
                rects.push((g.x0, g.y0, g.x1, bot));
            }
            // ▕ Right one eighth block
            '\u{2595}' => {
                let left = frac_x(7, 8).min(g.x1 - 1);
                rects.push((left, g.y0, g.x1, g.y1));
            }
            // ▖..▟ Quadrants (2×2 grid: bit0=UL, bit1=UR, bit2=LL, bit3=LR)
            '\u{2596}'..='\u{259F}' => {
                let qmask: u8 = match c {
                    '\u{2596}' => 0b0100, // ▖ LL
                    '\u{2597}' => 0b1000, // ▗ LR
                    '\u{2598}' => 0b0001, // ▘ UL
                    '\u{2599}' => 0b1101, // ▙ UL | LL | LR
                    '\u{259A}' => 0b1001, // ▚ UL | LR
                    '\u{259B}' => 0b0111, // ▛ UL | UR | LL
                    '\u{259C}' => 0b1011, // ▜ UL | UR | LR
                    '\u{259D}' => 0b0010, // ▝ UR
                    '\u{259E}' => 0b0110, // ▞ UR | LL
                    '\u{259F}' => 0b1110, // ▟ UR | LL | LR
                    _ => 0,
                };
                let xm = frac_x(1, 2);
                let ym = frac_y(1, 2);
                let top = qmask & 0b11;
                let bot = (qmask >> 2) & 0b11;
                if top == bot && top != 0 {
                    let (rx0, rx1) = match top {
                        0b01 => (g.x0, xm),
                        0b10 => (xm, g.x1),
                        _ => (g.x0, g.x1),
                    };
                    rects.push((rx0, g.y0, rx1, g.y1));
                } else {
                    if top != 0 {
                        let (rx0, rx1) = match top {
                            0b01 => (g.x0, xm),
                            0b10 => (xm, g.x1),
                            _ => (g.x0, g.x1),
                        };
                        rects.push((rx0, g.y0, rx1, ym));
                    }
                    if bot != 0 {
                        let (rx0, rx1) = match bot {
                            0b01 => (g.x0, xm),
                            0b10 => (xm, g.x1),
                            _ => (g.x0, g.x1),
                        };
                        rects.push((rx0, ym, rx1, g.y1));
                    }
                }
            }
            _ => {}
        }

        return emit_irects(&rects, scale, effective_color);
    }

    // 3. Box Drawing (U+2500..=U+257F).
    let mut raw: Vec<IRect> = Vec::with_capacity(8);
    if let Some((l, r, u, d)) = box_arms(c) {
        box_light_heavy(&g, l, r, u, d, &mut raw);
    } else {
        match c {
            '\u{2504}' => box_dashed(&g, true, 3, false, &mut raw),
            '\u{2505}' => box_dashed(&g, true, 3, true, &mut raw),
            '\u{2506}' => box_dashed(&g, false, 3, false, &mut raw),
            '\u{2507}' => box_dashed(&g, false, 3, true, &mut raw),
            '\u{2508}' => box_dashed(&g, true, 4, false, &mut raw),
            '\u{2509}' => box_dashed(&g, true, 4, true, &mut raw),
            '\u{250A}' => box_dashed(&g, false, 4, false, &mut raw),
            '\u{250B}' => box_dashed(&g, false, 4, true, &mut raw),
            '\u{254C}' => box_dashed(&g, true, 2, false, &mut raw),
            '\u{254D}' => box_dashed(&g, true, 2, true, &mut raw),
            '\u{254E}' => box_dashed(&g, false, 2, false, &mut raw),
            '\u{254F}' => box_dashed(&g, false, 2, true, &mut raw),
            '\u{2550}'..='\u{256C}' => box_double(&g, c, &mut raw),
            '\u{2571}' => box_diagonal(&g, true, false, &mut raw),
            '\u{2572}' => box_diagonal(&g, false, true, &mut raw),
            '\u{2573}' => box_diagonal(&g, true, true, &mut raw),
            _ => {}
        }
    }

    let disjoint = disjoint_union_rects(&raw, g.x0, g.y0, g.x1, g.y1);
    emit_irects(&disjoint, scale, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds_overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
        let ax0 = f32::from(a.origin.x);
        let ay0 = f32::from(a.origin.y);
        let ax1 = ax0 + f32::from(a.size.width);
        let ay1 = ay0 + f32::from(a.size.height);

        let bx0 = f32::from(b.origin.x);
        let by0 = f32::from(b.origin.y);
        let bx1 = bx0 + f32::from(b.size.width);
        let by1 = by0 + f32::from(b.size.height);

        // Strict interior overlap (touching edges are disjoint).
        const EPS: f32 = 1e-4;
        ax0 + EPS < bx1 && bx0 + EPS < ax1 && ay0 + EPS < by1 && by0 + EPS < ay1
    }

    fn assert_disjoint_and_snapped(
        c: char,
        cell_x: f32,
        cell_y: f32,
        cell_w: f32,
        cell_h: f32,
        scale: f32,
    ) {
        let color = Hsla {
            h: 0.5,
            s: 0.5,
            l: 0.6,
            a: 0.8,
        };
        let quads = sprite_quads(c, cell_x, cell_y, cell_w, cell_h, scale, color);
        assert!(
            !quads.is_empty(),
            "sprite U+{:04X} ({c}) produced zero quads",
            c as u32
        );

        let min_x = snap_to_device_pixel(cell_x, scale);
        let min_y = snap_to_device_pixel(cell_y, scale);
        let max_x = snap_to_device_pixel(cell_x + cell_w, scale);
        let max_y = snap_to_device_pixel(cell_y + cell_h, scale);

        for (i, &(q, _)) in quads.iter().enumerate() {
            let x0 = f32::from(q.origin.x);
            let y0 = f32::from(q.origin.y);
            let w = f32::from(q.size.width);
            let h = f32::from(q.size.height);
            let x1 = x0 + w;
            let y1 = y0 + h;

            assert!(w > 0.0 && h > 0.0, "degenerate quad for U+{:04X}", c as u32);
            assert!(
                x0 >= min_x - 1e-4 && y0 >= min_y - 1e-4 && x1 <= max_x + 1e-4 && y1 <= max_y + 1e-4,
                "quad out of cell bounds for U+{:04X}: ({x0},{y0})-({x1},{y1}) vs ({min_x},{min_y})-({max_x},{max_y})",
                c as u32
            );

            // Verify every edge lies on the device pixel grid.
            for edge in [x0, y0, x1, y1] {
                let dev = edge * scale;
                assert!(
                    (dev - dev.round()).abs() < 1e-3,
                    "edge {edge} not device-pixel snapped at scale {scale} for U+{:04X}",
                    c as u32
                );
            }

            // Verify pairwise disjointness (no double-alpha seams).
            for &(other, _) in &quads[i + 1..] {
                assert!(
                    !bounds_overlap(q, other),
                    "overlapping quads for U+{:04X} ({c}): {q:?} vs {other:?}",
                    c as u32
                );
            }
        }
    }

    #[test]
    fn classification_covers_all_procedural_blocks_and_powerline() {
        for cp in 0x2500u32..=0x259F {
            let c = char::from_u32(cp).unwrap();
            assert!(is_procedural_sprite(c), "missing U+{cp:04X}");
        }
        for cp in 0x1FB00u32..=0x1FB3B {
            let c = char::from_u32(cp).unwrap();
            assert!(is_procedural_sprite(c), "missing sextant U+{cp:04X}");
        }
        for cp in 0xE0B0u32..=0xE0BF {
            let c = char::from_u32(cp).unwrap();
            assert!(is_powerline_sprite(c), "missing powerline U+{cp:04X}");
            assert!(is_vector_sprite(c), "missing vector sprite U+{cp:04X}");
            assert!(is_procedural_sprite(c), "missing procedural U+{cp:04X}");
            assert!(!is_quad_sprite(c), "powerline U+{cp:04X} should be vector, not quad");
        }
        for c in ['╭', '╮', '╯', '╰'] {
            assert!(is_vector_sprite(c));
            assert!(is_procedural_sprite(c));
            assert!(!is_quad_sprite(c));
            assert!(!is_powerline_sprite(c));
        }
        assert!(!is_procedural_sprite('A'));
        assert!(!is_procedural_sprite(' '));
        assert!(!is_procedural_sprite('\u{24FF}'));
        assert!(!is_procedural_sprite('\u{25A0}'));
        assert!(!is_procedural_sprite('\u{1FB3C}'));
        assert!(!is_powerline_sprite('\u{E0AF}'));
        assert!(!is_powerline_sprite('\u{E0C0}'));
        assert!(!is_procedural_sprite('\u{E0AF}'));
        assert!(!is_procedural_sprite('\u{E0C0}'));
    }

    #[test]
    fn all_box_block_sextant_sprites_are_strictly_disjoint_and_snapped() {
        for scale in [1.0f32, 2.0, 3.0] {
            for cp in (0x2500u32..=0x259F).chain(0x1FB00u32..=0x1FB3B) {
                let c = char::from_u32(cp).unwrap();
                if is_vector_sprite(c) {
                    assert!(
                        sprite_path(c, 10.3, 20.0, 8.4, 17.0, scale).is_some(),
                        "vector sprite U+{cp:04X} failed to build path at scale {scale}"
                    );
                } else {
                    assert_disjoint_and_snapped(c, 10.3, 20.0, 8.4, 17.0, scale);
                }
            }
        }
    }

    #[test]
    fn rounded_corners_and_powerline_build_valid_vector_paths_at_all_scales() {
        for scale in [1.0f32, 2.0, 3.0] {
            for c in ['╭', '╮', '╯', '╰'] {
                assert!(
                    sprite_path(c, 0.0, 0.0, 8.4, 17.0, scale).is_some(),
                    "rounded corner {c} returned None at scale {scale}"
                );
                assert!(
                    sprite_path_translated(c, 8.4, 0.0, 8.4, 17.0, scale, 12.0, 34.0).is_some(),
                    "translated rounded corner {c} returned None at scale {scale}"
                );
                // Vector sprites should return empty quad lists so they never double-paint.
                assert!(sprite_quads(c, 0.0, 0.0, 8.4, 17.0, scale, Hsla::white()).is_empty());
            }
            for cp in 0xE0B0u32..=0xE0BF {
                let c = char::from_u32(cp).unwrap();
                assert!(
                    sprite_path(c, 0.0, 0.0, 8.4, 17.0, scale).is_some(),
                    "powerline U+{cp:04X} returned None at scale {scale}"
                );
                assert!(
                    sprite_path_translated(c, 8.4, 0.0, 8.4, 17.0, scale, 10.0, 20.0).is_some(),
                    "translated powerline U+{cp:04X} returned None at scale {scale}"
                );
            }
        }
        // Invalid/non-vector inputs return None safely.
        assert!(sprite_path('─', 0.0, 0.0, 8.4, 17.0, 2.0).is_none());
        assert!(sprite_path('╭', 0.0, 0.0, 0.0, 17.0, 2.0).is_none());
        assert!(sprite_path('\u{E0B0}', 0.0, 0.0, 8.4, 0.0, 2.0).is_none());
    }

    #[test]
    fn rounded_corner_centerlines_match_adjacent_box_segments() {
        let color = Hsla::white();
        for scale in [1.0f32, 2.0, 3.0] {
            let cw = 8.4;
            let ch = 17.0;
            let g_corner = CellGrid::new(0.0, 0.0, cw, ch, scale);
            let h_seg = sprite_quads('─', cw, 0.0, cw, ch, scale, color);
            let v_seg = sprite_quads('│', 0.0, ch, cw, ch, scale, color);
            assert_eq!(h_seg.len(), 1);
            assert_eq!(v_seg.len(), 1);

            let inv = 1.0 / scale;
            let corner_cy = (g_corner.cy_l0 + g_corner.cy_l1) as f32 * 0.5 * inv;
            let corner_cx = (g_corner.cx_l0 + g_corner.cx_l1) as f32 * 0.5 * inv;
            let h_cy = f32::from(h_seg[0].0.origin.y) + f32::from(h_seg[0].0.size.height) * 0.5;
            let v_cx = f32::from(v_seg[0].0.origin.x) + f32::from(v_seg[0].0.size.width) * 0.5;
            let corner_right = g_corner.x1 as f32 * inv;
            let corner_bottom = g_corner.y1 as f32 * inv;

            assert!((corner_cy - h_cy).abs() < 1e-5, "horizontal centerline drift at scale {scale}");
            assert!((corner_cx - v_cx).abs() < 1e-5, "vertical centerline drift at scale {scale}");
            assert!((corner_right - f32::from(h_seg[0].0.origin.x)).abs() < 1e-5);
            assert!((corner_bottom - f32::from(v_seg[0].0.origin.y)).abs() < 1e-5);
        }
    }

    #[test]
    fn full_block_and_adjacent_cells_cover_exact_bounds_with_zero_gap() {
        let color = Hsla {
            h: 0.0,
            s: 0.0,
            l: 1.0,
            a: 1.0,
        };
        let scale = 2.0;
        let cw = 7.8;
        let ch = 17.0;
        let q0 = sprite_quads('█', 0.0, 0.0, cw, ch, scale, color);
        let q1 = sprite_quads('█', cw, 0.0, cw, ch, scale, color);
        let q_below = sprite_quads('█', 0.0, ch, cw, ch, scale, color);
        assert_eq!(q0.len(), 1);
        assert_eq!(q1.len(), 1);
        assert_eq!(q_below.len(), 1);

        let right0 = f32::from(q0[0].0.origin.x) + f32::from(q0[0].0.size.width);
        let left1 = f32::from(q1[0].0.origin.x);
        assert!(
            (right0 - left1).abs() < 1e-5,
            "horizontal gap between cells: {right0} vs {left1}"
        );

        let bottom0 = f32::from(q0[0].0.origin.y) + f32::from(q0[0].0.size.height);
        let top_below = f32::from(q_below[0].0.origin.y);
        assert!(
            (bottom0 - top_below).abs() < 1e-5,
            "vertical gap between rows: {bottom0} vs {top_below}"
        );

        // Horizontal box lines across adjacent cells share identical Y and abut at X.
        let h0 = sprite_quads('─', 0.0, 0.0, cw, ch, scale, color);
        let h1 = sprite_quads('─', cw, 0.0, cw, ch, scale, color);
        assert_eq!(h0.len(), 1);
        assert_eq!(h1.len(), 1);
        assert_eq!(h0[0].0.origin.y, h1[0].0.origin.y);
        assert_eq!(h0[0].0.size.height, h1[0].0.size.height);
        let hr0 = f32::from(h0[0].0.origin.x) + f32::from(h0[0].0.size.width);
        let hl1 = f32::from(h1[0].0.origin.x);
        assert!((hr0 - hl1).abs() < 1e-5);
    }

    #[test]
    fn shade_blocks_scale_color_alpha() {
        let base = Hsla {
            h: 0.25,
            s: 0.6,
            l: 0.5,
            a: 0.8,
        };
        let light = sprite_quads('░', 0.0, 0.0, 8.0, 16.0, 2.0, base);
        let med = sprite_quads('▒', 0.0, 0.0, 8.0, 16.0, 2.0, base);
        let dark = sprite_quads('▓', 0.0, 0.0, 8.0, 16.0, 2.0, base);

        assert_eq!(light.len(), 1);
        assert_eq!(med.len(), 1);
        assert_eq!(dark.len(), 1);
        assert!((light[0].1.a - 0.20).abs() < 1e-5);
        assert!((med[0].1.a - 0.40).abs() < 1e-5);
        assert!((dark[0].1.a - 0.60).abs() < 1e-5);
    }

    #[test]
    fn sextants_merge_adjacent_identical_subrows() {
        let color = Hsla {
            h: 0.0,
            s: 0.0,
            l: 1.0,
            a: 1.0,
        };
        // U+1FB0E = mask 15 = 0b001111 -> top row 0b11, mid row 0b11, bot row 0b00 -> merges into 1 quad!
        let upper_two_thirds = sprite_quads('\u{1FB0E}', 0.0, 0.0, 8.0, 18.0, 2.0, color);
        assert_eq!(upper_two_thirds.len(), 1);
        assert_eq!(f32::from(upper_two_thirds[0].0.size.width), 8.0);
        assert_eq!(f32::from(upper_two_thirds[0].0.size.height), 12.0);

        // U+1FB04 = mask 5 = 0b000101 -> top-left + mid-left -> merges into 1 quad!
        let left_two_thirds = sprite_quads('\u{1FB04}', 0.0, 0.0, 8.0, 18.0, 2.0, color);
        assert_eq!(left_two_thirds.len(), 1);
        assert_eq!(f32::from(left_two_thirds[0].0.size.width), 4.0);
        assert_eq!(f32::from(left_two_thirds[0].0.size.height), 12.0);

        // U+1FB25 = idx 37 -> mask 39 = 0b100111 -> top=11, mid=01, bot=10 -> 3 disjoint quads!
        let staggered = sprite_quads('\u{1FB25}', 0.0, 0.0, 8.0, 18.0, 2.0, color);
        assert_eq!(staggered.len(), 3);
    }

    #[test]
    fn double_cross_has_open_center_and_disjoint_quads() {
        let color = Hsla {
            h: 0.0,
            s: 0.0,
            l: 1.0,
            a: 0.5,
        };
        let quads = sprite_quads('╬', 0.0, 0.0, 10.0, 20.0, 2.0, color);
        assert!(quads.len() >= 4);
        // Center pixel (5.0, 10.0) should NOT be covered by any quad.
        for &(q, _) in &quads {
            let x0 = f32::from(q.origin.x);
            let y0 = f32::from(q.origin.y);
            let x1 = x0 + f32::from(q.size.width);
            let y1 = y0 + f32::from(q.size.height);
            assert!(
                !(x0 <= 4.9 && x1 >= 5.1 && y0 <= 9.9 && y1 >= 10.1),
                "double cross center should remain open, but quad {q:?} covers it"
            );
        }
    }
}

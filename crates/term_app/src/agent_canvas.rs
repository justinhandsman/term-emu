use crate::theme::{px as zpx, rgb_hex};
use gpui_kit::{
    AnyElement, BorderStyle, Bounds, ContentMask, Corners, Edges, Hsla, IntoElement, ParentElement,
    PathBuilder, Pixels, Styled, canvas, div, fill, linear_color_stop, linear_gradient, point, px,
    quad, size,
};
use std::f32::consts::{FRAC_PI_2, TAU};
use term_core::AgentBackdropStyle;

// ── 5×7 Pixel Dot-Matrix Font for the Sailry-inspired `TermEmu` Hero Wordmark ──

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'e' => [0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110],
        'r' => [0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000],
        'm' => [0b00000, 0b00000, 0b11010, 0b10101, 0b10101, 0b10101, 0b10101],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'u' => [0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101],
        _ => [0; 7],
    }
}

/// GPU-painted dot-matrix pixel wordmark (`TermEmu`) modeled after Sailry's
/// `workspace.webp` dot-matrix hero, with a silky animated Teal-Sky-to-Warm-Peach
/// light shimmer gliding gently across the lit pixel grid.
pub fn render_dot_matrix_wordmark(word: &'static str, phase: f32, is_dark: bool) -> AnyElement {
    let chars: Vec<char> = word.chars().collect();
    let total_cols = chars.len() * 6 - 1;
    let cell = 6.5_f32;
    let width = total_cols as f32 * cell;
    let height = 7.0 * cell;

    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let dot_sz = 4.6_f32;

            let base_lit = if is_dark {
                rgb_hex(0xD8D8D4)
            } else {
                rgb_hex(0x22262A)
            };
            let teal_tint = rgb_hex(0x8AC5BD);
            let peach_tint = rgb_hex(0xF0C2AE);

            // Sweeping horizontal specular shimmer (0..1 across the wordmark)
            let wave_u = (phase * 0.28).sin() * 0.5 + 0.5;

            for (ci, ch) in chars.iter().enumerate() {
                let rows = glyph_5x7(*ch);
                for (r, &bits) in rows.iter().enumerate() {
                    for c in 0..5 {
                        if (bits >> (4 - c)) & 1 == 0 {
                            continue;
                        }
                        let gx = ci * 6 + c;
                        let u = gx as f32 / total_cols.max(1) as f32;
                        let x = ox + gx as f32 * cell;
                        let y = oy + r as f32 * cell;

                        // Gentle Sailry-style left-to-right gradient opacity + animated teal/peach sheen
                        let dist = (u - wave_u).abs();
                        let glow = (1.0 - (dist / 0.28)).clamp(0.0, 1.0);
                        let edge_fade = 1.0 - (u - 0.5).abs() * 0.42;
                        let alpha = (0.48 * edge_fade + 0.48 * glow).clamp(0.24, 0.96);

                        let color = if glow > 0.35 {
                            if u < 0.52 { teal_tint } else { peach_tint }
                        } else {
                            base_lit
                        };

                        window.paint_quad(quad(
                            Bounds::new(point(px(x), px(y)), size(px(dot_sz), px(dot_sz))),
                            Corners::all(px(1.1)),
                            color.opacity(alpha),
                            Edges::default(),
                            Hsla::transparent_black(),
                            BorderStyle::Solid,
                        ));
                    }
                }
            }
        },
    )
    .w(zpx(width))
    .h(zpx(height))
    .flex_shrink_0()
    .into_any_element()
}

/// Restrained, translucent atmospheric backdrop inspired by Sailry Harness's calm architectural
/// dark glass paired with a whisper of `Teal Sky Glow.svg` (animated translucent teal-to-peach
/// ambient glow & subtle halftone micro-dots) that NEVER obscures or competes with the workspace.
pub fn render_ambient_agent_backdrop(
    phase: f32,
    is_streaming: bool,
    is_dark: bool,
    style: AgentBackdropStyle,
    is_hero: bool,
) -> AnyElement {
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if w < 16.0 || h < 16.0 {
                return;
            }
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();

            let teal = rgb_hex(0x4C847E);
            let teal_hi = rgb_hex(0x8AC5BD);
            let peach = rgb_hex(0xF0C2AE);
            let dark_tint = if is_dark {
                rgb_hex(0x0E1113)
            } else {
                rgb_hex(0xF4F5F6)
            };

            let alpha_scale = if is_dark { 1.0 } else { 0.65 };

            // Subtle uniform frosted glass veil so desktop vibrancy breathes softly underneath
            window.paint_quad(fill(
                bounds,
                dark_tint.opacity(if is_dark { 0.24 } else { 0.30 }),
            ));

            if style != AgentBackdropStyle::MinimalGlass {
                // Single full-width seamless vertical wash dissolving cleanly to 0.0 (zero seams!)
                let wash_h = if is_hero {
                    (h * 0.54).clamp(180.0, 420.0)
                } else {
                    (h * 0.24).clamp(100.0, 200.0)
                };
                let hero_mult = if is_hero { 1.0 } else { 0.42 };
                let breath = (phase * 0.55).sin() * 0.015;

                window.paint_quad(fill(
                    Bounds::new(point(px(ox), px(oy)), size(px(w), px(wash_h))),
                    linear_gradient(
                        180.0,
                        linear_color_stop(
                            teal.opacity((0.20 + breath) * alpha_scale * hero_mult),
                            0.0,
                        ),
                        linear_color_stop(teal.opacity(0.0), 1.0),
                    ),
                ));
                window.paint_quad(fill(
                    Bounds::new(point(px(ox), px(oy)), size(px(w), px(wash_h * 0.65))),
                    linear_gradient(
                        180.0,
                        linear_color_stop(
                            peach.opacity((0.06 - breath * 0.4) * alpha_scale * hero_mult),
                            0.0,
                        ),
                        linear_color_stop(peach.opacity(0.0), 1.0),
                    ),
                ));

                // Fine subtle halftone shimmer dots across top sky on Hero when `TealSkyGlow` is selected
                if is_hero && style == AgentBackdropStyle::TealSkyGlow {
                    let spacing = 14.0_f32;
                    let max_y = (oy + h * 0.44).min(oy + h);
                    let cols = ((w / spacing).ceil() as usize).min(110);
                    let rows = (((max_y - oy) / spacing).ceil() as usize).min(42);
                    let dot_c = if is_dark {
                        teal_hi
                    } else {
                        rgb_hex(0x2B4C48)
                    };

                    for r in 0..rows {
                        let v = r as f32 / rows.max(1) as f32;
                        let vfade = (1.0 - v).powf(1.5);
                        if vfade <= 0.03 {
                            continue;
                        }
                        let y = oy + r as f32 * spacing + 6.0;
                        for c in 0..cols {
                            let x = ox + c as f32 * spacing + 6.0;
                            let shimmer = ((c as f32 * 0.22 + r as f32 * 0.18 - phase * 0.9).sin()
                                * 0.5
                                + 0.5)
                                * 0.55
                                + 0.45;
                            let a = 0.095 * vfade * shimmer * alpha_scale;
                            window.paint_quad(quad(
                                Bounds::new(point(px(x), px(y)), size(px(1.6), px(1.6))),
                                Corners::all(px(0.8)),
                                dot_c.opacity(a),
                                Edges::default(),
                                Hsla::transparent_black(),
                                BorderStyle::Solid,
                            ));
                        }
                    }
                }
            }

            // Continuous left-to-right streaming shimmer beam (feathered on both ends, never reverses)
            if is_streaming {
                let pulse_w = (w * 0.34).clamp(140.0, 380.0);
                let half_w = pulse_w * 0.5;
                let t = (phase * (32.0 / (TAU * 16.0))).rem_euclid(1.0);
                let start_x = ox - pulse_w + t * (w + pulse_w);
                let peak = peach.opacity(0.68);
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    // Left half: transparent teal -> warm peach center peak
                    window.paint_quad(fill(
                        Bounds::new(point(px(start_x), px(oy)), size(px(half_w), px(2.0))),
                        linear_gradient(
                            90.0,
                            linear_color_stop(teal_hi.opacity(0.0), 0.0),
                            linear_color_stop(peak, 1.0),
                        ),
                    ));
                    // Right half: warm peach center peak -> transparent tail
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(start_x + half_w), px(oy)),
                            size(px(half_w), px(2.0)),
                        ),
                        linear_gradient(
                            90.0,
                            linear_color_stop(peak, 0.0),
                            linear_color_stop(peach.opacity(0.0), 1.0),
                        ),
                    ));
                });
            }
        },
    )
    .size_full()
    .into_any_element()
}

/// Sailry `composer/track.go`-style tactile 26px rounded Thinking Effort Slider track!
/// Renders crisp step dots, primary fill (or animated fiery ember→amber gradient with
/// moving sheen on the highest effort level), and an opaque 30px floating thumb.
pub fn render_sailry_effort_track(
    step_idx: usize,
    total_steps: usize,
    phase: f32,
    is_dark: bool,
) -> AnyElement {
    let steps = total_steps.max(2);
    let idx = step_idx.min(steps - 1);
    let highest = idx + 1 == steps;
    let frac = idx as f32 / (steps - 1) as f32;

    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if w < 48.0 {
                return;
            }

            let track_h = 24.0_f32;
            let track_y = oy + (h - track_h) * 0.5;
            let track_x = ox + 4.0;
            let track_w = w - 8.0;
            let inner_pad = 14.0_f32;
            let inner_x = track_x + inner_pad;
            let inner_w = (track_w - inner_pad * 2.0).max(1.0);
            let thumb_cx = inner_x + inner_w * frac;

            // Base rounded track
            let track_bg = if is_dark {
                Hsla::white().opacity(0.08)
            } else {
                Hsla::black().opacity(0.08)
            };
            window.paint_quad(quad(
                Bounds::new(point(px(track_x), px(track_y)), size(px(track_w), px(track_h))),
                Corners::all(px(track_h * 0.5)),
                track_bg,
                Edges::default(),
                Hsla::transparent_black(),
                BorderStyle::Solid,
            ));

            // Filled portion up to thumb center
            let fill_w = (thumb_cx - track_x).clamp(track_h * 0.5, track_w);
            let fill_bounds = Bounds::new(
                point(px(track_x), px(track_y)),
                size(px(fill_w), px(track_h)),
            );
            if highest {
                // Fiery danger→amber gradient with gentle moving sheen (Sailry `track.go`!)
                window.paint_quad(quad(
                    fill_bounds,
                    Corners::all(px(track_h * 0.5)),
                    linear_gradient(
                        90.0,
                        linear_color_stop(rgb_hex(0xEF4444), 0.0),
                        linear_color_stop(rgb_hex(0xF59E0B), 1.0),
                    ),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));
                let sheen_w = (fill_w * 0.36).max(20.0);
                let sweep = ((phase * 0.55).sin() * 0.5 + 0.5) * (fill_w - sheen_w).max(0.0);
                window.paint_quad(quad(
                    Bounds::new(
                        point(px(track_x + sweep), px(track_y)),
                        size(px(sheen_w), px(track_h)),
                    ),
                    Corners::all(px(track_h * 0.5)),
                    linear_gradient(
                        90.0,
                        linear_color_stop(Hsla::white().opacity(0.0), 0.0),
                        linear_color_stop(Hsla::white().opacity(0.24), 0.5),
                    ),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));
            } else if idx > 0 {
                let fill_color = match idx {
                    1 => rgb_hex(0x7AB7B0),
                    2 => rgb_hex(0x7CC4FA),
                    _ => rgb_hex(0x93C5FD),
                };
                window.paint_quad(quad(
                    fill_bounds,
                    Corners::all(px(track_h * 0.5)),
                    fill_color.opacity(0.88),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));
            }

            // Step dots along the track
            for i in 0..steps {
                let dx = inner_x + inner_w * (i as f32 / (steps - 1) as f32);
                let dy = track_y + track_h * 0.5;
                let dot_c = if i <= idx {
                    Hsla::white().opacity(0.75)
                } else if is_dark {
                    Hsla::white().opacity(0.32)
                } else {
                    Hsla::black().opacity(0.30)
                };
                window.paint_quad(quad(
                    Bounds::new(point(px(dx - 2.0), px(dy - 2.0)), size(px(4.0), px(4.0))),
                    Corners::all(px(2.0)),
                    dot_c,
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));
            }

            // Opaque tactile thumb covering the track end cleanly
            let thumb_sz = 28.0_f32;
            let thumb_x = thumb_cx - thumb_sz * 0.5;
            let thumb_y = track_y + (track_h - thumb_sz) * 0.5;
            let thumb_bg = if is_dark {
                rgb_hex(0xEDEDEB)
            } else {
                Hsla::white()
            };
            window.paint_quad(quad(
                Bounds::new(point(px(thumb_x), px(thumb_y)), size(px(thumb_sz), px(thumb_sz))),
                Corners::all(px(thumb_sz * 0.5)),
                thumb_bg,
                Edges::all(px(1.0)),
                Hsla::black().opacity(0.24),
                BorderStyle::Solid,
            ));
        },
    )
    .w_full()
    .h(zpx(34.0))
    .into_any_element()
}

/// Animated chromatic spinning ring (Sailry's `Working` indicator in `frame_02.png`).
pub fn render_working_ring(phase: f32, size_px: f32) -> AnyElement {
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            let cx_p: f32 = f32::from(bounds.origin.x) + w * 0.5;
            let cy_p: f32 = f32::from(bounds.origin.y) + h * 0.5;
            let r = (w.min(h) * 0.5 - 1.5).max(2.0);
            let segs = 28;

            let mut bg = PathBuilder::stroke(px(1.8));
            for i in 0..=segs {
                let a = (i as f32 / segs as f32) * TAU;
                let p = point(px(cx_p + r * a.cos()), px(cy_p + r * a.sin()));
                if i == 0 {
                    bg.move_to(p);
                } else {
                    bg.line_to(p);
                }
            }
            if let Ok(path) = bg.build() {
                window.paint_path(path, Hsla::white().opacity(0.14));
            }

            let start_a = phase * 2.4;
            let mut arc = PathBuilder::stroke(px(2.0));
            for i in 0..=16 {
                let a = start_a + (i as f32 / 16.0) * (TAU * 0.62);
                let p = point(px(cx_p + r * a.cos()), px(cy_p + r * a.sin()));
                if i == 0 {
                    arc.move_to(p);
                } else {
                    arc.line_to(p);
                }
            }
            if let Ok(path) = arc.build() {
                window.paint_path(
                    path,
                    linear_gradient(
                        120.0,
                        linear_color_stop(rgb_hex(0x60A5FA), 0.0),
                        linear_color_stop(rgb_hex(0xF0C2AE), 1.0),
                    ),
                );
            }
        },
    )
    .w(zpx(size_px))
    .h(zpx(size_px))
    .flex_shrink_0()
    .into_any_element()
}

/// GPU-painted circular progress ring (for 16×16 Context Usage Ring & Todo/Plan Ring).
pub fn render_progress_ring(
    ratio: f32,
    size_px: f32,
    stroke_px: f32,
    fg: Hsla,
    track: Hsla,
) -> AnyElement {
    let clamped = ratio.clamp(0.0, 1.0);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            let cx_p: f32 = f32::from(bounds.origin.x) + w * 0.5;
            let cy_p: f32 = f32::from(bounds.origin.y) + h * 0.5;
            let radius = (w.min(h) * 0.5 - stroke_px * 0.75).max(2.0);
            let segs = 36;

            let mut bg = PathBuilder::stroke(px(stroke_px));
            for i in 0..=segs {
                let a = -FRAC_PI_2 + (i as f32 / segs as f32) * TAU;
                let p = point(px(cx_p + radius * a.cos()), px(cy_p + radius * a.sin()));
                if i == 0 {
                    bg.move_to(p);
                } else {
                    bg.line_to(p);
                }
            }
            if let Ok(path) = bg.build() {
                window.paint_path(path, track);
            }

            if clamped > 0.005 {
                let arc_segs = ((segs as f32 * clamped).ceil() as usize).clamp(2, segs);
                let mut arc = PathBuilder::stroke(px(stroke_px));
                for i in 0..=arc_segs {
                    let frac = (i as f32 / arc_segs as f32) * clamped;
                    let a = -FRAC_PI_2 + frac * TAU;
                    let p = point(px(cx_p + radius * a.cos()), px(cy_p + radius * a.sin()));
                    if i == 0 {
                        arc.move_to(p);
                    } else {
                        arc.line_to(p);
                    }
                }
                if let Ok(path) = arc.build() {
                    window.paint_path(path, fg);
                }
            }
        },
    )
    .w(zpx(size_px))
    .h(zpx(size_px))
    .flex_shrink_0()
    .into_any_element()
}

/// Escalating fiery effort color palette shared by Sailry's track & legacy TermEmu's `ThinkingSlider`.
pub fn thinking_effort_colors(level: &str) -> (Hsla, Hsla) {
    match level.to_ascii_lowercase().as_str() {
        "off" | "none" => (rgb_hex(0x7C8594), rgb_hex(0x7C8594).opacity(0.16)),
        "minimal" => (rgb_hex(0x6FA8C8), rgb_hex(0x6FA8C8).opacity(0.20)),
        "low" => (rgb_hex(0x818CF8), rgb_hex(0x818CF8).opacity(0.22)),
        "medium" => (rgb_hex(0x7CC4FA), rgb_hex(0x7CC4FA).opacity(0.22)),
        "high" => (rgb_hex(0xF59E0B), rgb_hex(0xF59E0B).opacity(0.24)),
        "xhigh" | "max" => (rgb_hex(0xF97316), rgb_hex(0xEF4444).opacity(0.28)),
        _ => (rgb_hex(0x8AC5BD), rgb_hex(0x8AC5BD).opacity(0.20)),
    }
}

/// Compact pill progress bar used inside the Subagent Worker Inspector.
pub fn render_mini_telemetry_bar(ratio: f32, is_dark: bool) -> AnyElement {
    let clamped = ratio.clamp(0.0, 1.0);
    let fill_pct = (clamped * 100.0).max(if clamped > 0.0 { 6.0 } else { 0.0 });
    let track = if is_dark {
        Hsla::white().opacity(0.10)
    } else {
        Hsla::black().opacity(0.10)
    };
    let bar_bg = if clamped >= 0.85 {
        linear_gradient(
            90.0,
            linear_color_stop(rgb_hex(0xF59E0B), 0.0),
            linear_color_stop(rgb_hex(0xEF4444), 1.0),
        )
    } else {
        linear_gradient(
            90.0,
            linear_color_stop(rgb_hex(0x60A5FA), 0.0),
            linear_color_stop(rgb_hex(0x8AC5BD), 1.0),
        )
    };

    div()
        .w(zpx(64.0))
        .h(zpx(4.0))
        .rounded_full()
        .bg(track)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui_kit::relative(fill_pct / 100.0))
                .rounded_full()
                .bg(bar_bg),
        )
        .into_any_element()
}

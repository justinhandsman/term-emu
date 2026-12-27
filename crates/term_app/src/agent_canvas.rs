use crate::theme::{ThemeTokens, mix_hsla, px as zpx, rgb_hex};
use gpui_kit::{
    AnyElement, BorderStyle, Bounds, ContentMask, Corners, Edges, Hsla, IntoElement, PathBuilder,
    Pixels, Styled, canvas, fill, linear_color_stop, linear_gradient, point, px,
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

/// Harmonious pixel-art palette derived directly from the active TermEmu color scheme
/// and accent preset (`ThemeTokens`), so pixelation, dot-matrix wordmark shimmer, and
/// streaming beam always match whichever of the 26 themes is active.
#[derive(Clone, Copy)]
struct PixelThemePalette {
    veil: Hsla,
    primary: Hsla,
    primary_deep: Hsla,
    secondary: Hsla,
    tertiary: Hsla,
    sparkle_warm: Hsla,
    sparkle_crest: Hsla,
    hill_far: Hsla,
    hill_near: Hsla,
    wordmark_base: Hsla,
}

impl PixelThemePalette {
    fn from_tokens(tokens: &ThemeTokens) -> Self {
        let is_dark = tokens.is_dark;
        let bg = tokens.term_bg;
        let accent = tokens.accent;
        let red = tokens.ansi_palette[1];
        let green = tokens.ansi_palette[2];
        let yellow = tokens.ansi_palette[3];
        let blue = tokens.ansi_palette[4];
        let magenta = tokens.ansi_palette[5];
        let cyan = tokens.ansi_palette[6];

        let primary = accent;
        let primary_deep = mix_hsla(accent, bg, if is_dark { 0.34 } else { 0.22 });
        let secondary = mix_hsla(cyan, accent, 0.32);
        let tertiary = mix_hsla(magenta, accent, 0.24);
        let sparkle_warm = mix_hsla(yellow, tokens.text, if is_dark { 0.24 } else { 0.06 });
        let sparkle_crest = mix_hsla(red, yellow, 0.55);
        let hill_far = mix_hsla(blue, bg, if is_dark { 0.40 } else { 0.22 });
        let hill_near = mix_hsla(green, bg, if is_dark { 0.44 } else { 0.24 });
        let wordmark_base = mix_hsla(tokens.text, tokens.text_muted, 0.22);

        Self {
            veil: bg,
            primary,
            primary_deep,
            secondary,
            tertiary,
            sparkle_warm,
            sparkle_crest,
            hill_far,
            hill_near,
            wordmark_base,
        }
    }
}

/// GPU-painted dot-matrix pixel wordmark (`TermEmu`) with a silky theme-matched
/// light shimmer gliding gently across the lit pixel grid.
pub fn render_dot_matrix_wordmark(
    word: &'static str,
    phase: f32,
    tokens: &ThemeTokens,
) -> AnyElement {
    let chars: Vec<char> = word.chars().collect();
    let total_cols = chars.len() * 6 - 1;
    let cell = 6.5_f32;
    let width = total_cols as f32 * cell;
    let height = 7.0 * cell;
    let pal = PixelThemePalette::from_tokens(tokens);

    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let dot_sz = 4.6_f32;

            // Sweeping horizontal specular shimmer (0..1 across the wordmark)
            let wave_u = (phase * 0.25).sin() * 0.5 + 0.5;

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

                        // Gentle left-to-right gradient opacity + animated theme-accent sheen
                        let dist = (u - wave_u).abs();
                        let glow = (1.0 - (dist / 0.28)).clamp(0.0, 1.0);
                        let edge_fade = 1.0 - (u - 0.5).abs() * 0.42;
                        let alpha = (0.48 * edge_fade + 0.48 * glow).clamp(0.24, 0.96);

                        let color = if glow > 0.35 {
                            if u < 0.52 {
                                pal.primary
                            } else {
                                pal.sparkle_warm
                            }
                        } else {
                            pal.wordmark_base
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

/// Translucent, 120Hz animated pixelated atmospheric background matched dynamically to the
/// active TermEmu color theme (`ThemeTokens`): Bayer-dithered luminous pixel waves, rolling
/// horizon bands, glimmering highlight pixels, and a quiet radial readability halo behind
/// the centered composer — painted softly over macOS Liquid Glass.
pub fn render_ambient_agent_backdrop(
    phase: f32,
    is_streaming: bool,
    tokens: &ThemeTokens,
    style: AgentBackdropStyle,
    is_hero: bool,
) -> AnyElement {
    // Classic 4×4 Bayer ordered-dithering threshold matrix (values in 0.0..1.0)
    const BAYER4: [[f32; 4]; 4] = [
        [0.0 / 16.0, 8.0 / 16.0, 2.0 / 16.0, 10.0 / 16.0],
        [12.0 / 16.0, 4.0 / 16.0, 14.0 / 16.0, 6.0 / 16.0],
        [3.0 / 16.0, 11.0 / 16.0, 1.0 / 16.0, 9.0 / 16.0],
        [15.0 / 16.0, 7.0 / 16.0, 13.0 / 16.0, 5.0 / 16.0],
    ];
    let is_dark = tokens.is_dark;
    let pal = PixelThemePalette::from_tokens(tokens);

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

            let alpha_scale = if is_dark { 1.0 } else { 0.72 };

            // Subtle theme-tinted frosted glass veil so desktop vibrancy breathes softly underneath
            window.paint_quad(fill(
                bounds,
                pal.veil.opacity(if is_dark { 0.24 } else { 0.30 }),
            ));

            if style != AgentBackdropStyle::MinimalGlass {
                // Soft vertical atmospheric glow wash matched to the active theme
                let wash_h = if is_hero {
                    (h * 0.62).clamp(220.0, 520.0)
                } else {
                    (h * 0.22).clamp(96.0, 180.0)
                };
                let hero_mult = if is_hero { 1.0 } else { 0.38 };
                let breath = (phase * 0.5).sin() * 0.018;

                window.paint_quad(fill(
                    Bounds::new(point(px(ox), px(oy)), size(px(w), px(wash_h))),
                    linear_gradient(
                        180.0,
                        linear_color_stop(
                            pal.primary_deep.opacity((0.24 + breath) * alpha_scale * hero_mult),
                            0.0,
                        ),
                        linear_color_stop(pal.primary_deep.opacity(0.0), 1.0),
                    ),
                ));
                window.paint_quad(fill(
                    Bounds::new(point(px(ox), px(oy)), size(px(w), px(wash_h * 0.55))),
                    linear_gradient(
                        180.0,
                        linear_color_stop(
                            pal.sparkle_crest.opacity((0.065 - breath * 0.35) * alpha_scale * hero_mult),
                            0.0,
                        ),
                        linear_color_stop(pal.sparkle_crest.opacity(0.0), 1.0),
                    ),
                ));

                // Full-bleed animated theme-matched pixelated background on the start page (and a quiet
                // top pixel whisper during active chat so the transcript stays razor-clear).
                let is_rich = style == AgentBackdropStyle::TealSkyGlow;
                let cell = if is_hero {
                    if is_rich { 18.0_f32 } else { 22.0_f32 }
                } else {
                    20.0_f32
                };
                let tile = if is_hero {
                    if is_rich { 13.5_f32 } else { 15.5_f32 }
                } else {
                    12.0_f32
                };
                let tile_radius = if is_rich { 2.4_f32 } else { 3.0_f32 };
                let inset = (cell - tile) * 0.5;

                let max_h = if is_hero { h } else { (h * 0.24).min(170.0) };
                let cols = ((w / cell).ceil() as usize).min(120);
                let rows = ((max_h / cell).ceil() as usize).min(76);
                let grid_w = cols as f32 * cell;
                let grid_h = rows as f32 * cell;
                let pad_x = (w - grid_w) * 0.5;
                let pad_y = if is_hero { (h - grid_h) * 0.5 } else { 4.0 };

                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for r in 0..rows {
                        let v = (r as f32 + 0.5) / rows.max(1) as f32;
                        let py = oy + pad_y + r as f32 * cell + inset;

                        // Active chat mode: gently fade pixels away beneath the slim header
                        let chat_fade = if is_hero {
                            1.0
                        } else {
                            (1.0 - v).powf(1.8) * 0.36
                        };
                        if chat_fade <= 0.02 {
                            continue;
                        }

                        for c in 0..cols {
                            let u = (c as f32 + 0.5) / cols.max(1) as f32;
                            let px_x = ox + pad_x + c as f32 * cell + inset;

                            // Deterministic per-cell hash in [0, 1) for organic twinkle
                            let h_raw = ((c as u32).wrapping_mul(374_761_393)
                                ^ (r as u32).wrapping_mul(668_265_263))
                            .wrapping_mul(1_274_126_177);
                            let cell_hash = ((h_raw ^ (h_raw >> 16)) & 0xFFFF) as f32 / 65535.0;

                            // Flowing multi-harmonic sky waves (all phase multipliers are multiples of 0.25
                            // so wraparound at TAU * 16 is mathematically seamless forever)
                            let w1 = (u * 5.2 + v * 2.4 - phase * 0.5).sin();
                            let w2 = (u * 3.4 - v * 4.5 + phase * 0.25 + w1 * 0.65).cos();
                            let ripple =
                                ((u - 0.5).hypot((v - 0.44) * 1.15) * 8.0 - phase * 0.75).sin();
                            let cloud_field =
                                ((w1 * 0.44 + w2 * 0.36 + ripple * 0.20) * 0.5 + 0.5)
                                    .clamp(0.0, 1.0);

                            // Rolling pixelated horizon waves in the lower third
                            let ridge_far = 0.67
                                + 0.055 * (u * 4.2 + phase * 0.25).sin()
                                + 0.030 * (u * 8.5 - phase * 0.5).cos();
                            let ridge_near = 0.78
                                + 0.045 * (u * 3.5 - phase * 0.25 + 1.4).sin()
                                + 0.025 * (u * 7.2 + phase * 0.5).cos();
                            let in_near_hill = is_hero && v >= ridge_near;
                            let in_far_hill = is_hero && !in_near_hill && v >= ridge_far;

                            // Quiet radial breathing room right behind the center wordmark & composer
                            let center_atten = if is_hero {
                                let dx = (u - 0.5) * 1.45;
                                let dy = (v - 0.47) * 2.15;
                                let d = (dx * dx + dy * dy).sqrt();
                                (0.34 + 0.66 * ((d - 0.16) / 0.46).clamp(0.0, 1.0)).clamp(0.34, 1.0)
                            } else {
                                1.0
                            };

                            // Ordered 4×4 Bayer dithering gives unmistakable tactile pixel-art bands
                            let bayer = BAYER4[r & 3][c & 3];
                            let twinkle =
                                ((cell_hash * TAU + phase * 1.0).sin() * 0.5 + 0.5).powf(2.0);

                            let (color, raw_alpha) = if in_near_hill {
                                let depth = ((v - ridge_near) / (1.0 - ridge_near).max(0.08))
                                    .clamp(0.0, 1.0);
                                let density = (0.38 + depth * 0.52 + cloud_field * 0.22).clamp(0.0, 1.0);
                                if density < bayer * 0.72 {
                                    continue;
                                }
                                let col = if (v - ridge_near) < 0.045 && twinkle > 0.45 {
                                    pal.primary
                                } else if cloud_field > 0.64 {
                                    pal.primary_deep
                                } else {
                                    pal.hill_near
                                };
                                (col, (0.15 + depth * 0.24 + twinkle * 0.06) * if is_rich { 1.0 } else { 0.7 })
                            } else if in_far_hill {
                                let depth = ((v - ridge_far) / (ridge_near - ridge_far).max(0.08))
                                    .clamp(0.0, 1.0);
                                let density = (0.32 + depth * 0.48 + cloud_field * 0.20).clamp(0.0, 1.0);
                                if density < bayer * 0.80 {
                                    continue;
                                }
                                let col = if (v - ridge_far) < 0.035 && cloud_field > 0.52 {
                                    pal.secondary
                                } else {
                                    pal.hill_far
                                };
                                (col, (0.13 + depth * 0.20 + twinkle * 0.05) * if is_rich { 1.0 } else { 0.7 })
                            } else {
                                // Animated sky & drifting cloud pixel field
                                let sky_boost = (1.0 - v * 0.45).clamp(0.4, 1.0);
                                let density = (cloud_field * 0.86 + twinkle * 0.22) * sky_boost;
                                let threshold = if is_rich {
                                    0.22 + bayer * 0.54
                                } else {
                                    0.34 + bayer * 0.54
                                };
                                if density < threshold {
                                    // Faint structural mosaic pixel in rich mode for crisp pixel-grid depth
                                    if is_rich && is_hero && ((r + c) & 1 == 0) && cloud_field > 0.24 {
                                        let base_a = 0.036 * center_atten * alpha_scale;
                                        window.paint_quad(quad(
                                            Bounds::new(
                                                point(px(px_x), px(py)),
                                                size(px(tile), px(tile)),
                                            ),
                                            Corners::all(px(tile_radius)),
                                            pal.primary.opacity(base_a),
                                            Edges::default(),
                                            Hsla::transparent_black(),
                                            BorderStyle::Solid,
                                        ));
                                    }
                                    continue;
                                }
                                let excess = ((density - threshold) / (1.0 - threshold).max(0.1))
                                    .clamp(0.0, 1.0);
                                let hue_wave =
                                    (u * 3.0 - v * 2.2 + phase * 0.25).sin() * 0.5 + 0.5;
                                let col = if is_rich && twinkle > 0.86 && cloud_field > 0.56 {
                                    // Warm glowing pixel sparkles drifting across wave crests
                                    if cell_hash > 0.52 {
                                        pal.sparkle_crest
                                    } else {
                                        pal.sparkle_warm
                                    }
                                } else if hue_wave > 0.72 && v < 0.56 {
                                    pal.sparkle_crest
                                } else if hue_wave < 0.24 && v < 0.52 {
                                    pal.tertiary
                                } else if cloud_field > 0.62 {
                                    pal.primary
                                } else if u > 0.48 {
                                    pal.secondary
                                } else {
                                    pal.primary_deep
                                };
                                let a = (0.07 + excess * 0.24 + twinkle * 0.075)
                                    * if is_rich { 1.0 } else { 0.68 };
                                (col, a)
                            };

                            let final_alpha =
                                (raw_alpha * 1.18 * center_atten * chat_fade * alpha_scale)
                                    .clamp(0.0, 0.52);
                            if final_alpha <= 0.008 {
                                continue;
                            }

                            window.paint_quad(quad(
                                Bounds::new(point(px(px_x), px(py)), size(px(tile), px(tile))),
                                Corners::all(px(tile_radius)),
                                color.opacity(final_alpha),
                                Edges::default(),
                                Hsla::transparent_black(),
                                BorderStyle::Solid,
                            ));
                        }
                    }
                });
            }

            // Continuous left-to-right theme-matched streaming shimmer beam (never reverses)
            if is_streaming {
                paint_streaming_shimmer_beam(bounds, phase, pal, 2.0, false, window);
            }
        },
    )
    .size_full()
    .into_any_element()
}

/// Paints a continuous unidirectional left-to-right theme-matched loading shimmer beam
/// along the top edge of `bounds` (matching the top pane panel streaming beam).
fn paint_streaming_shimmer_beam(
    bounds: Bounds<Pixels>,
    phase: f32,
    pal: PixelThemePalette,
    thickness_px: f32,
    reduce_motion: bool,
    window: &mut gpui_kit::Window,
) {
    let w: f32 = bounds.size.width.into();
    if w < 8.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        if reduce_motion {
            let half_w = w * 0.5;
            let peak = pal.primary.opacity(0.62);
            window.paint_quad(fill(
                Bounds::new(point(px(ox), px(oy)), size(px(half_w), px(thickness_px))),
                linear_gradient(
                    90.0,
                    linear_color_stop(pal.secondary.opacity(0.14), 0.0),
                    linear_color_stop(peak, 1.0),
                ),
            ));
            window.paint_quad(fill(
                Bounds::new(
                    point(px(ox + half_w), px(oy)),
                    size(px(half_w), px(thickness_px)),
                ),
                linear_gradient(
                    90.0,
                    linear_color_stop(peak, 0.0),
                    linear_color_stop(pal.sparkle_warm.opacity(0.14), 1.0),
                ),
            ));
            return;
        }

        let pulse_w = (w * 0.34).clamp(100.0, 380.0);
        let half_w = pulse_w * 0.5;
        let t = (phase * (32.0 / (TAU * 16.0))).rem_euclid(1.0);
        let start_x = ox - pulse_w + t * (w + pulse_w);
        let peak = pal.primary.opacity(0.78);

        // Left half: transparent secondary -> active theme accent center peak
        window.paint_quad(fill(
            Bounds::new(
                point(px(start_x), px(oy)),
                size(px(half_w), px(thickness_px)),
            ),
            linear_gradient(
                90.0,
                linear_color_stop(pal.secondary.opacity(0.0), 0.0),
                linear_color_stop(peak, 1.0),
            ),
        ));
        // Right half: active theme accent peak -> transparent warm tail
        window.paint_quad(fill(
            Bounds::new(
                point(px(start_x + half_w), px(oy)),
                size(px(half_w), px(thickness_px)),
            ),
            linear_gradient(
                90.0,
                linear_color_stop(peak, 0.0),
                linear_color_stop(pal.sparkle_warm.opacity(0.0), 1.0),
            ),
        ));
    });
}

/// Reusable top-edge left-to-right loading shimmer bar (e.g. along the top of the chat bar
/// while the agent is working, matching the top pane panel beam).
pub fn render_streaming_shimmer_bar(
    phase: f32,
    tokens: &ThemeTokens,
    height_px: f32,
    reduce_motion: bool,
) -> AnyElement {
    let pal = PixelThemePalette::from_tokens(tokens);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            paint_streaming_shimmer_beam(bounds, phase, pal, height_px, reduce_motion, window);
        },
    )
    .w_full()
    .h(zpx(height_px))
    .into_any_element()
}

/// Maps pointer X inside a thinking effort slider container to normalized `[0.0, 1.0]`
/// matching the exact inner rail padding painted by [`render_sailry_effort_track`].
pub fn effort_slider_ratio_from_x(pos_x: f32, origin_x: f32, width: f32) -> f32 {
    let inner_inset = 18.0_f32;
    let inner_x = origin_x + inner_inset;
    let inner_w = (width - inner_inset * 2.0).max(1.0);
    ((pos_x - inner_x) / inner_w).clamp(0.0, 1.0)
}

/// Converts a normalized `[0.0, 1.0]` slider ratio into the nearest discrete effort step index.
pub fn effort_index_for_ratio(ratio: f32, total_steps: usize) -> usize {
    if total_steps <= 1 {
        return 0;
    }
    ((ratio.clamp(0.0, 1.0)) * (total_steps - 1) as f32).round() as usize
}

/// Smoothly interpolates the effort slider's gradient pair and accent hue across `[0.0, 1.0]`
/// so the track color morphs seamlessly as the thumb glides between notches instead of snapping.
fn continuous_effort_palette(frac: f32) -> (Hsla, Hsla, Hsla) {
    // 6-stop ramp: off(slate) -> minimal(sky) -> low(indigo) -> medium(violet) -> high(amber) -> xhigh(ember)
    const STOPS: &[(f32, u32, u32, u32)] = &[
        (0.00, 0x64748B, 0x94A3B8, 0x94A3B8),
        (0.20, 0x3B82F6, 0x60A5FA, 0x60A5FA),
        (0.40, 0x4F46E5, 0x818CF8, 0x818CF8),
        (0.60, 0x7C3AED, 0xA855F7, 0xA855F7),
        (0.80, 0xD97706, 0xF59E0B, 0xF59E0B),
        (1.00, 0xEA580C, 0xF59E0B, 0xFB923C),
    ];
    let t = frac.clamp(0.0, 1.0);
    for pair in STOPS.windows(2) {
        let (t0, a0, b0, f0) = pair[0];
        let (t1, a1, b1, f1) = pair[1];
        if t <= t1 {
            let u = ((t - t0) / (t1 - t0).max(0.0001)).clamp(0.0, 1.0);
            let s = u * u * (3.0 - 2.0 * u);
            return (
                mix_hsla(rgb_hex(a0), rgb_hex(a1), s),
                mix_hsla(rgb_hex(b0), rgb_hex(b1), s),
                mix_hsla(rgb_hex(f0), rgb_hex(f1), s),
            );
        }
    }
    (rgb_hex(0xEA580C), rgb_hex(0xF59E0B), rgb_hex(0xFB923C))
}

/// Sailry `composer/track.go` × original TermEmu fiery Thinking Effort Slider track!
/// Supports 120Hz critically-damped glide on click, 1:1 tracking while dragging,
/// continuously interpolated effort hues (slate → sky → indigo → violet → amber → ember),
/// clipped unidirectional left-to-right specular sheen on max effort, and a tactile thumb.
pub fn render_sailry_effort_track(
    _step_idx: usize,
    total_steps: usize,
    visual_ratio: f32,
    is_dragging: bool,
    _level_name: &str,
    phase: f32,
    is_dark: bool,
) -> AnyElement {
    let steps = total_steps.max(2);
    let frac = visual_ratio.clamp(0.0, 1.0);
    let (c0, c1, accent_hue) = continuous_effort_palette(frac);
    let fill_alpha = (frac / 0.09).clamp(0.0, 1.0);
    let ember_intensity = ((frac - 0.80) / 0.20).clamp(0.0, 1.0);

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

            // Base rounded track with smoothly-blended active border
            let track_bg = if is_dark {
                Hsla::white().opacity(0.075)
            } else {
                Hsla::black().opacity(0.075)
            };
            let idle_border = if is_dark {
                Hsla::white().opacity(0.10)
            } else {
                Hsla::black().opacity(0.12)
            };
            let track_border = mix_hsla(
                idle_border,
                accent_hue.opacity(0.42 + ember_intensity * 0.22),
                fill_alpha,
            );
            let track_bounds =
                Bounds::new(point(px(track_x), px(track_y)), size(px(track_w), px(track_h)));
            window.paint_quad(quad(
                track_bounds,
                Corners::all(px(track_h * 0.5)),
                track_bg,
                Edges::all(px(1.0)),
                track_border,
                BorderStyle::Solid,
            ));

            // Continuously-tinted glow bar up to thumb center (dissolves cleanly to 0 at "off")
            if fill_alpha > 0.005 {
                let fill_w = (thumb_cx - track_x + track_h * 0.45).clamp(track_h * 0.5, track_w);
                let fill_bounds = Bounds::new(
                    point(px(track_x), px(track_y)),
                    size(px(fill_w), px(track_h)),
                );

                // Soft ambient colored bloom around the active fill
                let bloom_a = (0.14 + ember_intensity * 0.12) * fill_alpha;
                window.paint_quad(quad(
                    Bounds::new(
                        point(px(track_x - 2.0), px(track_y - 2.5)),
                        size(px(fill_w + 4.0), px(track_h + 5.0)),
                    ),
                    Corners::all(px((track_h + 5.0) * 0.5)),
                    linear_gradient(
                        90.0,
                        linear_color_stop(c0.opacity(bloom_a * 0.7), 0.0),
                        linear_color_stop(c1.opacity(bloom_a), 1.0),
                    ),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));

                let bar_a = (0.94 * fill_alpha).clamp(0.0, 1.0);
                window.paint_quad(quad(
                    fill_bounds,
                    Corners::all(px(track_h * 0.5)),
                    linear_gradient(
                        90.0,
                        linear_color_stop(c0.opacity(bar_a), 0.0),
                        linear_color_stop(c1.opacity(bar_a), 1.0),
                    ),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));

                // Soft glass top highlight rim
                let gloss_color = mix_hsla(
                    Hsla::white(),
                    rgb_hex(0xFEF08A),
                    ember_intensity,
                );
                window.paint_quad(quad(
                    Bounds::new(
                        point(px(track_x + 3.0), px(track_y + 1.5)),
                        size(px((fill_w - 6.0).max(4.0)), px(6.5)),
                    ),
                    Corners::all(px(3.25)),
                    gloss_color.opacity((0.18 + ember_intensity * 0.12) * fill_alpha),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));

                // Unidirectional left-to-right feathered specular sweep across active effort
                if fill_alpha > 0.15 && phase > 0.0 {
                    let speed = 0.24 + ember_intensity * 0.16;
                    let cycle = (phase * speed).rem_euclid(1.75);
                    if cycle <= 1.0 {
                        // Smooth ease-in-out sweep position with soft fade-in/out at ends
                        let eased = cycle * cycle * (3.0 - 2.0 * cycle);
                        let end_fade = (cycle / 0.18).min((1.0 - cycle) / 0.18).clamp(0.0, 1.0);
                        let sheen_w = (fill_w * 0.42).clamp(32.0, 104.0);
                        let half_w = sheen_w * 0.5;
                        let sheen_x = track_x - sheen_w + eased * (fill_w + sheen_w);
                        let peak_a = (0.14 + ember_intensity * 0.16) * fill_alpha * end_fade;
                        let sheen_tint = mix_hsla(Hsla::white(), rgb_hex(0xFEF3C7), ember_intensity * 0.5);
                        window.with_content_mask(
                            Some(gpui_kit::ContentMask {
                                bounds: fill_bounds,
                            }),
                            |window| {
                                // Left half: transparent -> peak
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(px(sheen_x), px(track_y)),
                                        size(px(half_w), px(track_h)),
                                    ),
                                    Corners::default(),
                                    linear_gradient(
                                        90.0,
                                        linear_color_stop(sheen_tint.opacity(0.0), 0.0),
                                        linear_color_stop(sheen_tint.opacity(peak_a), 1.0),
                                    ),
                                    Edges::default(),
                                    Hsla::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                                // Right half: peak -> transparent (zero hard edge!)
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(px(sheen_x + half_w), px(track_y)),
                                        size(px(half_w), px(track_h)),
                                    ),
                                    Corners::default(),
                                    linear_gradient(
                                        90.0,
                                        linear_color_stop(sheen_tint.opacity(peak_a), 0.0),
                                        linear_color_stop(sheen_tint.opacity(0.0), 1.0),
                                    ),
                                    Edges::default(),
                                    Hsla::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            },
                        );
                    }
                }
            }

            // Discrete notch ticks along the track
            for i in 0..steps {
                let dx = inner_x + inner_w * (i as f32 / (steps - 1) as f32);
                let dy = track_y + track_h * 0.5;
                let filled = dx <= thumb_cx + 1.0 && fill_alpha > 0.35;
                let dot_c = if filled {
                    Hsla::white().opacity(0.76)
                } else if is_dark {
                    Hsla::white().opacity(0.30)
                } else {
                    Hsla::black().opacity(0.26)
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

            // Soft color halo behind the thumb while dragging
            if is_dragging {
                let halo_sz = 33.0_f32;
                window.paint_quad(quad(
                    Bounds::new(
                        point(px(thumb_cx - halo_sz * 0.5), px(track_y + (track_h - halo_sz) * 0.5)),
                        size(px(halo_sz), px(halo_sz)),
                    ),
                    Corners::all(px(halo_sz * 0.5)),
                    accent_hue.opacity(0.22),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));
            }

            // Tactile floating thumb centered cleanly on `thumb_cx`
            let thumb_sz = if is_dragging { 28.0_f32 } else { 26.0_f32 };
            let thumb_x = thumb_cx - thumb_sz * 0.5;
            let thumb_y = track_y + (track_h - thumb_sz) * 0.5;
            let thumb_bg = if is_dark {
                rgb_hex(0xF4F4F2)
            } else {
                Hsla::white()
            };
            let thumb_border = if is_dragging {
                accent_hue.opacity(0.85)
            } else {
                Hsla::black().opacity(0.24)
            };
            window.paint_quad(quad(
                Bounds::new(point(px(thumb_x), px(thumb_y)), size(px(thumb_sz), px(thumb_sz))),
                Corners::all(px(thumb_sz * 0.5)),
                thumb_bg,
                Edges::all(px(if is_dragging { 1.5 } else { 1.0 })),
                thumb_border,
                BorderStyle::Solid,
            ));
            // Inner center dot matching the smoothly interpolated effort hue
            let dot_sz = 6.0_f32;
            window.paint_quad(quad(
                Bounds::new(
                    point(px(thumb_cx - dot_sz * 0.5), px(track_y + track_h * 0.5 - dot_sz * 0.5)),
                    size(px(dot_sz), px(dot_sz)),
                ),
                Corners::all(px(dot_sz * 0.5)),
                accent_hue.opacity(0.42 + 0.50 * fill_alpha),
                Edges::default(),
                Hsla::transparent_black(),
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
        "off" | "none" => (rgb_hex(0x94A3B8), rgb_hex(0x94A3B8).opacity(0.16)),
        "minimal" => (rgb_hex(0x60A5FA), rgb_hex(0x60A5FA).opacity(0.20)),
        "low" => (rgb_hex(0x818CF8), rgb_hex(0x818CF8).opacity(0.22)),
        "medium" => (rgb_hex(0xC084FC), rgb_hex(0xA855F7).opacity(0.22)),
        "high" => (rgb_hex(0xFBBF24), rgb_hex(0xF59E0B).opacity(0.24)),
        "xhigh" | "max" => (rgb_hex(0xFB923C), rgb_hex(0xEA580C).opacity(0.28)),
        _ => (rgb_hex(0x8AC5BD), rgb_hex(0x8AC5BD).opacity(0.20)),
    }
}

/// GPU-painted animated hairline progress bar for Task / Subagent cards and the Worker Inspector.
/// - While running with indeterminate progress: feathered comet glides smoothly left-to-right.
/// - While running with a known `ratio`: filled accent bar with soft leading specular pulse.
/// - When completed/failed: clean solid subtle status fill.
pub fn render_task_card_progress_bar(
    phase: f32,
    ratio: Option<f32>,
    color: Hsla,
    is_running: bool,
    is_dark: bool,
    reduce_motion: bool,
) -> AnyElement {
    let clamped_ratio = ratio.map(|r| r.clamp(0.04, 1.0));
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if w <= 2.0 || h <= 0.5 {
                return;
            }
            let x0: f32 = bounds.origin.x.into();
            let y0: f32 = bounds.origin.y.into();
            let rad = (h * 0.5).max(1.0);

            // Subtle track
            let track_col = if is_dark {
                Hsla::white().opacity(0.08)
            } else {
                Hsla::black().opacity(0.08)
            };
            window.paint_quad(gpui_kit::fill(bounds, track_col).corner_radii(px(rad)));

            if !is_running {
                let fill_w = clamped_ratio.map(|r| w * r).unwrap_or(w);
                let fill_bounds = Bounds {
                    origin: point(px(x0), px(y0)),
                    size: gpui_kit::size(px(fill_w.max(2.0)), px(h)),
                };
                window.paint_quad(
                    gpui_kit::fill(fill_bounds, color.opacity(0.76)).corner_radii(px(rad)),
                );
                return;
            }

            if let Some(r) = clamped_ratio {
                let fill_w = (w * r).max(4.0);
                let fill_bounds = Bounds {
                    origin: point(px(x0), px(y0)),
                    size: gpui_kit::size(px(fill_w), px(h)),
                };
                window.paint_quad(
                    gpui_kit::fill(fill_bounds, color.opacity(0.84)).corner_radii(px(rad)),
                );
                if !reduce_motion && fill_w > 12.0 {
                    let sweep_t = (phase * 0.48).rem_euclid(1.0);
                    let comet_w = (fill_w * 0.36).clamp(12.0, 56.0);
                    let cx_pos = x0 + sweep_t * (fill_w + comet_w) - comet_w * 0.5;
                    let slices = 10usize;
                    let slice_w = comet_w / slices as f32;
                    for i in 0..slices {
                        let sx = cx_pos - comet_w * 0.5 + i as f32 * slice_w;
                        let sx_clamped = sx.max(x0);
                        let ex_clamped = (sx + slice_w + 0.5).min(x0 + fill_w);
                        if ex_clamped <= sx_clamped {
                            continue;
                        }
                        let u = (i as f32 + 0.5) / slices as f32;
                        let env = (u * std::f32::consts::PI).sin().powi(2);
                        let glow = Bounds {
                            origin: point(px(sx_clamped), px(y0)),
                            size: gpui_kit::size(px(ex_clamped - sx_clamped), px(h)),
                        };
                        window.paint_quad(gpui_kit::fill(
                            glow,
                            Hsla::white().opacity(0.45 * env),
                        ));
                    }
                }
            } else {
                // Indeterminate feathered comet sweep
                let sweep_t = if reduce_motion {
                    0.5
                } else {
                    (phase * 0.38).rem_euclid(1.0)
                };
                let comet_w = (w * 0.42).clamp(28.0, 120.0);
                let travel = w + comet_w;
                let center_x = x0 - comet_w * 0.5 + sweep_t * travel;
                let slices = 16usize;
                let slice_w = comet_w / slices as f32;
                for i in 0..slices {
                    let sx = center_x - comet_w * 0.5 + i as f32 * slice_w;
                    let sx_clamped = sx.max(x0);
                    let ex_clamped = (sx + slice_w + 0.5).min(x0 + w);
                    if ex_clamped <= sx_clamped {
                        continue;
                    }
                    let u = (i as f32 + 0.5) / slices as f32;
                    let env = (u * std::f32::consts::PI).sin().powi(2);
                    let seg = Bounds {
                        origin: point(px(sx_clamped), px(y0)),
                        size: gpui_kit::size(px(ex_clamped - sx_clamped), px(h)),
                    };
                    window.paint_quad(gpui_kit::fill(seg, color.opacity(0.92 * env)));
                }
            }
        },
    )
    .w_full()
    .h(zpx(2.5))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_slider_maps_pointer_x_and_indices_cleanly() {
        // Track starts at x=100, width=400 => inner rail runs from 118..482 (span=364).
        assert_eq!(effort_slider_ratio_from_x(100.0, 100.0, 400.0), 0.0);
        assert_eq!(effort_slider_ratio_from_x(118.0, 100.0, 400.0), 0.0);
        assert!((effort_slider_ratio_from_x(300.0, 100.0, 400.0) - 0.5).abs() < 1e-4);
        assert_eq!(effort_slider_ratio_from_x(482.0, 100.0, 400.0), 1.0);
        assert_eq!(effort_slider_ratio_from_x(600.0, 100.0, 400.0), 1.0);

        assert_eq!(effort_index_for_ratio(0.0, 5), 0);
        assert_eq!(effort_index_for_ratio(0.24, 5), 1);
        assert_eq!(effort_index_for_ratio(0.5, 5), 2);
        assert_eq!(effort_index_for_ratio(0.75, 5), 3);
        assert_eq!(effort_index_for_ratio(1.0, 5), 4);
    }
}

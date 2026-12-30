use crate::theme::{ThemeTokens, mix_hsla, px as zpx};
use gpui_kit::{
    AnyElement, BorderStyle, Bounds, ContentMask, Corners, Edges, HighlightStyle, Hsla,
    Image as GpuiImage, ImageFormat, IntoElement, ObjectFit, ParentElement, PathBuilder, Pixels,
    Rgba, SharedString, Styled, StyledImage as _, StyledText, canvas, div, fill, img,
    linear_color_stop, linear_gradient, point, px, quad, size,
};
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex};
use term_core::{AgentBackdropStyle, AgentToolStatus};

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
    wordmark_base: Hsla,
    blue: Hsla,
    green: Hsla,
    red: Hsla,
    cyan: Hsla,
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
        let wordmark_base = mix_hsla(tokens.text, tokens.text_muted, 0.22);

        Self {
            veil: bg,
            primary,
            primary_deep,
            secondary,
            tertiary,
            sparkle_warm,
            sparkle_crest,
            wordmark_base,
            blue,
            green,
            red,
            cyan,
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

// ── Procedural Grainy Mesh Gradient Textures (Riot & Under Glow) ──────────────

#[inline]
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn hsla_to_linear(c: Hsla) -> [f32; 3] {
    let rgba: Rgba = c.into();
    [
        srgb_to_linear(rgba.r.clamp(0.0, 1.0)),
        srgb_to_linear(rgba.g.clamp(0.0, 1.0)),
        srgb_to_linear(rgba.b.clamp(0.0, 1.0)),
    ]
}

#[inline]
fn quantize_rgb_u32(c: Hsla) -> u32 {
    let rgba: Rgba = c.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 16) | (g << 8) | b
}

#[derive(Clone, Copy)]
struct ThemeMeshLinear {
    is_dark: bool,
    bg: [f32; 3],
    rail: [f32; 3],
    text: [f32; 3],
    accent: [f32; 3],
    cursor: [f32; 3],
    selection: [f32; 3],
    red: [f32; 3],
    green: [f32; 3],
    yellow: [f32; 3],
    blue: [f32; 3],
    magenta: [f32; 3],
    cyan: [f32; 3],
}

impl ThemeMeshLinear {
    fn from_tokens(tokens: &ThemeTokens) -> Self {
        Self {
            is_dark: tokens.is_dark,
            bg: hsla_to_linear(tokens.term_bg),
            rail: hsla_to_linear(tokens.rail_bg),
            text: hsla_to_linear(tokens.text),
            accent: hsla_to_linear(tokens.accent),
            cursor: hsla_to_linear(tokens.cursor_color),
            selection: hsla_to_linear(tokens.selection_bg),
            red: hsla_to_linear(tokens.ansi_palette[1]),
            green: hsla_to_linear(tokens.ansi_palette[2]),
            yellow: hsla_to_linear(tokens.ansi_palette[3]),
            blue: hsla_to_linear(tokens.ansi_palette[4]),
            magenta: hsla_to_linear(tokens.ansi_palette[5]),
            cyan: hsla_to_linear(tokens.ansi_palette[6]),
        }
    }
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Generates a triangular-distribution film-grain sample in `[-1.0, 1.0]`.
#[inline]
fn film_grain_tri(x: u32, y: u32, salt: u32) -> f32 {
    let h1 = hash_u32(x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ salt);
    let h2 = hash_u32(h1 ^ 0x9e37_79b9);
    let u1 = (h1 & 0xFFFF) as f32 / 65535.0;
    let u2 = (h2 & 0xFFFF) as f32 / 65535.0;
    u1 + u2 - 1.0
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1 = 1_u32;
    let mut s2 = 0_u32;
    for chunk in bytes.chunks(5552) {
        for &b in chunk {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= MOD;
        s2 %= MOD;
    }
    (s2 << 16) | s1
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encodes an RGB buffer into a valid uncompressed (stored-DEFLATE) PNG with zero extra crates.
fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let stride = (width as usize) * 3;
    let mut raw = Vec::with_capacity((height as usize) * (1 + stride));
    for y in 0..height as usize {
        raw.push(0); // Filter type 0 (None)
        raw.extend_from_slice(&rgb[y * stride..(y + 1) * stride]);
    }

    let num_blocks = raw.len().div_ceil(65535).max(1);
    let mut zlib = Vec::with_capacity(2 + raw.len() + num_blocks * 5 + 4);
    zlib.push(0x78); // CMF: deflate, 32K window
    zlib.push(0x01); // FLG: no dict, check bits valid (0x7801 % 31 == 0)
    let mut offset = 0;
    while offset < raw.len() {
        let len = (raw.len() - offset).min(65535);
        let is_last = offset + len == raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len16 = len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(64 + zlib.len());
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit depth
    ihdr[9] = 2; // RGB
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Evaluates the **Match Theme** atmospheric mesh gradient built strictly from the active
/// color scheme's real surface (`bg`, `rail`), signature `accent`, and curated companion
/// tones (`cursor`, `selection`), with zero unrelated rainbow ANSI injection.
fn sample_theme_match_rgb_linear(u: f32, v: f32, p: &ThemeMeshLinear) -> [f32; 3] {
    let companion = mix3(p.selection, p.cursor, 0.45);
    let base_surface = mix3(p.bg, p.rail, 0.50);

    let (accent_soft, accent_glow, companion_wash, crest_bloom) = if p.is_dark {
        (
            mix3(p.bg, p.accent, 0.28),
            mix3(p.bg, p.accent, 0.56),
            mix3(p.bg, companion, 0.34),
            mix3(mix3(p.accent, p.cursor, 0.42), p.text, 0.14),
        )
    } else {
        (
            mix3(p.bg, p.accent, 0.14),
            mix3(p.bg, p.accent, 0.28),
            mix3(p.bg, companion, 0.18),
            mix3(p.bg, mix3(p.accent, p.cursor, 0.38), 0.24),
        )
    };

    // 1. Calm diagonal foundation anchored to the selected theme's background & rail tone
    let diag = smoothstep(0.0, 1.0, u * 0.55 + v * 0.45);
    let mut col = mix3(
        mix3(base_surface, accent_soft, 0.52),
        mix3(p.bg, companion_wash, 0.48),
        diag,
    );

    // 2. Sweeping upper-left signature accent aurora lobe
    let top_lobe = (-(u - 0.16).powi(2) / 0.20 - (v - 0.12).powi(2) / 0.14).exp();
    col = mix3(col, accent_glow, top_lobe * if p.is_dark { 0.72 } else { 0.58 });

    // 3. Soft diagonal companion wave billowing across the lower-middle canvas
    let wave_curve = 0.56 - 0.14 * smoothstep(0.05, 0.95, u) + 0.045 * (u * 3.1 - 0.6).sin();
    let wave_mask = smoothstep(-0.24, 0.22, v - wave_curve);
    col = mix3(
        col,
        mix3(companion_wash, accent_soft, smoothstep(0.15, 0.90, u) * 0.45),
        wave_mask * if p.is_dark { 0.66 } else { 0.54 },
    );

    // 4. Subtle luminous theme ridge kissing the diagonal wave crest
    let ridge = (-((v - wave_curve) / 0.13).powi(2)).exp()
        * (0.35 + 0.65 * smoothstep(0.08, 0.85, u));
    col = mix3(col, crest_bloom, ridge * if p.is_dark { 0.32 } else { 0.24 });

    // 5. Lower-right accent counter-glow behind the composer dock
    let bottom_lobe = (-(u - 0.84).powi(2) / 0.24 - (v - 0.88).powi(2) / 0.16).exp();
    col = mix3(col, accent_soft, bottom_lobe * if p.is_dark { 0.62 } else { 0.48 });

    // 6. Gentle edge anchor back toward the theme's base background so pane seams dissolve
    let edge_v = ((u - 0.5).abs() * 2.0).powi(2) * 0.10 + ((v - 0.5).abs() * 2.0).powi(2) * 0.12;
    col = mix3(col, p.bg, edge_v.clamp(0.0, 0.24));

    col
}

/// Evaluates the **Riot** sculptural grainy mesh gradient colored dynamically from the active
/// TermEmu theme (`ThemeMeshLinear`) at normalized viewport coordinates `(u, v) ∈ [0, 1]²`.
fn sample_riot_rgb_linear(u: f32, v: f32, p: &ThemeMeshLinear) -> [f32; 3] {
    let void = if p.is_dark {
        mix3(p.bg, p.blue, 0.10)
    } else {
        mix3(p.bg, p.accent, 0.14)
    };
    let upper_a = mix3(p.blue, p.accent, 0.36);
    let upper_b = mix3(p.magenta, p.bg, if p.is_dark { 0.24 } else { 0.14 });
    let top_glint_col = mix3(p.cyan, p.accent, 0.42);
    let lower_a = mix3(p.accent, p.red, 0.32);
    let lower_b = mix3(p.red, p.magenta, 0.28);
    let ridge_bloom = mix3(p.magenta, p.text, if p.is_dark { 0.22 } else { 0.10 });
    let solar = mix3(p.yellow, p.accent, 0.28);
    let flank_whisper = mix3(p.cyan, p.green, 0.45);

    // 1. Upper expanse tinted in theme cool/accent tones with a luminous top-left glint
    let mut col = mix3(upper_a, upper_b, smoothstep(0.0, 0.44, v * 0.78 + u * 0.30));
    let top_glint = (-(u - 0.12).powi(2) / 0.12 - (v + 0.04).powi(2) / 0.028).exp();
    col = mix3(col, top_glint_col, top_glint * 0.68);

    // 2. Sweeping lower theme-accent wave billowing up organically
    let fire_curve = 0.37 + 0.075 * (u * 2.9 - 0.95).sin() + 0.095 * smoothstep(0.18, 0.98, u);
    let fire_mask = smoothstep(-0.18, 0.14, v - fire_curve);
    let lower_wave = mix3(
        lower_a,
        lower_b,
        smoothstep(0.44, 0.86, v) * 0.78 + smoothstep(0.20, 0.85, u) * 0.22,
    );
    col = mix3(col, lower_wave, fire_mask);

    // 3. Soft iridescent theme ridge kissing the upper wave crest and bottom edge
    let rim_band = (-((v - (fire_curve + 0.01)) / 0.115).powi(2)).exp()
        * (0.35 + 0.65 * (1.0 - smoothstep(0.55, 0.98, u)));
    col = mix3(col, ridge_bloom, rim_band * 0.50);
    let bottom_bloom = (-(u - 0.24).powi(2) / 0.24 - (v - 1.02).powi(2) / 0.045).exp();
    col = mix3(col, ridge_bloom, bottom_bloom * 0.52);

    // 4. Luminous warm crest sweeping along the left-middle wave lobe
    let du_y = (u - 0.10) * 1.15;
    let dv_y = (v - 0.56) * 1.45 - (u - 0.10) * 0.32;
    let solar_lobe = (-(du_y * du_y / 0.068 + dv_y * dv_y / 0.062)).exp();
    col = mix3(col, solar, solar_lobe * 0.86);

    let flank_lobe = (-(u + 0.02).powi(2) / 0.010 - (v - 0.53).powi(2) / 0.024).exp();
    col = mix3(col, flank_whisper, flank_lobe * 0.46);

    // 5. Sculptural organic deep theme fold curving from upper-center toward the right edge
    let s_curve = smoothstep(0.16, 0.96, u);
    let trough_v = 0.26 + 0.19 * s_curve * s_curve + 0.038 * (u * 3.2 - 0.5).sin();
    let trough_w = 0.105 + 0.065 * smoothstep(0.25, 0.92, u);
    let dt = (v - trough_v) / trough_w;
    let trough_x = smoothstep(0.10, 0.44, u);

    let upper_halo = (-((dt + 1.15) / 0.78).powi(2)).exp()
        * smoothstep(0.02, 0.32, u)
        * (1.0 - smoothstep(0.58, 0.94, u));
    let halo_col = mix3(solar, ridge_bloom, smoothstep(0.14, 0.54, u));
    col = mix3(col, halo_col, upper_halo * 0.56);

    let trough_depth = (-dt * dt * 1.32).exp() * trough_x;
    col = mix3(col, void, (trough_depth * 1.15).clamp(0.0, 0.95));

    // 6. Theme base corner anchor at bottom-right
    let corner_void = (-(u - 1.03).powi(2) / 0.11 - (v - 1.03).powi(2) / 0.085).exp();
    col = mix3(col, void, corner_void * 0.88);

    col
}

/// Evaluates the **Under Glow** twilight horizon colored dynamically from the active
/// TermEmu theme (`ThemeMeshLinear`).
fn sample_under_glow_rgb_linear(u: f32, v: f32, p: &ThemeMeshLinear) -> [f32; 3] {
    let night = p.bg;
    let dusk = mix3(p.bg, p.blue, if p.is_dark { 0.40 } else { 0.22 });
    let plum = mix3(p.magenta, p.accent, 0.42);
    let mauve = mix3(p.accent, p.cyan, 0.34);
    let blush = mix3(p.accent, p.text, if p.is_dark { 0.46 } else { 0.24 });
    let warm_core = mix3(
        mix3(p.accent, p.yellow, 0.30),
        p.text,
        if p.is_dark { 0.52 } else { 0.18 },
    );
    let rose_mist = mix3(p.magenta, p.accent, 0.52);

    let horizon_v = 0.61 - 0.008 * ((u - 0.5) * 2.0).powi(2);
    let dv = v - horizon_v;

    let mut col = if dv < 0.0 {
        let t = (v / horizon_v).clamp(0.0, 1.0);
        if t < 0.38 {
            mix3(night, dusk, smoothstep(0.04, 0.38, t))
        } else if t < 0.68 {
            mix3(dusk, plum, smoothstep(0.38, 0.68, t))
        } else if t < 0.86 {
            mix3(plum, mauve, smoothstep(0.68, 0.86, t))
        } else {
            mix3(mauve, blush, smoothstep(0.86, 1.0, t))
        }
    } else {
        let t = (dv / (1.0 - horizon_v).max(0.05)).clamp(0.0, 1.0);
        if t < 0.16 {
            mix3(blush, rose_mist, smoothstep(0.0, 0.16, t))
        } else if t < 0.48 {
            mix3(rose_mist, plum, smoothstep(0.16, 0.48, t))
        } else if t < 0.78 {
            mix3(plum, dusk, smoothstep(0.48, 0.78, t))
        } else {
            mix3(dusk, night, smoothstep(0.78, 1.0, t))
        }
    };

    let horizon_glow = (-(dv / 0.042).powi(2)).exp();
    col = mix3(col, warm_core, horizon_glow * 0.42);

    let edge_dim = ((u - 0.5).abs() * 2.0).powi(2) * 0.12;
    col = mix3(col, night, edge_dim);

    col
}

fn build_gradient_texture(
    width: u32,
    height: u32,
    grain_amp: f32,
    salt: u32,
    sample: impl Fn(f32, f32) -> [f32; 3],
) -> Arc<GpuiImage> {
    let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
    let inv_w = 1.0 / (width.saturating_sub(1).max(1) as f32);
    let inv_h = 1.0 / (height.saturating_sub(1).max(1) as f32);

    for y in 0..height {
        let v = y as f32 * inv_h;
        let row_off = (y as usize) * (width as usize) * 3;
        for x in 0..width {
            let u = x as f32 * inv_w;
            let lin = sample(u, v);
            let sr = linear_to_srgb(lin[0]);
            let sg = linear_to_srgb(lin[1]);
            let sb = linear_to_srgb(lin[2]);

            // Authentic analog film grain: mostly luminance-coupled with subtle chromatic sparkle
            let luma_n = film_grain_tri(x, y, salt);
            let nr = luma_n * 0.84 + film_grain_tri(x, y, salt ^ 0x1357_9BDF) * 0.16;
            let ng = luma_n * 0.84 + film_grain_tri(x, y, salt ^ 0x2468_ACE0) * 0.16;
            let nb = luma_n * 0.84 + film_grain_tri(x, y, salt ^ 0x369C_F124) * 0.16;

            let idx = row_off + (x as usize) * 3;
            rgb[idx] = ((sr + nr * grain_amp).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgb[idx + 1] = ((sg + ng * grain_amp).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgb[idx + 2] = ((sb + nb * grain_amp).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }

    let png = encode_rgb_png(width, height, &rgb);
    Arc::new(GpuiImage::from_bytes(ImageFormat::Png, png))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BackdropTexKey {
    style: AgentBackdropStyle,
    is_dark: bool,
    palette_sig: [u32; 12],
}

impl BackdropTexKey {
    fn from_tokens(style: AgentBackdropStyle, tokens: &ThemeTokens) -> Self {
        Self {
            style,
            is_dark: tokens.is_dark,
            palette_sig: [
                quantize_rgb_u32(tokens.term_bg),
                quantize_rgb_u32(tokens.rail_bg),
                quantize_rgb_u32(tokens.text),
                quantize_rgb_u32(tokens.accent),
                quantize_rgb_u32(tokens.cursor_color),
                quantize_rgb_u32(tokens.selection_bg),
                quantize_rgb_u32(tokens.ansi_palette[1]),
                quantize_rgb_u32(tokens.ansi_palette[2]),
                quantize_rgb_u32(tokens.ansi_palette[3]),
                quantize_rgb_u32(tokens.ansi_palette[4]),
                quantize_rgb_u32(tokens.ansi_palette[5]),
                quantize_rgb_u32(tokens.ansi_palette[6]),
            ],
        }
    }
}

static THEME_BACKDROP_CACHE: LazyLock<Mutex<HashMap<BackdropTexKey, Arc<GpuiImage>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn theme_gradient_texture(style: AgentBackdropStyle, tokens: &ThemeTokens) -> Arc<GpuiImage> {
    let key = BackdropTexKey::from_tokens(style, tokens);
    if let Ok(cache) = THEME_BACKDROP_CACHE.lock()
        && let Some(hit) = cache.get(&key)
    {
        return Arc::clone(hit);
    }

    let lin = ThemeMeshLinear::from_tokens(tokens);
    let tex = match style {
        AgentBackdropStyle::ThemeMatch => {
            build_gradient_texture(640, 400, 0.036, 0x5448_4D45, |u, v| {
                sample_theme_match_rgb_linear(u, v, &lin)
            })
        }
        AgentBackdropStyle::Riot => build_gradient_texture(640, 400, 0.052, 0x5249_4F54, |u, v| {
            sample_riot_rgb_linear(u, v, &lin)
        }),
        AgentBackdropStyle::UnderGlow => {
            build_gradient_texture(640, 400, 0.060, 0x5547_4C57, |u, v| {
                sample_under_glow_rgb_linear(u, v, &lin)
            })
        }
        AgentBackdropStyle::MinimalGlass => {
            build_gradient_texture(64, 64, 0.0, 0, |_, _| lin.bg)
        }
    };

    if let Ok(mut cache) = THEME_BACKDROP_CACHE.lock() {
        if cache.len() >= 12 {
            cache.clear();
        }
        cache.insert(key, Arc::clone(&tex));
    }
    tex
}

/// Continuously animated, theme-colored, translucent grainy gradient backdrop (`Riot` or
/// `Under Glow`) that shares TermEmu's active `LiquidGlass` / `Clear` / `Solid` translucency.
pub fn render_ambient_agent_backdrop(
    phase: f32,
    is_streaming: bool,
    tokens: &ThemeTokens,
    style: AgentBackdropStyle,
    is_hero: bool,
    reduce_motion: bool,
) -> AnyElement {
    let is_dark = tokens.is_dark;
    let pal = PixelThemePalette::from_tokens(tokens);
    let pane_a = tokens.pane_bg.a.clamp(0.18, 1.0);
    let is_solid = pane_a >= 0.99;

    // Gentle Lissajous drift on the welcome hero only; freeze during active chat
    // to eliminate idle/streaming GPU texture thrash behind the virtualized transcript.
    let (drift_x, drift_y) = if reduce_motion || !is_hero {
        (0.0_f32, 0.0_f32)
    } else {
        (
            (phase * 0.28).sin() * 26.0,
            (phase * 0.21 + 1.15).cos() * 18.0,
        )
    };
    let bleed = 36.0_f32;

    let theme_accent = tokens.accent;
    let theme_cursor = tokens.cursor_color;
    let theme_selection = tokens.selection_bg.opacity(1.0);

    let gradient_layer = match style {
        AgentBackdropStyle::ThemeMatch => {
            let tex = theme_gradient_texture(style, tokens);
            let tex_opacity = if is_hero {
                if is_solid {
                    if is_dark { 0.92 } else { 0.86 }
                } else {
                    (pane_a * if is_dark { 0.80 } else { 0.72 }).clamp(0.32, 0.78)
                }
            } else if is_solid {
                if is_dark { 0.34 } else { 0.24 }
            } else {
                (pane_a * if is_dark { 0.36 } else { 0.28 }).clamp(0.14, 0.36)
            };
            Some(
                div()
                    .absolute()
                    .top(px(-bleed + drift_y))
                    .bottom(px(-bleed - drift_y))
                    .left(px(-bleed + drift_x))
                    .right(px(-bleed - drift_x))
                    .opacity(tex_opacity)
                    .child(img(tex).size_full().object_fit(ObjectFit::Cover)),
            )
        }
        AgentBackdropStyle::Riot | AgentBackdropStyle::UnderGlow => {
            let tex = theme_gradient_texture(style, tokens);
            let tex_opacity = if is_hero {
                if is_solid {
                    if is_dark { 0.88 } else { 0.72 }
                } else {
                    (pane_a * if is_dark { 0.74 } else { 0.58 }).clamp(0.24, 0.68)
                }
            } else if is_solid {
                if is_dark { 0.24 } else { 0.16 }
            } else {
                (pane_a * if is_dark { 0.28 } else { 0.20 }).clamp(0.10, 0.26)
            };
            Some(
                div()
                    .absolute()
                    .top(px(-bleed + drift_y))
                    .bottom(px(-bleed - drift_y))
                    .left(px(-bleed + drift_x))
                    .right(px(-bleed - drift_x))
                    .opacity(tex_opacity)
                    .child(img(tex).size_full().object_fit(ObjectFit::Cover)),
            )
        }
        AgentBackdropStyle::MinimalGlass => None,
    };

    let overlay_canvas = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if w < 16.0 || h < 16.0 {
                return;
            }
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();

            let (w1, w2, breath) = if reduce_motion {
                (0.35, 0.65, 0.0)
            } else {
                (
                    (phase * 0.42).sin() * 0.5 + 0.5,
                    (phase * 0.31 + 1.9).cos() * 0.5 + 0.5,
                    (phase * 0.52).sin() * 0.025,
                )
            };

            match style {
                AgentBackdropStyle::MinimalGlass => {
                    let veil_a = if is_solid {
                        if is_dark { 0.28 } else { 0.34 }
                    } else {
                        (pane_a * 0.36).clamp(0.08, 0.32)
                    };
                    window.paint_quad(fill(bounds, pal.veil.opacity(veil_a)));
                }
                AgentBackdropStyle::ThemeMatch
                | AgentBackdropStyle::Riot
                | AgentBackdropStyle::UnderGlow => {
                    let (wash_a_col, wash_b_col) = if style == AgentBackdropStyle::ThemeMatch {
                        (
                            mix_hsla(theme_accent, theme_cursor, w1 * 0.45),
                            mix_hsla(theme_cursor, theme_selection, w2 * 0.55),
                        )
                    } else {
                        (
                            mix_hsla(pal.primary, pal.secondary, w1),
                            mix_hsla(pal.tertiary, pal.sparkle_warm, w2),
                        )
                    };

                    if is_hero {
                        // Translucent theme-colored readability scrim honoring LiquidGlass opacity
                        let scrim_a = if is_solid {
                            if is_dark { 0.14 } else { 0.22 }
                        } else {
                            (pane_a * if is_dark { 0.16 } else { 0.20 }).clamp(0.05, 0.18)
                        };
                        window.paint_quad(fill(bounds, pal.veil.opacity(scrim_a)));

                        // Animated top-down translucent theme aurora wash
                        let wash_h = (h * 0.56).clamp(180.0, 480.0);
                        window.paint_quad(fill(
                            Bounds::new(point(px(ox), px(oy)), size(px(w), px(wash_h))),
                            linear_gradient(
                                180.0,
                                linear_color_stop(
                                    wash_a_col.opacity(((0.16 + breath) * pane_a).clamp(0.04, 0.22)),
                                    0.0,
                                ),
                                linear_color_stop(wash_a_col.opacity(0.0), 1.0),
                            ),
                        ));

                        if style == AgentBackdropStyle::UnderGlow {
                            // Breathing luminous horizon ribbon rising & falling softly
                            let hy = oy + h * (0.60 + if reduce_motion { 0.0 } else { (phase * 0.34).sin() * 0.032 });
                            let band_h = (h * 0.22).clamp(90.0, 210.0);
                            let peak = mix_hsla(pal.primary, pal.sparkle_warm, w2)
                                .opacity(((0.14 + breath) * pane_a).clamp(0.04, 0.20));
                            window.paint_quad(fill(
                                Bounds::new(point(px(ox), px(hy - band_h * 0.5)), size(px(w), px(band_h * 0.5))),
                                linear_gradient(
                                    180.0,
                                    linear_color_stop(peak.opacity(0.0), 0.0),
                                    linear_color_stop(peak, 1.0),
                                ),
                            ));
                            window.paint_quad(fill(
                                Bounds::new(point(px(ox), px(hy)), size(px(w), px(band_h * 0.5))),
                                linear_gradient(
                                    180.0,
                                    linear_color_stop(peak, 0.0),
                                    linear_color_stop(peak.opacity(0.0), 1.0),
                                ),
                            ));
                        } else {
                            // Sweeping cross-frame luminous theme wave gliding smoothly across Riot
                            let band_w = (w * 0.62).clamp(240.0, 760.0);
                            let half_bw = band_w * 0.5;
                            let travel = w + band_w;
                            let bx = if reduce_motion {
                                ox + (w - band_w) * 0.5
                            } else {
                                ox - band_w + ((phase * 0.14).rem_euclid(1.0)) * travel
                            };
                            let wave_peak = wash_b_col
                                .opacity(((0.13 + breath.abs()) * pane_a).clamp(0.04, 0.18));
                            window.paint_quad(fill(
                                Bounds::new(point(px(bx), px(oy)), size(px(half_bw), px(h))),
                                linear_gradient(
                                    90.0,
                                    linear_color_stop(wave_peak.opacity(0.0), 0.0),
                                    linear_color_stop(wave_peak, 1.0),
                                ),
                            ));
                            window.paint_quad(fill(
                                Bounds::new(point(px(bx + half_bw), px(oy)), size(px(half_bw), px(h))),
                                linear_gradient(
                                    90.0,
                                    linear_color_stop(wave_peak, 0.0),
                                    linear_color_stop(wave_peak.opacity(0.0), 1.0),
                                ),
                            ));
                        }
                    } else {
                        // Active chat mode: translucent frosted veil sharing window glass material
                        let chat_veil_a = if is_solid {
                            if is_dark { 0.68 } else { 0.74 }
                        } else {
                            (pane_a * if is_dark { 0.54 } else { 0.58 }).clamp(0.16, 0.60)
                        };
                        window.paint_quad(fill(bounds, pal.veil.opacity(chat_veil_a)));

                        // Whisper-soft animated theme glow along the upper edge during active chat
                        let top_h = (h * 0.24).clamp(80.0, 180.0);
                        window.paint_quad(fill(
                            Bounds::new(point(px(ox), px(oy)), size(px(w), px(top_h))),
                            linear_gradient(
                                180.0,
                                linear_color_stop(
                                    wash_a_col.opacity(((0.08 + breath * 0.5) * pane_a).clamp(0.02, 0.11)),
                                    0.0,
                                ),
                                linear_color_stop(wash_a_col.opacity(0.0), 1.0),
                            ),
                        ));
                    }
                }
            }

            // Continuous left-to-right theme-matched streaming shimmer beam
            if is_streaming {
                paint_streaming_shimmer_beam(bounds, phase, pal, 2.0, reduce_motion, window);
            }
        },
    )
    .absolute()
    .inset_0();

    let base_veil_a = if is_solid {
        if is_dark { 0.22 } else { 0.26 }
    } else {
        (pane_a * 0.20).clamp(0.04, 0.20)
    };

    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(pal.veil.opacity(base_veil_a))
        .children(gradient_layer)
        .child(overlay_canvas)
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

        // Continuous translucent theme aurora base that shifts smoothly across the active palette
        let half_full = w * 0.5;
        let w1 = (phase * 0.65).sin() * 0.5 + 0.5;
        let w2 = (phase * 0.48 + 2.1).sin() * 0.5 + 0.5;
        let c_left = mix_hsla(pal.secondary, pal.primary, w1).opacity(0.28);
        let c_mid = mix_hsla(pal.primary, pal.tertiary, w2).opacity(0.42);
        let c_right = mix_hsla(pal.tertiary, pal.sparkle_warm, 1.0 - w1).opacity(0.28);
        window.paint_quad(fill(
            Bounds::new(point(px(ox), px(oy)), size(px(half_full), px(thickness_px))),
            linear_gradient(
                90.0,
                linear_color_stop(c_left, 0.0),
                linear_color_stop(c_mid, 1.0),
            ),
        ));
        window.paint_quad(fill(
            Bounds::new(
                point(px(ox + half_full), px(oy)),
                size(px(half_full), px(thickness_px)),
            ),
            linear_gradient(
                90.0,
                linear_color_stop(c_mid, 0.0),
                linear_color_stop(c_right, 1.0),
            ),
        ));

        let pulse_w = (w * 0.38).clamp(110.0, 420.0);
        let half_w = pulse_w * 0.5;
        let t = (phase * (32.0 / (TAU * 16.0))).rem_euclid(1.0);
        let start_x = ox - pulse_w + t * (w + pulse_w);
        let peak = mix_hsla(pal.primary, pal.secondary, w2).opacity(0.86);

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

/// Smoothly interpolates the effort slider's theme-derived gradient triad across `[0.0, 1.0]`
/// using the active `ThemeTokens` palette so every theme produces a cohesive spectrum.
fn continuous_effort_palette(frac: f32, tokens: &ThemeTokens) -> (Hsla, Hsla, Hsla, Hsla) {
    let pal = PixelThemePalette::from_tokens(tokens);
    let muted_a = mix_hsla(tokens.text_faint, pal.primary_deep, 0.25);
    let muted_b = mix_hsla(tokens.text_muted, pal.primary, 0.22);
    let cool_a = mix_hsla(pal.blue, pal.primary, 0.28);
    let cool_b = mix_hsla(pal.cyan, pal.secondary, 0.50);
    let mid_a = mix_hsla(pal.secondary, pal.primary, 0.55);
    let mid_b = pal.primary;
    let rich_a = pal.primary;
    let rich_b = pal.tertiary;
    let warm_a = mix_hsla(pal.tertiary, pal.primary, 0.35);
    let warm_b = pal.sparkle_warm;
    let crest_a = mix_hsla(pal.primary, pal.sparkle_warm, 0.45);
    let crest_b = pal.sparkle_crest;

    let stops: [(f32, Hsla, Hsla, Hsla, Hsla); 6] = [
        (0.00, muted_a, muted_b, tokens.text_muted, pal.secondary),
        (0.20, cool_a, cool_b, cool_b, pal.primary),
        (0.40, mid_a, mid_b, pal.primary, pal.tertiary),
        (0.60, rich_a, rich_b, mix_hsla(pal.primary, pal.tertiary, 0.55), pal.secondary),
        (0.80, warm_a, warm_b, pal.sparkle_warm, pal.primary),
        (1.00, crest_a, crest_b, pal.sparkle_crest, pal.sparkle_warm),
    ];
    let t = frac.clamp(0.0, 1.0);
    for pair in stops.windows(2) {
        let (t0, a0, b0, f0, h0) = pair[0];
        let (t1, a1, b1, f1, h1) = pair[1];
        if t <= t1 {
            let u = ((t - t0) / (t1 - t0).max(0.0001)).clamp(0.0, 1.0);
            let s = u * u * (3.0 - 2.0 * u);
            return (
                mix_hsla(a0, a1, s),
                mix_hsla(b0, b1, s),
                mix_hsla(f0, f1, s),
                mix_hsla(h0, h1, s),
            );
        }
    }
    (crest_a, crest_b, pal.sparkle_crest, pal.sparkle_warm)
}

/// Reusable GPU-painted continuously animated translucent theme gradient hairline.
pub fn render_animated_theme_gradient_line(
    phase: f32,
    tokens: &ThemeTokens,
    height_px: f32,
    opacity: f32,
    reduce_motion: bool,
) -> AnyElement {
    let pal = PixelThemePalette::from_tokens(tokens);
    let base_a = opacity.clamp(0.0, 1.0);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if w <= 2.0 || h <= 0.4 {
                return;
            }
            let x0: f32 = bounds.origin.x.into();
            let y0: f32 = bounds.origin.y.into();
            let half_w = w * 0.5;
            let (w1, w2) = if reduce_motion {
                (0.35, 0.65)
            } else {
                (
                    (phase * 0.62).sin() * 0.5 + 0.5,
                    (phase * 0.45 + 1.8).sin() * 0.5 + 0.5,
                )
            };
            let c_l = mix_hsla(pal.secondary, pal.primary, w1).opacity(base_a * 0.72);
            let c_m = mix_hsla(pal.primary, pal.tertiary, w2).opacity(base_a);
            let c_r = mix_hsla(pal.tertiary, pal.sparkle_warm, 1.0 - w1).opacity(base_a * 0.72);
            window.paint_quad(fill(
                Bounds::new(point(px(x0), px(y0)), size(px(half_w), px(h))),
                linear_gradient(
                    90.0,
                    linear_color_stop(c_l, 0.0),
                    linear_color_stop(c_m, 1.0),
                ),
            ));
            window.paint_quad(fill(
                Bounds::new(point(px(x0 + half_w), px(y0)), size(px(half_w), px(h))),
                linear_gradient(
                    90.0,
                    linear_color_stop(c_m, 0.0),
                    linear_color_stop(c_r, 1.0),
                ),
            ));
        },
    )
    .w_full()
    .h(zpx(height_px))
    .into_any_element()
}

/// Translucent, theme-driven, continuously animated Thinking Effort Slider track!
#[allow(clippy::too_many_arguments)]
pub fn render_sailry_effort_track(
    _step_idx: usize,
    total_steps: usize,
    visual_ratio: f32,
    is_dragging: bool,
    _level_name: &str,
    phase: f32,
    tokens: &ThemeTokens,
    reduce_motion: bool,
) -> AnyElement {
    let steps = total_steps.max(2);
    let frac = visual_ratio.clamp(0.0, 1.0);
    let is_dark = tokens.is_dark;
    let (c0, c1, accent_hue, harmonic) = continuous_effort_palette(frac, tokens);
    let fill_alpha = (frac / 0.09).clamp(0.0, 1.0);
    let peak_intensity = ((frac - 0.75) / 0.25).clamp(0.0, 1.0);
    let theme_glass_scale = (tokens.pane_bg.a.clamp(0.42, 1.0) * 0.84).clamp(0.56, 0.86);
    let base_track_bg = mix_hsla(
        tokens.pane_bg,
        if is_dark { Hsla::white() } else { Hsla::black() },
        if is_dark { 0.07 } else { 0.05 },
    )
    .opacity((tokens.pane_bg.a * 0.55).clamp(0.18, 0.58));
    let idle_border = tokens.border_subtle;
    let gloss_tint = mix_hsla(Hsla::white(), tokens.accent, 0.22);
    let thumb_dark_bg = mix_hsla(tokens.text, Hsla::white(), 0.55).opacity(0.94);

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

            let track_border = mix_hsla(
                idle_border,
                accent_hue.opacity(0.48 + peak_intensity * 0.22),
                fill_alpha,
            );
            let track_bounds =
                Bounds::new(point(px(track_x), px(track_y)), size(px(track_w), px(track_h)));
            window.paint_quad(quad(
                track_bounds,
                Corners::all(px(track_h * 0.5)),
                base_track_bg,
                Edges::all(px(1.0)),
                track_border,
                BorderStyle::Solid,
            ));

            if fill_alpha > 0.005 {
                let fill_w = (thumb_cx - track_x + track_h * 0.45).clamp(track_h * 0.5, track_w);
                let fill_bounds = Bounds::new(
                    point(px(track_x), px(track_y)),
                    size(px(fill_w), px(track_h)),
                );

                let (w1, w2) = if reduce_motion {
                    (0.35, 0.65)
                } else {
                    (
                        (phase * 0.78).sin() * 0.5 + 0.5,
                        (phase * 0.56 + 1.9).sin() * 0.5 + 0.5,
                    )
                };
                let flow_left = mix_hsla(c0, harmonic, 0.34 * w1);
                let flow_mid = mix_hsla(c1, mix_hsla(accent_hue, harmonic, 0.45), 0.46 * w2);
                let flow_right = mix_hsla(c1, c0, 0.32 * (1.0 - w1));

                let bloom_a = (0.16 + peak_intensity * 0.12) * fill_alpha;
                window.paint_quad(quad(
                    Bounds::new(
                        point(px(track_x - 2.0), px(track_y - 2.5)),
                        size(px(fill_w + 4.0), px(track_h + 5.0)),
                    ),
                    Corners::all(px((track_h + 5.0) * 0.5)),
                    linear_gradient(
                        90.0,
                        linear_color_stop(flow_left.opacity(bloom_a * 0.75), 0.0),
                        linear_color_stop(flow_right.opacity(bloom_a), 1.0),
                    ),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));

                let bar_a = (theme_glass_scale * fill_alpha).clamp(0.0, 0.88);
                window.paint_quad(quad(
                    fill_bounds,
                    Corners::all(px(track_h * 0.5)),
                    linear_gradient(
                        90.0,
                        linear_color_stop(flow_left.opacity(bar_a), 0.0),
                        linear_color_stop(flow_right.opacity(bar_a), 1.0),
                    ),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));

                if !reduce_motion && fill_w > 18.0 {
                    let wave_t = (phase * 0.32).rem_euclid(1.0);
                    let band_w = (fill_w * 0.56).clamp(36.0, 148.0);
                    let half_b = band_w * 0.5;
                    let band_x = track_x - band_w + wave_t * (fill_w + band_w);
                    let band_a = (0.34 + peak_intensity * 0.14) * fill_alpha;
                    window.with_content_mask(
                        Some(gpui_kit::ContentMask {
                            bounds: fill_bounds,
                        }),
                        |window| {
                            window.paint_quad(quad(
                                Bounds::new(
                                    point(px(band_x), px(track_y)),
                                    size(px(half_b), px(track_h)),
                                ),
                                Corners::default(),
                                linear_gradient(
                                    90.0,
                                    linear_color_stop(flow_mid.opacity(0.0), 0.0),
                                    linear_color_stop(flow_mid.opacity(band_a), 1.0),
                                ),
                                Edges::default(),
                                Hsla::transparent_black(),
                                BorderStyle::Solid,
                            ));
                            window.paint_quad(quad(
                                Bounds::new(
                                    point(px(band_x + half_b), px(track_y)),
                                    size(px(half_b), px(track_h)),
                                ),
                                Corners::default(),
                                linear_gradient(
                                    90.0,
                                    linear_color_stop(flow_mid.opacity(band_a), 0.0),
                                    linear_color_stop(flow_mid.opacity(0.0), 1.0),
                                ),
                                Edges::default(),
                                Hsla::transparent_black(),
                                BorderStyle::Solid,
                            ));
                        },
                    );
                }

                window.paint_quad(quad(
                    Bounds::new(
                        point(px(track_x + 3.0), px(track_y + 1.5)),
                        size(px((fill_w - 6.0).max(4.0)), px(6.5)),
                    ),
                    Corners::all(px(3.25)),
                    gloss_tint.opacity((0.20 + peak_intensity * 0.10) * fill_alpha),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));

                if fill_alpha > 0.12 && !reduce_motion {
                    let speed = 0.28 + peak_intensity * 0.14;
                    let cycle = (phase * speed).rem_euclid(1.25);
                    if cycle <= 1.0 {
                        let eased = cycle * cycle * (3.0 - 2.0 * cycle);
                        let end_fade = (cycle / 0.16).min((1.0 - cycle) / 0.16).clamp(0.0, 1.0);
                        let sheen_w = (fill_w * 0.44).clamp(32.0, 112.0);
                        let half_w = sheen_w * 0.5;
                        let sheen_x = track_x - sheen_w + eased * (fill_w + sheen_w);
                        let peak_a = (0.18 + peak_intensity * 0.16) * fill_alpha * end_fade;
                        let sheen_tint = mix_hsla(Hsla::white(), flow_mid, 0.28);
                        window.with_content_mask(
                            Some(gpui_kit::ContentMask {
                                bounds: fill_bounds,
                            }),
                            |window| {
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

            for i in 0..steps {
                let dx = inner_x + inner_w * (i as f32 / (steps - 1) as f32);
                let dy = track_y + track_h * 0.5;
                let filled = dx <= thumb_cx + 1.0 && fill_alpha > 0.35;
                let dot_c = if filled {
                    Hsla::white().opacity(0.80)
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

            if is_dragging {
                let halo_sz = 33.0_f32;
                window.paint_quad(quad(
                    Bounds::new(
                        point(px(thumb_cx - halo_sz * 0.5), px(track_y + (track_h - halo_sz) * 0.5)),
                        size(px(halo_sz), px(halo_sz)),
                    ),
                    Corners::all(px(halo_sz * 0.5)),
                    accent_hue.opacity(0.24),
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));
            }

            let thumb_sz = if is_dragging { 28.0_f32 } else { 26.0_f32 };
            let thumb_x = thumb_cx - thumb_sz * 0.5;
            let thumb_y = track_y + (track_h - thumb_sz) * 0.5;
            let thumb_bg = if is_dark {
                thumb_dark_bg
            } else {
                Hsla::white().opacity(0.96)
            };
            let thumb_border = if is_dragging {
                accent_hue.opacity(0.85)
            } else {
                Hsla::black().opacity(0.22)
            };
            window.paint_quad(quad(
                Bounds::new(point(px(thumb_x), px(thumb_y)), size(px(thumb_sz), px(thumb_sz))),
                Corners::all(px(thumb_sz * 0.5)),
                thumb_bg,
                Edges::all(px(if is_dragging { 1.5 } else { 1.0 })),
                thumb_border,
                BorderStyle::Solid,
            ));
            let dot_sz = 6.0_f32;
            window.paint_quad(quad(
                Bounds::new(
                    point(px(thumb_cx - dot_sz * 0.5), px(track_y + track_h * 0.5 - dot_sz * 0.5)),
                    size(px(dot_sz), px(dot_sz)),
                ),
                Corners::all(px(dot_sz * 0.5)),
                accent_hue.opacity(0.45 + 0.48 * fill_alpha),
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

/// Animated theme-matched chromatic spinning ring.
pub fn render_working_ring(phase: f32, size_px: f32, tokens: &ThemeTokens) -> AnyElement {
    let pal = PixelThemePalette::from_tokens(tokens);
    let track_col = tokens.text.opacity(0.14);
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
                window.paint_path(path, track_col);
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
                let shift = (phase * 0.55).sin() * 0.5 + 0.5;
                let c_start = mix_hsla(pal.primary, pal.secondary, shift);
                let c_end = mix_hsla(pal.tertiary, pal.sparkle_warm, 1.0 - shift);
                window.paint_path(
                    path,
                    linear_gradient(
                        120.0,
                        linear_color_stop(c_start, 0.0),
                        linear_color_stop(c_end, 1.0),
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

/// Theme-derived effort color pair `(foreground, translucent_badge_bg)` shared by the
/// Thinking Effort slider, composer pill, and Settings view.
pub fn thinking_effort_colors(level: &str, tokens: &ThemeTokens) -> (Hsla, Hsla) {
    let frac = match level.to_ascii_lowercase().as_str() {
        "off" | "none" => 0.0,
        "minimal" => 0.20,
        "low" => 0.40,
        "medium" => 0.60,
        "high" => 0.80,
        "xhigh" | "max" => 1.0,
        _ => 0.50,
    };
    let (_, _, fg, _) = continuous_effort_palette(frac, tokens);
    let bg_a = if tokens.is_dark {
        0.14 + frac * 0.10
    } else {
        0.11 + frac * 0.09
    };
    (fg, fg.opacity(bg_a))
}

/// GPU-painted continuously animated, translucent theme-gradient hairline progress bar
/// for Task / Subagent inspectors and active cards.
pub fn render_task_card_progress_bar(
    phase: f32,
    ratio: Option<f32>,
    status: AgentToolStatus,
    tokens: &ThemeTokens,
    reduce_motion: bool,
) -> AnyElement {
    let pal = PixelThemePalette::from_tokens(tokens);
    let is_dark = tokens.is_dark;
    let is_running = status == AgentToolStatus::Running;
    let clamped_ratio = ratio.map(|r| r.clamp(0.04, 1.0));
    let track_col = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };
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

            window.paint_quad(gpui_kit::fill(bounds, track_col).corner_radii(px(rad)));

            let (w1, w2) = if reduce_motion {
                (0.35, 0.65)
            } else {
                (
                    (phase * 0.72).sin() * 0.5 + 0.5,
                    (phase * 0.52 + 1.8).sin() * 0.5 + 0.5,
                )
            };

            if !is_running {
                let fill_w = clamped_ratio.map(|r| w * r).unwrap_or(w).max(2.0);
                let fill_bounds = Bounds {
                    origin: point(px(x0), px(y0)),
                    size: gpui_kit::size(px(fill_w), px(h)),
                };
                let (c_a, c_b) = match status {
                    AgentToolStatus::Failed => (pal.red, pal.sparkle_crest),
                    _ => (
                        mix_hsla(pal.green, pal.primary, 0.35),
                        mix_hsla(pal.secondary, pal.green, 0.45),
                    ),
                };
                window.paint_quad(
                    gpui_kit::fill(
                        fill_bounds,
                        linear_gradient(
                            90.0,
                            linear_color_stop(c_a.opacity(0.76), 0.0),
                            linear_color_stop(c_b.opacity(0.76), 1.0),
                        ),
                    )
                    .corner_radii(px(rad)),
                );
                return;
            }

            let c_left = mix_hsla(pal.secondary, pal.primary, w1);
            let c_mid = mix_hsla(pal.primary, pal.tertiary, w2);
            let c_right = mix_hsla(pal.tertiary, pal.sparkle_warm, 1.0 - w1);

            if let Some(r) = clamped_ratio {
                let fill_w = (w * r).max(4.0);
                let fill_bounds = Bounds {
                    origin: point(px(x0), px(y0)),
                    size: gpui_kit::size(px(fill_w), px(h)),
                };
                window.paint_quad(
                    gpui_kit::fill(
                        fill_bounds,
                        linear_gradient(
                            90.0,
                            linear_color_stop(c_left.opacity(0.84), 0.0),
                            linear_color_stop(c_right.opacity(0.84), 1.0),
                        ),
                    )
                    .corner_radii(px(rad)),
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
                let half_w = w * 0.5;
                window.paint_quad(gpui_kit::fill(
                    Bounds::new(point(px(x0), px(y0)), size(px(half_w), px(h))),
                    linear_gradient(
                        90.0,
                        linear_color_stop(c_left.opacity(0.24), 0.0),
                        linear_color_stop(c_mid.opacity(0.36), 1.0),
                    ),
                ));
                window.paint_quad(gpui_kit::fill(
                    Bounds::new(point(px(x0 + half_w), px(y0)), size(px(half_w), px(h))),
                    linear_gradient(
                        90.0,
                        linear_color_stop(c_mid.opacity(0.36), 0.0),
                        linear_color_stop(c_right.opacity(0.24), 1.0),
                    ),
                ));

                let sweep_t = if reduce_motion {
                    0.5
                } else {
                    (phase * 0.38).rem_euclid(1.0)
                };
                let comet_w = (w * 0.44).clamp(32.0, 130.0);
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
                    let seg_col = mix_hsla(c_left, c_right, u);
                    let seg = Bounds {
                        origin: point(px(sx_clamped), px(y0)),
                        size: gpui_kit::size(px(ex_clamped - sx_clamped), px(h)),
                    };
                    window.paint_quad(gpui_kit::fill(seg, seg_col.opacity(0.90 * env)));
                }
            }
        },
    )
    .w_full()
    .h(zpx(2.5))
    .into_any_element()
}

/// Computes per-character `HighlightStyle` runs for a VantaUI-style left-to-right text shimmer:
/// keeps the string at steady `base_color` (`muted-foreground`) while sweeping a tight ~34%
/// bright highlight band (`35% -> 50% -> 65%`) linearly across the label over a 2.4s cycle.
///
/// Only characters inside the moving lit band receive highlight entries, keeping rendering to a
/// single `StyledText` element with zero extra DOM nodes and full `.truncate()` support.
pub(crate) fn vanta_shimmer_highlights(
    text: &str,
    cycle_01: f32,
    base_color: Hsla,
    peak_color: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let char_count = text.chars().count();
    if char_count == 0 {
        return Vec::new();
    }
    let u = cycle_01.rem_euclid(1.0);
    // Sweep cleanly from just off the left edge (-0.22) across the full string to just off the right (+1.22).
    let center = -0.22 + u * 1.44;
    // Matches VantaUI's tight 35%..50%..65% band (~34% width), with a gentle floor on short labels.
    let half_w = 0.17_f32.max(1.8 / (char_count as f32));
    let mut runs = Vec::new();
    for (idx, (byte_idx, ch)) in text.char_indices().enumerate() {
        let x = (idx as f32 + 0.5) / (char_count as f32);
        let dist = ((x - center) / half_w).abs();
        if dist < 1.0 {
            let t = 0.5 * (1.0 + (dist * PI).cos());
            if t > 0.02 {
                let col = mix_hsla(base_color, peak_color, t);
                runs.push((
                    byte_idx..byte_idx + ch.len_utf8(),
                    HighlightStyle {
                        color: Some(col),
                        ..Default::default()
                    },
                ));
            }
        }
    }
    runs
}

/// Renders a single-element text label with a VantaUI-style left-to-right highlight shimmer
/// (`muted -> bright -> muted`, 2.4s linear sweep). Falls back cleanly to plain `base_color`
/// text when `reduce_motion` is enabled.
pub fn render_vanta_shimmer_text(
    text: impl Into<SharedString>,
    cycle_01: f32,
    base_color: Hsla,
    peak_color: Hsla,
    reduce_motion: bool,
) -> AnyElement {
    let s: SharedString = text.into();
    if reduce_motion || s.is_empty() {
        return s.into_any_element();
    }
    let highlights = vanta_shimmer_highlights(s.as_ref(), cycle_01, base_color, peak_color);
    StyledText::new(s)
        .with_highlights(highlights)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::rgb_hex;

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

    #[test]
    fn theme_match_gradient_stays_monochrome_on_achromatic_theme_and_tracks_accent() {
        // Mono Ink-like palette: achromatic bg/rail/accent/cursor/selection, bright ANSI colors.
        let mono = ThemeMeshLinear {
            is_dark: true,
            bg: hsla_to_linear(rgb_hex(0x0C0D10)),
            rail: hsla_to_linear(rgb_hex(0x14151A)),
            text: hsla_to_linear(rgb_hex(0xECEEF2)),
            accent: hsla_to_linear(rgb_hex(0xD8DCE4)),
            cursor: hsla_to_linear(rgb_hex(0xF2F2F2)),
            selection: hsla_to_linear(rgb_hex(0x6E7684)),
            red: hsla_to_linear(rgb_hex(0xFF2020)),
            green: hsla_to_linear(rgb_hex(0x20FF20)),
            yellow: hsla_to_linear(rgb_hex(0xFFFF20)),
            blue: hsla_to_linear(rgb_hex(0x2020FF)),
            magenta: hsla_to_linear(rgb_hex(0xFF20FF)),
            cyan: hsla_to_linear(rgb_hex(0x20FFFF)),
        };
        for &(u, v) in &[(0.15, 0.15), (0.5, 0.5), (0.85, 0.85)] {
            let c = sample_theme_match_rgb_linear(u, v, &mono);
            let spread = c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
            assert!(
                spread < 0.04,
                "ThemeMatch on monochrome theme must not leak rainbow ANSI colors (got {c:?}, spread={spread})"
            );
        }

        // Emerald theme: green channel should lead in the accent lobe (0.16, 0.12).
        let emerald = ThemeMeshLinear {
            is_dark: true,
            bg: hsla_to_linear(rgb_hex(0x121417)),
            rail: hsla_to_linear(rgb_hex(0x16191E)),
            text: hsla_to_linear(rgb_hex(0xE4E7EC)),
            accent: hsla_to_linear(rgb_hex(0x34D399)),
            cursor: hsla_to_linear(rgb_hex(0x5EEAD4)),
            selection: hsla_to_linear(rgb_hex(0x34D399)),
            red: hsla_to_linear(rgb_hex(0xF87171)),
            green: hsla_to_linear(rgb_hex(0x4ADE80)),
            yellow: hsla_to_linear(rgb_hex(0xFBBF24)),
            blue: hsla_to_linear(rgb_hex(0x60A5FA)),
            magenta: hsla_to_linear(rgb_hex(0xC084FC)),
            cyan: hsla_to_linear(rgb_hex(0x2DD4BF)),
        };
        let lobe = sample_theme_match_rgb_linear(0.16, 0.12, &emerald);
        assert!(
            lobe[1] > lobe[0] * 2.0,
            "Emerald ThemeMatch accent lobe should be distinctly green-led: {lobe:?}"
        );
    }

    #[test]
    fn vanta_shimmer_highlights_sweeps_left_to_right_over_utf8_boundaries() {
        let label = "Searching GitHub… 🚀";
        let base = rgb_hex(0x6B7280);
        let peak = rgb_hex(0xF9FAFB);

        let early = vanta_shimmer_highlights(label, 0.22, base, peak);
        let late = vanta_shimmer_highlights(label, 0.78, base, peak);
        assert!(!early.is_empty(), "early sweep should light left characters");
        assert!(!late.is_empty(), "late sweep should light right characters");

        // All byte ranges must sit on valid UTF-8 char boundaries in ascending order.
        for runs in [&early, &late] {
            let mut prev_end = 0;
            for (r, _) in runs {
                assert!(label.is_char_boundary(r.start));
                assert!(label.is_char_boundary(r.end));
                assert!(r.start >= prev_end && r.end > r.start);
                prev_end = r.end;
            }
        }
        // Glint moves rightward as cycle progresses.
        assert!(
            early.first().unwrap().0.start < late.first().unwrap().0.start,
            "shimmer band should sweep left-to-right"
        );
        // Tight band: should NOT light every single character at once.
        assert!(early.len() < label.chars().count());
    }
}

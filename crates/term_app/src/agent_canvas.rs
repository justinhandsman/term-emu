use crate::theme::{ThemeTokens, mix_hsla, px as zpx, rgb_hex};
use gpui_kit::{
    AnyElement, BorderStyle, Bounds, ContentMask, Corners, Edges, Hsla, Image as GpuiImage,
    ImageFormat, IntoElement, ObjectFit, ParentElement, PathBuilder, Pixels, Styled,
    StyledImage as _, canvas, div, fill, img, linear_color_stop, linear_gradient, point, px, quad,
    size,
};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::{Arc, LazyLock};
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
    secondary: Hsla,
    sparkle_warm: Hsla,
    wordmark_base: Hsla,
}

impl PixelThemePalette {
    fn from_tokens(tokens: &ThemeTokens) -> Self {
        let is_dark = tokens.is_dark;
        let bg = tokens.term_bg;
        let accent = tokens.accent;
        let yellow = tokens.ansi_palette[3];
        let cyan = tokens.ansi_palette[6];

        let primary = accent;
        let secondary = mix_hsla(cyan, accent, 0.32);
        let sparkle_warm = mix_hsla(yellow, tokens.text, if is_dark { 0.24 } else { 0.06 });
        let wordmark_base = mix_hsla(tokens.text, tokens.text_muted, 0.22);

        Self {
            veil: bg,
            primary,
            secondary,
            sparkle_warm,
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
fn hex_to_linear(hex: u32) -> [f32; 3] {
    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex & 0xFF) as f32 / 255.0;
    [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b)]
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

/// Evaluates the **Riot** grainy mesh gradient (`#F6E45E`, `#FA2C15`, `#172CED`, `#1A22AC`, `#130928`)
/// at normalized viewport coordinates `(u, v) ∈ [0, 1]²`.
fn sample_riot_rgb_linear(u: f32, v: f32) -> [f32; 3] {
    let yellow = hex_to_linear(0xF6E45E);
    let red = hex_to_linear(0xFA2C15);
    let cobalt = hex_to_linear(0x172CED);
    let royal = hex_to_linear(0x1A22AC);
    let void = hex_to_linear(0x130928);
    // Optical transition harmonics present in the Riot artwork
    let azure_glint = hex_to_linear(0x0E84FF);
    let rose_bloom = hex_to_linear(0xF45AA4);
    let mint_whisper = hex_to_linear(0xAEEA84);
    let tangerine = hex_to_linear(0xFF471F);

    // 1. Upper electric cobalt & royal sapphire expanse with bright top-left cerulean highlight
    let mut col = mix3(cobalt, royal, smoothstep(0.0, 0.42, v * 0.78 + u * 0.30));
    let top_glint = (-(u - 0.12).powi(2) / 0.12 - (v + 0.04).powi(2) / 0.028).exp();
    col = mix3(col, azure_glint, top_glint * 0.72);

    // 2. Sweeping lower fiery vermilion (#FA2C15) expanse billowing up organically
    let fire_curve = 0.37 + 0.075 * (u * 2.9 - 0.95).sin() + 0.095 * smoothstep(0.18, 0.98, u);
    let fire_mask = smoothstep(-0.18, 0.14, v - fire_curve);
    let lower_red = mix3(
        tangerine,
        red,
        smoothstep(0.44, 0.86, v) * 0.80 + smoothstep(0.20, 0.85, u) * 0.20,
    );
    col = mix3(col, lower_red, fire_mask);

    // 3. Soft rose-magenta iridescence kissing the upper fiery ridge and bottom edge
    let rim_band = (-((v - (fire_curve + 0.01)) / 0.115).powi(2)).exp()
        * (0.35 + 0.65 * (1.0 - smoothstep(0.55, 0.98, u)));
    col = mix3(col, rose_bloom, rim_band * 0.54);
    let bottom_rose = (-(u - 0.24).powi(2) / 0.24 - (v - 1.02).powi(2) / 0.045).exp();
    col = mix3(col, rose_bloom, bottom_rose * 0.58);

    // 4. Luminous solar yellow (#F6E45E) glow sweeping along the left-middle wave crest
    let du_y = (u - 0.10) * 1.15;
    let dv_y = (v - 0.56) * 1.45 - (u - 0.10) * 0.32;
    let yellow_lobe = (-(du_y * du_y / 0.068 + dv_y * dv_y / 0.062)).exp();
    col = mix3(col, yellow, yellow_lobe * 0.94);

    // Delicate chartreuse-mint edge accent at far left flank
    let mint_lobe = (-(u + 0.02).powi(2) / 0.010 - (v - 0.53).powi(2) / 0.024).exp();
    col = mix3(col, mint_whisper, mint_lobe * 0.52);

    // 5. Sculptural organic midnight-indigo fold (#130928) curving smoothly from upper-center
    //    down toward the right edge, framed by a soft pearlescent yellow-rose shoulder glow
    let s_curve = smoothstep(0.16, 0.96, u);
    let trough_v = 0.26 + 0.19 * s_curve * s_curve + 0.038 * (u * 3.2 - 0.5).sin();
    let trough_w = 0.105 + 0.065 * smoothstep(0.25, 0.92, u);
    let dt = (v - trough_v) / trough_w;
    let trough_x = smoothstep(0.10, 0.44, u);

    let upper_halo = (-((dt + 1.15) / 0.78).powi(2)).exp()
        * smoothstep(0.02, 0.32, u)
        * (1.0 - smoothstep(0.58, 0.94, u));
    let halo_col = mix3(yellow, rose_bloom, smoothstep(0.14, 0.54, u));
    col = mix3(col, halo_col, upper_halo * 0.62);

    let trough_depth = (-dt * dt * 1.32).exp() * trough_x;
    col = mix3(col, void, (trough_depth * 1.18).clamp(0.0, 0.97));

    // 6. Deep midnight corner anchor at bottom-right
    let corner_void = (-(u - 1.03).powi(2) / 0.11 - (v - 1.03).powi(2) / 0.085).exp();
    col = mix3(col, void, corner_void * 0.90);

    col
}

/// Evaluates the **Under Glow** grainy twilight horizon (`#F8CBD0`, `#9C6D9F`, `#694781`, `#402E66`, `#09081A`).
fn sample_under_glow_rgb_linear(u: f32, v: f32) -> [f32; 3] {
    let blush = hex_to_linear(0xF8CBD0);
    let mauve = hex_to_linear(0x9C6D9F);
    let plum = hex_to_linear(0x694781);
    let dusk = hex_to_linear(0x402E66);
    let night = hex_to_linear(0x09081A);
    let warm_core = hex_to_linear(0xFFECEB);
    let rose_mist = hex_to_linear(0xB87A8E);

    let horizon_v = 0.61 - 0.008 * ((u - 0.5) * 2.0).powi(2);
    let dv = v - horizon_v;

    let mut col = if dv < 0.0 {
        // Upper twilight sky: #09081A -> #402E66 -> #694781 -> #9C6D9F -> #F8CBD0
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
        // Lower atmospheric reflection plane: #F8CBD0 -> rosy mist -> plum -> midnight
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

    // Crisp luminous horizon bloom right along the horizon crease
    let horizon_glow = (-(dv / 0.042).powi(2)).exp();
    col = mix3(col, warm_core, horizon_glow * 0.44);

    // Subtle edge vignette so the center twilight glow breathes naturally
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

static RIOT_GRADIENT_TEXTURE: LazyLock<Arc<GpuiImage>> = LazyLock::new(|| {
    build_gradient_texture(640, 400, 0.052, 0x5249_4F54, sample_riot_rgb_linear)
});

static UNDER_GLOW_GRADIENT_TEXTURE: LazyLock<Arc<GpuiImage>> = LazyLock::new(|| {
    build_gradient_texture(640, 400, 0.062, 0x5547_4C57, sample_under_glow_rgb_linear)
});

fn riot_gradient_texture() -> Arc<GpuiImage> {
    Arc::clone(&RIOT_GRADIENT_TEXTURE)
}

fn under_glow_gradient_texture() -> Arc<GpuiImage> {
    Arc::clone(&UNDER_GLOW_GRADIENT_TEXTURE)
}

/// Translucent, grainy atmospheric gradient background (`Riot` or `Under Glow`) with gentle
/// breathing light drift and readability balance over macOS Liquid Glass.
pub fn render_ambient_agent_backdrop(
    phase: f32,
    is_streaming: bool,
    tokens: &ThemeTokens,
    style: AgentBackdropStyle,
    is_hero: bool,
) -> AnyElement {
    let is_dark = tokens.is_dark;
    let pal = PixelThemePalette::from_tokens(tokens);

    let gradient_layer = match style {
        AgentBackdropStyle::Riot | AgentBackdropStyle::UnderGlow => {
            let tex = if style == AgentBackdropStyle::Riot {
                riot_gradient_texture()
            } else {
                under_glow_gradient_texture()
            };
            let tex_opacity = if is_hero {
                if is_dark { 0.96 } else { 0.76 }
            } else if is_dark {
                0.20
            } else {
                0.14
            };
            Some(
                div()
                    .absolute()
                    .inset_0()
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

            match style {
                AgentBackdropStyle::MinimalGlass => {
                    window.paint_quad(fill(
                        bounds,
                        pal.veil.opacity(if is_dark { 0.28 } else { 0.34 }),
                    ));
                }
                AgentBackdropStyle::Riot | AgentBackdropStyle::UnderGlow => {
                    if is_hero {
                        // Gentle breathing sheen + soft readability veil so hero text and cards
                        // stay razor-sharp over vibrant gradient areas.
                        let breath = (phase * 0.45).sin() * 0.025;
                        let scrim = if is_dark {
                            rgb_hex(0x0B0816)
                        } else {
                            Hsla::white()
                        };
                        let scrim_mid = if style == AgentBackdropStyle::Riot {
                            if is_dark { 0.10 } else { 0.26 }
                        } else if is_dark {
                            0.08
                        } else {
                            0.20
                        };
                        window.paint_quad(fill(bounds, scrim.opacity(scrim_mid)));

                        // Soft subtle breathing highlight wash near top
                        let wash_h = (h * 0.48).clamp(180.0, 420.0);
                        let wash_col = if style == AgentBackdropStyle::Riot {
                            rgb_hex(0x172CED)
                        } else {
                            rgb_hex(0xF8CBD0)
                        };
                        window.paint_quad(fill(
                            Bounds::new(point(px(ox), px(oy)), size(px(w), px(wash_h))),
                            linear_gradient(
                                180.0,
                                linear_color_stop(wash_col.opacity((0.06 + breath).max(0.0)), 0.0),
                                linear_color_stop(wash_col.opacity(0.0), 1.0),
                            ),
                        ));
                    } else {
                        // Active chat mode: frosted glass readability veil over subtle ambient gradient
                        window.paint_quad(fill(
                            bounds,
                            pal.veil.opacity(if is_dark { 0.72 } else { 0.78 }),
                        ));
                    }
                }
            }

            // Continuous left-to-right theme-matched streaming shimmer beam (never reverses)
            if is_streaming {
                paint_streaming_shimmer_beam(bounds, phase, pal, 2.0, false, window);
            }
        },
    )
    .absolute()
    .inset_0();

    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(pal.veil.opacity(if is_dark { 0.22 } else { 0.26 }))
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

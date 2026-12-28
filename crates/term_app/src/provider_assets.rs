use gpui_kit::{
    AnyElement, AssetSource, Hsla, IntoElement, Result, SharedString, Styled, px, svg,
};
use std::borrow::Cow;

/// Unified TermEmu asset source: serves original TermEmu's 13 handcrafted monochrome
/// AI provider SVG brand marks (`icons/provider-*.svg`) alongside GPUI Kit's full
/// Lucide icon catalog (`gpui_kit::assets::AllAssets`).
pub struct TermEmuAssets;

impl AssetSource for TermEmuAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(svg_src) = load_provider_svg(path) {
            return Ok(Some(Cow::Borrowed(svg_src.as_bytes())));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::AllAssets.list(path)?;
        if path.is_empty() || path == "icons" || path == "icons/" {
            for name in PROVIDER_SVG_PATHS {
                paths.push(SharedString::from(*name));
            }
            paths.sort();
            paths.dedup();
        }
        Ok(paths)
    }
}

/// Resolves an AI provider slug or model identifier (`anthropic/claude-opus-4-6`,
/// `openai/gpt-5`, `openai-codex`, `google-ai-ultra/gemini-4-neon`, `deepseek`,
/// `xai/grok`, `github-copilot`, `amazon-bedrock`, `openrouter`, `ollama`,
/// `mistral`, `kimi`/`moonshot`) to its embedded monochrome SVG asset path.
pub fn provider_icon_path(provider_or_model: &str) -> &'static str {
    let lower = provider_or_model.trim().to_ascii_lowercase();
    // When a model identifier includes an explicit `provider/model` prefix,
    // match on the provider prefix so routed models (e.g. `heliumgo/gemini-*`
    // or `openrouter/google/gemini-*`) never impersonate the upstream brand.
    let target = lower
        .split_once('/')
        .map(|(prefix, _)| prefix.trim())
        .filter(|p| !p.is_empty())
        .unwrap_or(lower.as_str());
    if target.contains("anthropic") || target.contains("claude") {
        "icons/provider-anthropic.svg"
    } else if target.contains("codex") {
        "icons/provider-codex.svg"
    } else if target.contains("openai")
        || target.contains("gpt-")
        || target.starts_with("o1")
        || target.starts_with("o3")
        || target.starts_with("o4")
    {
        "icons/provider-openai.svg"
    } else if target.contains("google")
        || target.contains("vertex")
        || target.contains("gemini")
    {
        "icons/provider-google.svg"
    } else if target.contains("deepseek") {
        "icons/provider-deepseek.svg"
    } else if target.contains("xai") || target.contains("grok") {
        "icons/provider-xai.svg"
    } else if target.contains("copilot") || target.contains("github") {
        "icons/provider-copilot.svg"
    } else if target.contains("bedrock") || target.contains("amazon") || target.contains("aws") {
        "icons/provider-bedrock.svg"
    } else if target.contains("openrouter") {
        "icons/provider-openrouter.svg"
    } else if target.contains("ollama")
        || target.contains("lmstudio")
        || target.contains("local")
        || target.contains("mlx")
    {
        "icons/provider-ollama.svg"
    } else if target.contains("mistral") {
        "icons/provider-mistral.svg"
    } else if target.contains("kimi") || target.contains("moonshot") {
        "icons/provider-moonshot.svg"
    } else if target == "pi" {
        "icons/provider-pi.svg"
    } else {
        "icons/provider-generic.svg"
    }
}

/// Renders a crisp monochrome vector brand mark for the given provider/model id.
pub fn render_provider_svg(provider_or_model: &str, size_px: f32, color: Hsla) -> AnyElement {
    svg()
        .path(provider_icon_path(provider_or_model))
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
        .into_any_element()
}

/// Renders a crisp embedded monochrome destination brand SVG (Linear, GitHub, Figma, Notion, Slack, Google).
pub fn render_brand_svg_path(asset_path: &'static str, size_px: f32, color: Hsla) -> AnyElement {
    svg()
        .path(asset_path)
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
        .into_any_element()
}

const PROVIDER_SVG_PATHS: &[&str] = &[
    "icons/provider-anthropic.svg",
    "icons/provider-openai.svg",
    "icons/provider-codex.svg",
    "icons/provider-google.svg",
    "icons/provider-deepseek.svg",
    "icons/provider-xai.svg",
    "icons/provider-copilot.svg",
    "icons/provider-bedrock.svg",
    "icons/provider-openrouter.svg",
    "icons/provider-ollama.svg",
    "icons/provider-mistral.svg",
    "icons/provider-moonshot.svg",
    "icons/provider-pi.svg",
    "icons/provider-generic.svg",
    "icons/link-linear.svg",
    "icons/link-github.svg",
    "icons/link-figma.svg",
    "icons/link-notion.svg",
    "icons/link-slack.svg",
];

fn load_provider_svg(path: &str) -> Option<&'static str> {
    match path {
        "icons/provider-anthropic.svg" => Some(ICON_PROVIDER_ANTHROPIC),
        "icons/provider-openai.svg" => Some(ICON_PROVIDER_OPENAI),
        "icons/provider-codex.svg" => Some(ICON_PROVIDER_CODEX),
        "icons/provider-google.svg" => Some(ICON_PROVIDER_GOOGLE),
        "icons/provider-deepseek.svg" => Some(ICON_PROVIDER_DEEPSEEK),
        "icons/provider-xai.svg" => Some(ICON_PROVIDER_XAI),
        "icons/provider-copilot.svg" => Some(ICON_PROVIDER_COPILOT),
        "icons/provider-bedrock.svg" => Some(ICON_PROVIDER_BEDROCK),
        "icons/provider-openrouter.svg" => Some(ICON_PROVIDER_OPENROUTER),
        "icons/provider-ollama.svg" => Some(ICON_PROVIDER_OLLAMA),
        "icons/provider-mistral.svg" => Some(ICON_PROVIDER_MISTRAL),
        "icons/provider-moonshot.svg" => Some(ICON_PROVIDER_MOONSHOT),
        "icons/provider-pi.svg" => Some(ICON_PROVIDER_PI),
        "icons/provider-generic.svg" => Some(ICON_PROVIDER_GENERIC),
        "icons/link-linear.svg" => Some(ICON_LINK_LINEAR),
        "icons/link-github.svg" => Some(ICON_LINK_GITHUB),
        "icons/link-figma.svg" => Some(ICON_LINK_FIGMA),
        "icons/link-notion.svg" => Some(ICON_LINK_NOTION),
        "icons/link-slack.svg" => Some(ICON_LINK_SLACK),
        _ => None,
    }
}

// Claude / Anthropic starburst spark mark (24x24)
const ICON_PROVIDER_ANTHROPIC: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M12 2.2l1.15 6.45 4.45-4.75-2.65 5.95 6.35-1.45-5.65 3.3 5.95 2.6-6.45-.5 3.65 5.4-5.15-3.95.65 6.5L12 15.6l-2.3 6.15.65-6.5-5.15 3.95 3.65-5.4-6.45.5 5.95-2.6-5.65-3.3 6.35 1.45-2.65-5.95 4.45 4.75z"/></svg>"##;

// OpenAI interlocking 6-petal blossom knot (24x24)
const ICON_PROVIDER_OPENAI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M21.2 10.1a5.4 5.4 0 0 0-.47-4.46 5.5 5.5 0 0 0-5.92-2.64A5.44 5.44 0 0 0 10.7 1.2a5.5 5.5 0 0 0-5.24 3.81 5.44 5.44 0 0 0-3.64 2.64 5.5 5.5 0 0 0 .68 6.45 5.4 5.4 0 0 0 .47 4.46 5.5 5.5 0 0 0 5.92 2.64 5.44 5.44 0 0 0 4.11 1.8 5.5 5.5 0 0 0 5.24-3.81 5.44 5.44 0 0 0 3.64-2.64 5.5 5.5 0 0 0-.68-6.45zm-8.2 11.4a4.08 4.08 0 0 1-2.63-.95l.13-.07 4.37-2.52a.72.72 0 0 0 .36-.62v-6.16l1.85 1.07a.07.07 0 0 1 .04.05v5.1a4.11 4.11 0 0 1-4.12 4.1zm-8.84-3.78a4.08 4.08 0 0 1-.49-2.75l.13.08 4.37 2.52a.72.72 0 0 0 .72 0l5.34-3.08v2.13a.07.07 0 0 1-.03.06l-4.42 2.55a4.11 4.11 0 0 1-5.62-1.51zM3 8.15a4.08 4.08 0 0 1 2.14-1.8v5.2a.72.72 0 0 0 .36.62l5.34 3.08-1.85 1.07a.07.07 0 0 1-.07 0L4.5 13.77A4.11 4.11 0 0 1 3 8.15zm15.17 3.53-5.34-3.08 1.85-1.07a.07.07 0 0 1 .07 0l4.42 2.55a4.11 4.11 0 0 1-.64 7.42v-5.2a.72.72 0 0 0-.36-.62zm1.84-2.77-.13-.08-4.37-2.52a.72.72 0 0 0-.72 0L9.45 9.39V7.26a.07.07 0 0 1 .03-.06l4.42-2.55a4.11 4.11 0 0 1 6.11 4.26zm-11.55 3.8L6.61 11.64a.07.07 0 0 1-.04-.05V6.49a4.11 4.11 0 0 1 6.75-3.15l-.13.07-4.37 2.52a.72.72 0 0 0-.36.62v6.16zm1-2.16L12 9.18l2.54 1.46v2.92L12 15.02l-2.54-1.46v-2.92z"/></svg>"##;

// OpenAI Codex circular ring + inner terminal chevron (24x24)
const ICON_PROVIDER_CODEX: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9.2"/><path d="M8.5 9.5L11.3 12L8.5 14.5"/><line x1="12.7" y1="14.5" x2="15.8" y2="14.5"/></svg>"##;

// Google Gemini / Vertex 4-point curved diamond star (24x24)
const ICON_PROVIDER_GOOGLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M12 2C12.75 7.45 16.55 11.25 22 12C16.55 12.75 12.75 16.55 12 22C11.25 16.55 7.45 12.75 2 12C7.45 11.25 11.25 7.45 12 2Z"/></svg>"##;

// DeepSeek leaping whale silhouette (24x24)
const ICON_PROVIDER_DEEPSEEK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M21.2 8.2c-.8 1.5-2.1 2.2-3.4 2.4-.5-2.7-2.9-4.7-6.1-4.7-3.9 0-7.2 2.8-8.1 6.7-.5 2.2.3 4.8 2.4 6 2.5 1.5 6.4 1.4 9.5-.5 2.4-1.5 3.9-3.9 4.5-6.4 1-.4 1.9-1.4 2.1-2.7-.3-.4-.6-.7-.9-.8zM9.6 12.4a1.15 1.15 0 1 1 0-2.3 1.15 1.15 0 0 1 0 2.3z"/></svg>"##;

// xAI / Grok bold geometric diagonal slash-X mark (24x24)
const ICON_PROVIDER_XAI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M3.2 20.5L10.3 10.6L3.8 3.5H7.2L12.1 9L16.3 3.5H19.4L13.7 11.1L20.8 20.5H17.4L11.9 13.4L6.5 20.5H3.2Z"/></svg>"##;

// GitHub Copilot visor/goggles mark (24x24)
const ICON_PROVIDER_COPILOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 10.5C5 7.4 7.8 5.2 12 5.2C16.2 5.2 19 7.4 19 10.5V14.2C19 16.4 17.2 18 15 18H9C6.8 18 5 16.4 5 14.2V10.5Z"/><rect x="7.5" y="10.2" width="3.6" height="4.2" rx="1.6"/><rect x="12.9" y="10.2" width="3.6" height="4.2" rx="1.6"/><path d="M2.5 12.5V14.5"/><path d="M21.5 12.5V14.5"/></svg>"##;

// Amazon Bedrock isometric cube mark (24x24)
const ICON_PROVIDER_BEDROCK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 2.8 20.2 7.4 20.2 16.6 12 21.2 3.8 16.6 3.8 7.4 12 2.8"/><polyline points="3.8 7.4 12 12 20.2 7.4"/><line x1="12" y1="12" x2="12" y2="21.2"/></svg>"##;

// OpenRouter branching arrows mark (24x24)
const ICON_PROVIDER_OPENROUTER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12H8.5C10.5 12 11.5 10.8 12.8 8.8L14.5 6.5H20"/><polyline points="17 3.8 20.2 6.5 17 9.2"/><path d="M8.5 12C10.5 12 11.5 13.2 12.8 15.2L14.5 17.5H20"/><polyline points="17 14.8 20.2 17.5 17 20.2"/></svg>"##;

// Ollama llama head mark (24x24)
const ICON_PROVIDER_OLLAMA: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M7.5 9.5V4.5C7.5 3.6 8.6 3.3 9.2 4L10.8 6.5H13.2L14.8 4C15.4 3.3 16.5 3.6 16.5 4.5V9.5C17.9 10.6 18.8 12.3 18.8 14.2C18.8 17.6 15.8 20 12 20C8.2 20 5.2 17.6 5.2 14.2C5.2 12.3 6.1 10.6 7.5 9.5Z"/><circle cx="9.6" cy="13.2" r="0.9" fill="#000000"/><circle cx="14.4" cy="13.2" r="0.9" fill="#000000"/><path d="M10.8 16.1C11.4 16.7 12.6 16.7 13.2 16.1"/></svg>"##;

// Mistral geometric pixel-M mark (24x24)
const ICON_PROVIDER_MISTRAL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><rect x="3" y="4" width="3.6" height="3.2"/><rect x="17.4" y="4" width="3.6" height="3.2"/><rect x="3" y="7.6" width="7.2" height="3.2"/><rect x="13.8" y="7.6" width="7.2" height="3.2"/><rect x="3" y="11.2" width="18" height="3.2"/><rect x="3" y="14.8" width="3.6" height="3.2"/><rect x="10.2" y="14.8" width="3.6" height="3.2"/><rect x="17.4" y="14.8" width="3.6" height="3.2"/><rect x="3" y="18.4" width="5.4" height="2.6"/><rect x="15.6" y="18.4" width="5.4" height="2.6"/></svg>"##;

// Moonshot / Kimi crescent moon + star mark (24x24)
const ICON_PROVIDER_MOONSHOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M19.5 14.7A7.8 7.8 0 0 1 9.3 4.5a7.8 7.8 0 1 0 10.2 10.2z"/><circle cx="17.5" cy="6.5" r="1.6"/></svg>"##;

// Pi coding agent geometric pi mark (24x24)
const ICON_PROVIDER_PI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 7H19.5"/><path d="M9 7V17.5C9 18.6 8.3 19.3 7.3 19.5"/><path d="M15 7V16.8C15 18.2 15.9 19.2 17.2 19.2C18.1 19.2 18.8 18.7 19.2 18"/></svg>"##;

// Generic AI provider stacked layers mark (24x24)
const ICON_PROVIDER_GENERIC: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 7.8 12 12.6 3 7.8 12 3"/><polyline points="3 12.5 12 17.3 21 12.5"/><polyline points="3 17 12 21.8 21 17"/></svg>"##;

// Linear iconic diagonal-striped circle mark (24x24)
const ICON_LINK_LINEAR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M2.65 13.78a9.8 9.8 0 0 0 7.57 7.57L2.65 13.78zm-.36-3.01l10.94 10.94a9.8 9.8 0 0 0 2.02-.57L2.86 8.75a9.8 9.8 0 0 0-.57 2.02zm1.58-3.84l13.2 13.2a9.9 9.9 0 0 0 1.44-1.15L5.02 5.49a9.9 9.9 0 0 0-1.15 1.44zm2.68-2.61l13.13 13.13a9.8 9.8 0 0 0 .93-1.69L8.24 3.39a9.8 9.8 0 0 0-1.69.93zm4.19-1.97l10.91 10.91A9.8 9.8 0 0 0 10.74 2.35z"/></svg>"##;

// GitHub octocat silhouette mark (24x24)
const ICON_LINK_GITHUB: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M12 2C6.48 2 2 6.58 2 12.23c0 4.52 2.87 8.35 6.84 9.7.5.1.68-.22.68-.49 0-.24-.01-.88-.01-1.72-2.78.62-3.37-1.37-3.37-1.37-.45-1.18-1.11-1.5-1.11-1.5-.91-.64.07-.63.07-.63 1 .07 1.53 1.06 1.53 1.06.89 1.56 2.34 1.11 2.91.85.09-.66.35-1.11.63-1.37-2.22-.26-4.56-1.14-4.56-5.07 0-1.12.39-2.04 1.03-2.76-.1-.26-.45-1.3.1-2.71 0 0 .84-.27 2.75 1.05A9.36 9.36 0 0 1 12 6.84c.85 0 1.71.12 2.51.35 1.91-1.32 2.75-1.05 2.75-1.05.55 1.41.2 2.45.1 2.71.64.72 1.03 1.64 1.03 2.76 0 3.94-2.34 4.81-4.57 5.06.36.32.68.94.68 1.9 0 1.37-.01 2.48-.01 2.82 0 .27.18.59.69.49A10.22 10.22 0 0 0 22 12.23C22 6.58 17.52 2 12 2z"/></svg>"##;

// Figma 5-lobe mark (24x24)
const ICON_LINK_FIGMA: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 3h5a2.5 2.5 0 0 1 0 5h-5V3z"/><path d="M9.5 3h-1a2.5 2.5 0 0 0 0 5h1V3z"/><path d="M9.5 8h-1a2.5 2.5 0 0 0 0 5h1V8z"/><path d="M9.5 13h-1a2.5 2.5 0 1 0 2.5 2.5V13h-1.5z"/><circle cx="14.5" cy="10.5" r="2.5"/></svg>"##;

// Notion geometric N document mark (24x24)
const ICON_LINK_NOTION: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="3"/><path d="M8.5 16.5V7.5l7 9v-9"/></svg>"##;

// Slack hash-pinwheel mark (24x24)
const ICON_LINK_SLACK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="9" y1="3.5" x2="9" y2="20.5"/><line x1="15" y1="3.5" x2="15" y2="20.5"/><line x1="3.5" y1="9" x2="20.5" y2="9"/><line x1="3.5" y1="15" x2="20.5" y2="15"/></svg>"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_provider_brand_svgs_load_cleanly() {
        let samples = [
            "anthropic/claude-opus-4-6",
            "openai/gpt-5",
            "openai-codex",
            "google-ai-ultra/gemini-4-neon",
            "deepseek/deepseek-r1",
            "xai/grok-4",
            "github-copilot",
            "amazon-bedrock",
            "openrouter/auto",
            "ollama/qwen3",
            "mistral/large",
            "kimi/k2",
            "fireworks/custom",
        ];
        for sample in samples {
            let path = provider_icon_path(sample);
            let bytes = TermEmuAssets
                .load(path)
                .expect("asset load")
                .expect("provider svg present");
            let text = std::str::from_utf8(&bytes).expect("utf8 svg");
            assert!(
                text.starts_with("<svg") && text.ends_with("</svg>"),
                "invalid svg for {sample} at {path}"
            );
        }
        for path in [
            "icons/link-linear.svg",
            "icons/link-github.svg",
            "icons/link-figma.svg",
            "icons/link-notion.svg",
            "icons/link-slack.svg",
        ] {
            let bytes = TermEmuAssets
                .load(path)
                .expect("asset load")
                .expect("link brand svg present");
            let text = std::str::from_utf8(&bytes).expect("utf8 svg");
            assert!(
                text.starts_with("<svg") && text.ends_with("</svg>"),
                "invalid link svg at {path}"
            );
        }
    }

    #[test]
    fn provider_prefix_wins_over_model_family_name() {
        assert_eq!(
            provider_icon_path("google-vertex/gemini-4-neon"),
            "icons/provider-google.svg"
        );
        assert_eq!(
            provider_icon_path("heliumgo/gemini-4-neon"),
            "icons/provider-generic.svg"
        );
        assert_eq!(
            provider_icon_path("openrouter/google/gemini-2.5-pro"),
            "icons/provider-openrouter.svg"
        );
        assert_eq!(
            provider_icon_path("gemini-2.5-pro"),
            "icons/provider-google.svg"
        );
    }
}

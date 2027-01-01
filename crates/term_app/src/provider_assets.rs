use gpui_kit::{
    AnyElement, AssetSource, Hsla, IntoElement, Result, SharedString, Styled, px, svg,
};
use std::borrow::Cow;

/// Unified TermEmu asset source: serves official monochrome AI provider, agent,
/// and link destination SVG brand marks (`icons/provider-*.svg`, `icons/link-*.svg`)
/// alongside GPUI Kit's full Lucide icon catalog (`gpui_kit::assets::AllAssets`).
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

/// Resolves an AI agent/provider slug or model identifier (`omp`, `antigravity`,
/// `anthropic/claude-opus-4-6`, `openai/gpt-5`, `openai-codex`,
/// `google-ai-ultra/gemini-4-neon`, `deepseek`, `xai/grok`, `github-copilot`,
/// `amazon-bedrock`, `openrouter`, `ollama`, `mistral`, `kimi`/`moonshot`, `pi`)
/// to its embedded monochrome SVG asset path.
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
    if target == "emu" {
        "icons/provider-emu.svg"
    } else if target == "omp" || target == "oh-my-pi" || target.contains("oh-my-pi") {
        "icons/provider-omp.svg"
    } else if target == "antigravity" || target == "agy" || target.contains("antigravity") {
        "icons/provider-antigravity.svg"
    } else if target.contains("anthropic") || target.contains("claude") {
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
    "icons/provider-emu.svg",
    "icons/provider-omp.svg",
    "icons/provider-antigravity.svg",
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
        "icons/provider-emu.svg" => Some(ICON_PROVIDER_EMU),
        "icons/provider-omp.svg" => Some(ICON_PROVIDER_OMP),
        "icons/provider-antigravity.svg" => Some(ICON_PROVIDER_ANTIGRAVITY),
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

// TermEmu Emu first-party coding agent mark: crisp geometric stylized emu crest + terminal chevron
const ICON_PROVIDER_EMU: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M12 2.25c4.2 0 7.45 2.4 8.45 5.95.32 1.12-.52 2.15-1.68 2.15h-3.15c-.86 0-1.62.48-1.99 1.25l-.88 1.85a2.1 2.1 0 001.9 3.01h3.88c.98 0 1.66.96 1.32 1.88C18.58 21.1 15.55 22.5 12 22.5c-5.38 0-9.75-4.37-9.75-9.75S6.62 2.25 12 2.25zm-2.6 5.9a1.4 1.4 0 100 2.8 1.4 1.4 0 000-2.8zm-1.15 6.35l2.75 2.25-2.75 2.25 1.4 1.5 4.25-3.75-4.25-3.75-1.4 1.5z"/></svg>"##;

// Oh My Pi (OMP) official icon: Pi symbol with 2-prong plugin connector
// Source: github.com/can1357/oh-my-pi (assets/icon.svg, monochrome evenodd silhouette)
const ICON_PROVIDER_OMP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="4 -10 112 112" fill="#000000" fill-rule="evenodd"><path d="M12 8h96a2 2 0 012 2v8a2 2 0 01-2 2H12a2 2 0 01-2-2v-8a2 2 0 012-2zm6 3.5a2.5 2.5 0 100 5 2.5 2.5 0 000-5zm84 0a2.5 2.5 0 100 5 2.5 2.5 0 000-5z"/><rect x="25" y="20" width="12" height="62" rx="2"/><rect x="75" y="20" width="12" height="36"/><path d="M74 55h14a3 3 0 013 3v10a3 3 0 01-3 3H74a3 3 0 01-3-3V58a3 3 0 013-3zm3 4a1 1 0 00-1 1v6a1 1 0 001 1h1.5a1 1 0 001-1v-6a1 1 0 00-1-1H77zm6.5 0a1 1 0 00-1 1v6a1 1 0 001 1H85a1 1 0 001-1v-6a1 1 0 00-1-1h-1.5z"/></svg>"##;

// Google Antigravity official mark (source: lobehub/lobe-icons antigravity.svg)
const ICON_PROVIDER_ANTIGRAVITY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z"></path></svg>"##;

// Claude / Anthropic official starburst mark (source: lobehub/lobe-icons claude.svg)
const ICON_PROVIDER_ANTHROPIC: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M4.709 15.955l4.72-2.647.08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352.48-.321.686.06 1.52.103 2.278.158 1.652.097 2.449.255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008.656-.722.881.06.225.061.893.686 1.908 1.476 2.491 1.833.365.304.145-.103.019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 01-.104-.729L6.283.134 6.696 0l.996.134.42.364.62 1.414 1.002 2.229 1.555 3.03.456.898.243.832.091.255h.158V9.01l.128-1.706.237-2.095.23-2.695.08-.76.376-.91.747-.492.584.28.48.685-.067.444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242.985-1.306 1.652-2.064.73-.82.85-.904.547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36.073.11.188-.02 2.856-.606 1.543-.28 1.841-.315.833.388.091.395-.328.807-1.969.486-2.309.462-3.439.813-.042.03.049.061 1.549.146.662.036h1.622l3.02.225.79.522.474.638-.079.485-1.215.62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33.127.578-.322.455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444.649 2.345 3.521.122 1.08-.17.353-.608.213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14.08-.674 7.254-.316.37-.729.28-.607-.461-.322-.747.322-1.476.389-1.924.315-1.53.286-1.9.17-.632-.012-.042-.14.018-1.434 1.967-2.18 2.945-1.726 1.845-.414.164-.717-.37.067-.662.401-.589 2.388-3.036 1.44-1.882.93-1.086-.006-.158h-.055L4.132 18.56l-1.13.146-.487-.456.061-.746.231-.243 1.908-1.312-.006.006z"></path></svg>"##;

// OpenAI official interlocking blossom knot (source: lobehub/lobe-icons openai.svg)
const ICON_PROVIDER_OPENAI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z"></path></svg>"##;

// OpenAI Codex official blossom + terminal mark (source: lobehub/lobe-icons codex.svg)
const ICON_PROVIDER_CODEX: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path clip-rule="evenodd" d="M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z"></path></svg>"##;

// Google Gemini / Vertex official 4-point star (source: lobehub/lobe-icons gemini.svg)
const ICON_PROVIDER_GOOGLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M20.616 10.835a14.147 14.147 0 01-4.45-3.001 14.111 14.111 0 01-3.678-6.452.503.503 0 00-.975 0 14.134 14.134 0 01-3.679 6.452 14.155 14.155 0 01-4.45 3.001c-.65.28-1.318.505-2.002.678a.502.502 0 000 .975c.684.172 1.35.397 2.002.677a14.147 14.147 0 014.45 3.001 14.112 14.112 0 013.679 6.453.502.502 0 00.975 0c.172-.685.397-1.351.677-2.003a14.145 14.145 0 013.001-4.45 14.113 14.113 0 016.453-3.678.503.503 0 000-.975 13.245 13.245 0 01-2.003-.678z"></path></svg>"##;

// DeepSeek official whale silhouette (source: lobehub/lobe-icons deepseek.svg)
const ICON_PROVIDER_DEEPSEEK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M23.748 4.482c-.254-.124-.364.113-.512.234-.051.039-.094.09-.137.136-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.156-.708-.311-.955-.65-.172-.241-.219-.51-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.093.172.187.129.323-.082.28-.18.552-.266.833-.055.179-.137.217-.329.14a5.526 5.526 0 01-1.736-1.18c-.857-.828-1.631-1.742-2.597-2.458a11.365 11.365 0 00-.689-.471c-.985-.957.13-1.743.388-1.836.27-.098.093-.432-.779-.428-.872.004-1.67.295-2.687.684a3.055 3.055 0 01-.465.137 9.597 9.597 0 00-2.883-.102c-1.885.21-3.39 1.102-4.497 2.623C.082 8.606-.231 10.684.152 12.85c.403 2.284 1.569 4.175 3.36 5.653 1.858 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.133-.284 4.994-1.86.47.234.962.327 1.78.397.63.059 1.236-.03 1.705-.128.735-.156.684-.837.419-.961-2.155-1.004-1.682-.595-2.113-.926 1.096-1.296 2.746-2.642 3.392-7.003.05-.347.007-.565 0-.845-.004-.17.035-.237.23-.256a4.173 4.173 0 001.545-.475c1.396-.763 1.96-2.015 2.093-3.517.02-.23-.004-.467-.247-.588zM11.581 18c-2.089-1.642-3.102-2.183-3.52-2.16-.392.024-.321.471-.235.763.09.288.207.486.371.739.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.167-1.361-.802-2.5-1.86-3.301-3.307-.774-1.393-1.224-2.887-1.298-4.482-.02-.386.093-.522.477-.592a4.696 4.696 0 011.529-.039c2.132.312 3.946 1.265 5.468 2.774.868.86 1.525 1.887 2.202 2.891.72 1.066 1.494 2.082 2.48 2.914.348.292.625.514.891.677-.802.09-2.14.11-3.054-.614zm1-6.44a.306.306 0 01.415-.287.302.302 0 01.2.288.306.306 0 01-.31.307.303.303 0 01-.304-.308zm3.11 1.596c-.2.081-.399.151-.59.16a1.245 1.245 0 01-.798-.254c-.274-.23-.47-.358-.552-.758a1.73 1.73 0 01.016-.588c.07-.327-.008-.537-.239-.727-.187-.156-.426-.199-.688-.199a.559.559 0 01-.254-.078c-.11-.054-.2-.19-.114-.358.028-.054.16-.186.192-.21.356-.202.767-.136 1.146.016.352.144.618.408 1.001.782.391.451.462.576.685.914.176.265.336.537.445.848.067.195-.019.354-.25.452z"></path></svg>"##;

// xAI / Grok official orbital slash mark (source: lobehub/lobe-icons grok.svg)
const ICON_PROVIDER_XAI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M9.27 15.29l7.978-5.897c.391-.29.95-.177 1.137.272.98 2.369.542 5.215-1.41 7.169-1.951 1.954-4.667 2.382-7.149 1.406l-2.711 1.257c3.889 2.661 8.611 2.003 11.562-.953 2.341-2.344 3.066-5.539 2.388-8.42l.006.007c-.983-4.232.242-5.924 2.75-9.383.06-.082.12-.164.179-.248l-3.301 3.305v-.01L9.267 15.292M7.623 16.723c-2.792-2.67-2.31-6.801.071-9.184 1.761-1.763 4.647-2.483 7.166-1.425l2.705-1.25a7.808 7.808 0 00-1.829-1A8.975 8.975 0 005.984 5.83c-2.533 2.536-3.33 6.436-1.962 9.764 1.022 2.487-.653 4.246-2.34 6.022-.599.63-1.199 1.259-1.682 1.925l7.62-6.815"></path></svg>"##;

// GitHub Copilot official visor mark (source: lobehub/lobe-icons githubcopilot.svg)
const ICON_PROVIDER_COPILOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M19.245 5.364c1.322 1.36 1.877 3.216 2.11 5.817.622 0 1.2.135 1.592.654l.73.964c.21.278.323.61.323.955v2.62c0 .339-.173.669-.453.868C20.239 19.602 16.157 21.5 12 21.5c-4.6 0-9.205-2.583-11.547-4.258-.28-.2-.452-.53-.453-.868v-2.62c0-.345.113-.679.321-.956l.73-.963c.392-.517.974-.654 1.593-.654l.029-.297c.25-2.446.81-4.213 2.082-5.52 2.461-2.54 5.71-2.851 7.146-2.864h.198c1.436.013 4.685.323 7.146 2.864zm-7.244 4.328c-.284 0-.613.016-.962.05-.123.447-.305.85-.57 1.108-1.05 1.023-2.316 1.18-2.994 1.18-.638 0-1.306-.13-1.851-.464-.516.165-1.012.403-1.044.996a65.882 65.882 0 00-.063 2.884l-.002.48c-.002.563-.005 1.126-.013 1.69.002.326.204.63.51.765 2.482 1.102 4.83 1.657 6.99 1.657 2.156 0 4.504-.555 6.985-1.657a.854.854 0 00.51-.766c.03-1.682.006-3.372-.076-5.053-.031-.596-.528-.83-1.046-.996-.546.333-1.212.464-1.85.464-.677 0-1.942-.157-2.993-1.18-.266-.258-.447-.661-.57-1.108-.32-.032-.64-.049-.96-.05zm-2.525 4.013c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951zm5 0c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951zM7.635 5.087c-1.05.102-1.935.438-2.385.906-.975 1.037-.765 3.668-.21 4.224.405.394 1.17.657 1.995.657h.09c.649-.013 1.785-.176 2.73-1.11.435-.41.705-1.433.675-2.47-.03-.834-.27-1.52-.63-1.813-.39-.336-1.275-.482-2.265-.394zm6.465.394c-.36.292-.6.98-.63 1.813-.03 1.037.24 2.06.675 2.47.968.957 2.136 1.104 2.776 1.11h.044c.825 0 1.59-.263 1.995-.657.555-.556.765-3.187-.21-4.224-.45-.468-1.335-.804-2.385-.906-.99-.088-1.875.058-2.265.394zM12 7.615c-.24 0-.525.015-.84.044.03.16.045.336.06.526l-.001.159a2.94 2.94 0 01-.014.25c.225-.022.425-.027.612-.028h.366c.187 0 .387.006.612.028-.015-.146-.015-.277-.015-.409.015-.19.03-.365.06-.526a9.29 9.29 0 00-.84-.044z"></path></svg>"##;

// Amazon Bedrock official mark (source: lobehub/lobe-icons bedrock.svg)
const ICON_PROVIDER_BEDROCK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M13.05 15.513h3.08c.214 0 .389.177.389.394v1.82a1.704 1.704 0 011.296 1.661c0 .943-.755 1.708-1.685 1.708-.931 0-1.686-.765-1.686-1.708 0-.807.554-1.484 1.297-1.662v-1.425h-2.69v4.663a.395.395 0 01-.188.338l-2.69 1.641a.385.385 0 01-.405-.002l-4.926-3.086a.395.395 0 01-.185-.336V16.3L2.196 14.87A.395.395 0 012 14.555L2 14.528V9.406c0-.14.073-.27.192-.34l2.465-1.462V4.448c0-.129.062-.249.165-.322l.021-.014L9.77 1.058a.385.385 0 01.407 0l2.69 1.675a.395.395 0 01.185.336V7.6h3.856V5.683a1.704 1.704 0 01-1.296-1.662c0-.943.755-1.708 1.685-1.708.931 0 1.685.765 1.685 1.708 0 .807-.553 1.484-1.296 1.662v2.311a.391.391 0 01-.389.394h-4.245v1.806h6.624a1.69 1.69 0 011.64-1.313c.93 0 1.685.764 1.685 1.707 0 .943-.754 1.708-1.685 1.708a1.69 1.69 0 01-1.64-1.314H13.05v1.937h4.953l.915 1.18a1.66 1.66 0 01.84-.227c.931 0 1.685.764 1.685 1.707 0 .943-.754 1.708-1.685 1.708-.93 0-1.685-.765-1.685-1.708 0-.346.102-.668.276-.937l-.724-.935H13.05v1.806zM9.973 1.856L7.93 3.122V6.09h-.778V3.604L5.435 4.669v2.945l2.11 1.36L9.712 7.61V5.334h.778V7.83c0 .136-.07.263-.184.335L7.963 9.638v2.081l1.422 1.009-.446.646-1.406-.998-1.53 1.005-.423-.66 1.605-1.055v-1.99L5.038 8.29l-2.26 1.34v1.676l1.972-1.189.398.677-2.37 1.429V14.3l2.166 1.258 2.27-1.368.397.677-2.176 1.311V19.3l1.876 1.175 2.365-1.426.398.678-2.017 1.216 1.918 1.201 2.298-1.403v-5.78l-4.758 2.893-.4-.675 5.158-3.136V3.289L9.972 1.856zM16.13 18.47a.913.913 0 00-.908.92c0 .507.406.918.908.918a.913.913 0 00.907-.919.913.913 0 00-.907-.92zm3.63-3.81a.913.913 0 00-.908.92c0 .508.406.92.907.92a.913.913 0 00.908-.92.913.913 0 00-.908-.92zm1.555-4.99a.913.913 0 00-.908.92c0 .507.407.918.908.918a.913.913 0 00.907-.919.913.913 0 00-.907-.92zM17.296 3.1a.913.913 0 00-.907.92c0 .508.406.92.907.92a.913.913 0 00.908-.92.913.913 0 00-.908-.92z"></path></svg>"##;

// OpenRouter official mark (source: lobehub/lobe-icons openrouter.svg)
const ICON_PROVIDER_OPENROUTER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M18.654 3.87a5.087 5.087 0 110 10.174L23.7 19.09c.64.641.187 1.737-.72 1.737H8.48a8.479 8.479 0 010-16.958h10.175zM8.479 7.26a5.087 5.087 0 100 10.176 5.087 5.087 0 000-10.175z"></path></svg>"##;

// Ollama official llama mark (source: lobehub/lobe-icons ollama.svg)
const ICON_PROVIDER_OLLAMA: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M7.905 1.09c.216.085.411.225.588.41.295.306.544.744.734 1.263.191.522.315 1.1.362 1.68a5.054 5.054 0 012.049-.636l.051-.004c.87-.07 1.73.087 2.48.474.101.053.2.11.297.17.05-.569.172-1.134.36-1.644.19-.52.439-.957.733-1.264a1.67 1.67 0 01.589-.41c.257-.1.53-.118.796-.042.401.114.745.368 1.016.737.248.337.434.769.561 1.287.23.934.27 2.163.115 3.645l.053.04.026.019c.757.576 1.284 1.397 1.563 2.35.435 1.487.216 3.155-.534 4.088l-.018.021.002.003c.417.762.67 1.567.724 2.4l.002.03c.064 1.065-.2 2.137-.814 3.19l-.007.01.01.024c.472 1.157.62 2.322.438 3.486l-.006.039a.651.651 0 01-.747.536.648.648 0 01-.54-.742c.167-1.033.01-2.069-.48-3.123a.643.643 0 01.04-.617l.004-.006c.604-.924.854-1.83.8-2.72-.046-.779-.325-1.544-.8-2.273a.644.644 0 01.18-.886l.009-.006c.243-.159.467-.565.58-1.12a4.229 4.229 0 00-.095-1.974c-.205-.7-.58-1.284-1.105-1.683-.595-.454-1.383-.673-2.38-.61a.653.653 0 01-.632-.371c-.314-.665-.772-1.141-1.343-1.436a3.288 3.288 0 00-1.772-.332c-1.245.099-2.343.801-2.67 1.686a.652.652 0 01-.61.425c-1.067.002-1.893.252-2.497.703-.522.39-.878.935-1.066 1.588a4.07 4.07 0 00-.068 1.886c.112.558.331 1.02.582 1.269l.008.007c.212.207.257.53.109.785-.36.622-.629 1.549-.673 2.44-.05 1.018.186 1.902.719 2.536l.016.019a.643.643 0 01.095.69c-.576 1.236-.753 2.252-.562 3.052a.652.652 0 01-1.269.298c-.243-1.018-.078-2.184.473-3.498l.014-.035-.008-.012a4.339 4.339 0 01-.598-1.309l-.005-.019a5.764 5.764 0 01-.177-1.785c.044-.91.278-1.842.622-2.59l.012-.026-.002-.002c-.293-.418-.51-.953-.63-1.545l-.005-.024a5.352 5.352 0 01.093-2.49c.262-.915.777-1.701 1.536-2.269.06-.045.123-.09.186-.132-.159-1.493-.119-2.73.112-3.67.127-.518.314-.95.562-1.287.27-.368.614-.622 1.015-.737.266-.076.54-.059.797.042zm4.116 9.09c.936 0 1.8.313 2.446.855.63.527 1.005 1.235 1.005 1.94 0 .888-.406 1.58-1.133 2.022-.62.375-1.451.557-2.403.557-1.009 0-1.871-.259-2.493-.734-.617-.47-.963-1.13-.963-1.845 0-.707.398-1.417 1.056-1.946.668-.537 1.55-.849 2.485-.849zm0 .896a3.07 3.07 0 00-1.916.65c-.461.37-.722.835-.722 1.25 0 .428.21.829.61 1.134.455.347 1.124.548 1.943.548.799 0 1.473-.147 1.932-.426.463-.28.7-.686.7-1.257 0-.423-.246-.89-.683-1.256-.484-.405-1.14-.643-1.864-.643zm.662 1.21l.004.004c.12.151.095.37-.056.49l-.292.23v.446a.375.375 0 01-.376.373.375.375 0 01-.376-.373v-.46l-.271-.218a.347.347 0 01-.052-.49.353.353 0 01.494-.051l.215.172.22-.174a.353.353 0 01.49.051zm-5.04-1.919c.478 0 .867.39.867.871a.87.87 0 01-.868.871.87.87 0 01-.867-.87.87.87 0 01.867-.872zm8.706 0c.48 0 .868.39.868.871a.87.87 0 01-.868.871.87.87 0 01-.867-.87.87.87 0 01.867-.872zM7.44 2.3l-.003.002a.659.659 0 00-.285.238l-.005.006c-.138.189-.258.467-.348.832-.17.692-.216 1.631-.124 2.782.43-.128.899-.208 1.404-.237l.01-.001.019-.034c.046-.082.095-.161.148-.239.123-.771.022-1.692-.253-2.444-.134-.364-.297-.65-.453-.813a.628.628 0 00-.107-.09L7.44 2.3zm9.174.04l-.002.001a.628.628 0 00-.107.09c-.156.163-.32.45-.453.814-.29.794-.387 1.776-.23 2.572l.058.097.008.014h.03a5.184 5.184 0 011.466.212c.086-1.124.038-2.043-.128-2.722-.09-.365-.21-.643-.349-.832l-.004-.006a.659.659 0 00-.285-.239h-.004z"></path></svg>"##;

// Mistral official geometric pixel-M mark (source: lobehub/lobe-icons mistral.svg)
const ICON_PROVIDER_MISTRAL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path clip-rule="evenodd" d="M3.428 3.4h3.429v3.428h3.429v3.429h-.002 3.431V6.828h3.427V3.4h3.43v13.714H24v3.429H13.714v-3.428h-3.428v-3.429h-3.43v3.428h3.43v3.429H0v-3.429h3.428V3.4zm10.286 13.715h3.428v-3.429h-3.427v3.429z"></path></svg>"##;

// Moonshot / Kimi official K-dot mark (source: lobehub/lobe-icons kimi.svg)
const ICON_PROVIDER_MOONSHOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" fill-rule="evenodd"><path d="M21.846 0a1.923 1.923 0 110 3.846H20.15a.226.226 0 01-.227-.226V1.923C19.923.861 20.784 0 21.846 0z"></path><path d="M11.065 11.199l7.257-7.2c.137-.136.06-.41-.116-.41H14.3a.164.164 0 00-.117.051l-7.82 7.756c-.122.12-.302.013-.302-.179V3.82c0-.127-.083-.23-.185-.23H3.186c-.103 0-.186.103-.186.23V19.77c0 .128.083.23.186.23h2.69c.103 0 .186-.102.186-.23v-3.25c0-.069.025-.135.069-.178l2.424-2.406a.158.158 0 01.205-.023l6.484 4.772a7.677 7.677 0 003.453 1.283c.108.012.2-.095.2-.23v-3.06c0-.117-.07-.212-.164-.227a5.028 5.028 0 01-2.027-.807l-5.613-4.064c-.117-.078-.132-.279-.028-.381z"></path></svg>"##;

// Pi coding agent official geometric mark (source: github.com/badlogic/pi-mono pi-logo.svg)
const ICON_PROVIDER_PI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="-40 -40 640 640" fill="#000000"><path d="M408 0v268H292V128H0V0h408z"/><path d="M128 560H0V152h128v140h140v128H128v140z"/><path d="M560 560H432V292h128v268z"/></svg>"##;

// Generic AI provider stacked layers mark (24x24)
const ICON_PROVIDER_GENERIC: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 7.8 12 12.6 3 7.8 12 3"/><polyline points="3 12.5 12 17.3 21 12.5"/><polyline points="3 17 12 21.8 21 17"/></svg>"##;

// Linear official diagonal-striped circle mark (source: simple-icons linear.svg)
const ICON_LINK_LINEAR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M2.886 4.18A11.982 11.982 0 0 1 11.99 0C18.624 0 24 5.376 24 12.009c0 3.64-1.62 6.903-4.18 9.105L2.887 4.18ZM1.817 5.626l16.556 16.556c-.524.33-1.075.62-1.65.866L.951 7.277c.247-.575.537-1.126.866-1.65ZM.322 9.163l14.515 14.515c-.71.172-1.443.282-2.195.322L0 11.358a12 12 0 0 1 .322-2.195Zm-.17 4.862 9.823 9.824a12.02 12.02 0 0 1-9.824-9.824Z"/></svg>"##;

// GitHub official octocat silhouette mark (source: simple-icons github.svg)
const ICON_LINK_GITHUB: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12"/></svg>"##;

// Figma official 5-lobe mark (source: simple-icons figma.svg)
const ICON_LINK_FIGMA: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M15.852 8.981h-4.588V0h4.588c2.476 0 4.49 2.014 4.49 4.49s-2.014 4.491-4.49 4.491zM12.735 7.51h3.117c1.665 0 3.019-1.355 3.019-3.019s-1.355-3.019-3.019-3.019h-3.117V7.51zm0 1.471H8.148c-2.476 0-4.49-2.014-4.49-4.49S5.672 0 8.148 0h4.588v8.981zm-4.587-7.51c-1.665 0-3.019 1.355-3.019 3.019s1.354 3.02 3.019 3.02h3.117V1.471H8.148zm4.587 15.019H8.148c-2.476 0-4.49-2.014-4.49-4.49s2.014-4.49 4.49-4.49h4.588v8.98zM8.148 8.981c-1.665 0-3.019 1.355-3.019 3.019s1.355 3.019 3.019 3.019h3.117V8.981H8.148zM8.172 24c-2.489 0-4.515-2.014-4.515-4.49s2.014-4.49 4.49-4.49h4.588v4.441c0 2.503-2.047 4.539-4.563 4.539zm-.024-7.51a3.023 3.023 0 0 0-3.019 3.019c0 1.665 1.365 3.019 3.044 3.019 1.705 0 3.093-1.376 3.093-3.068v-2.97H8.148zm7.704 0h-.098c-2.476 0-4.49-2.014-4.49-4.49s2.014-4.49 4.49-4.49h.098c2.476 0 4.49 2.014 4.49 4.49s-2.014 4.49-4.49 4.49zm-.097-7.509c-1.665 0-3.019 1.355-3.019 3.019s1.355 3.019 3.019 3.019h.098c1.665 0 3.019-1.355 3.019-3.019s-1.355-3.019-3.019-3.019h-.098z"/></svg>"##;

// Notion official cube-N mark (source: simple-icons notion.svg)
const ICON_LINK_NOTION: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M4.459 4.208c.746.606 1.026.56 2.428.466l13.215-.793c.28 0 .047-.28-.046-.326L17.86 1.968c-.42-.326-.981-.7-2.055-.607L3.01 2.295c-.466.046-.56.28-.374.466zm.793 3.08v13.904c0 .747.373 1.027 1.214.98l14.523-.84c.841-.046.935-.56.935-1.167V6.354c0-.606-.233-.933-.748-.887l-15.177.887c-.56.047-.747.327-.747.933zm14.337.745c.093.42 0 .84-.42.888l-.7.14v10.264c-.608.327-1.168.514-1.635.514-.748 0-.935-.234-1.495-.933l-4.577-7.186v6.952L12.21 19s0 .84-1.168.84l-3.222.186c-.093-.186 0-.653.327-.746l.84-.233V9.854L7.822 9.76c-.094-.42.14-1.026.793-1.073l3.456-.233 4.764 7.279v-6.44l-1.215-.139c-.093-.514.28-.887.747-.933zM1.936 1.035l13.31-.98c1.634-.14 2.055-.047 3.082.7l4.249 2.986c.7.513.934.653.934 1.213v16.378c0 1.026-.373 1.634-1.68 1.726l-15.458.934c-.98.047-1.448-.093-1.962-.747l-3.129-4.06c-.56-.747-.793-1.306-.793-1.96V2.667c0-.839.374-1.54 1.447-1.632z"/></svg>"##;

// Slack official hash-pinwheel mark (source: simple-icons slack.svg)
const ICON_LINK_SLACK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M5.042 15.165a2.53 2.53 0 0 1-2.52 2.523A2.53 2.53 0 0 1 0 15.165a2.527 2.527 0 0 1 2.522-2.52h2.52zm1.271 0a2.527 2.527 0 0 1 2.521-2.52a2.527 2.527 0 0 1 2.521 2.52v6.313A2.53 2.53 0 0 1 8.834 24a2.53 2.53 0 0 1-2.521-2.522zM8.834 5.042a2.53 2.53 0 0 1-2.521-2.52A2.53 2.53 0 0 1 8.834 0a2.53 2.53 0 0 1 2.521 2.522v2.52zm0 1.271a2.53 2.53 0 0 1 2.521 2.521a2.53 2.53 0 0 1-2.521 2.521H2.522A2.53 2.53 0 0 1 0 8.834a2.53 2.53 0 0 1 2.522-2.521zm10.122 2.521a2.53 2.53 0 0 1 2.522-2.521A2.53 2.53 0 0 1 24 8.834a2.53 2.53 0 0 1-2.522 2.521h-2.522zm-1.268 0a2.53 2.53 0 0 1-2.523 2.521a2.527 2.527 0 0 1-2.52-2.521V2.522A2.527 2.527 0 0 1 15.165 0a2.53 2.53 0 0 1 2.523 2.522zm-2.523 10.122a2.53 2.53 0 0 1 2.523 2.522A2.53 2.53 0 0 1 15.165 24a2.527 2.527 0 0 1-2.52-2.522v-2.522zm0-1.268a2.527 2.527 0 0 1-2.52-2.523a2.526 2.526 0 0 1 2.52-2.52h6.313A2.527 2.527 0 0 1 24 15.165a2.53 2.53 0 0 1-2.522 2.523z"/></svg>"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_provider_brand_svgs_load_cleanly() {
        let samples = [
            "emu",
            "omp",
            "oh-my-pi",
            "antigravity",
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
            "pi",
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
        assert_eq!(provider_icon_path("emu"), "icons/provider-emu.svg");
        assert_eq!(provider_icon_path("omp"), "icons/provider-omp.svg");
        assert_eq!(provider_icon_path("oh-my-pi"), "icons/provider-omp.svg");
        assert_eq!(
            provider_icon_path("antigravity"),
            "icons/provider-antigravity.svg"
        );
        assert_eq!(provider_icon_path("pi"), "icons/provider-pi.svg");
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

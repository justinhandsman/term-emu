use super::{RenderMode, escape_js_string};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CanvasDocument {
    pub signature: u64,
    pub revision: u64,
    pub mode: RenderMode,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CanvasInput<'a> {
    Ready,
    Focus,
    Select(Option<&'a str>),
    Escape,
    Frame,
}

impl<'a> CanvasInput<'a> {
    pub fn parse(message: &'a str) -> Option<(u64, Self)> {
        let (signature, input) = message.split_once(':')?;
        let input = match input {
            "ready" => Self::Ready,
            "focus" => Self::Focus,
            "select" => Self::Select(None),
            "escape" => Self::Escape,
            "frame" => Self::Frame,
            _ => Self::Select(Some(input.strip_prefix("select:").filter(|id| !id.is_empty())?)),
        };
        Some((signature.parse().ok()?, input))
    }
}

pub(super) fn set_layer_script(signature: u64, layer_id: Option<&str>) -> String {
    let layer = escape_js_string(layer_id.unwrap_or(""));
    format!(r#"window.studioHighlight?.("{signature}", "{layer}")"#)
}

/// Runs only in the opaque-origin artboard frame; the preview CSP blocks author scripts.
pub(super) fn frame_bootstrap(signature: u64, select: bool, accent: &str) -> String {
    format!(
        r#"(() => {{
    const signature = "{signature}";
    const select = {select};
    const send = (input) => parent.postMessage({{signature, input}}, '*');
    const marker = 'data-studio-layer';
    let highlight, previous;
    function showLayer(id) {{
        if (!select) return;
        const next = id ? document.querySelector(`[${{marker}}="${{CSS.escape(id)}}"]`) : null;
        if (next === highlight) return;
        if (highlight) {{
            if (previous === null) highlight.removeAttribute('style');
            else highlight.setAttribute('style', previous);
        }}
        highlight = next;
        if (!highlight) return;
        previous = highlight.getAttribute('style');
        highlight.style.setProperty('outline', '2px solid {accent}', 'important');
        highlight.style.setProperty('outline-offset', '2px', 'important');
        highlight.scrollIntoView({{block: 'nearest', inline: 'nearest'}});
    }}
    addEventListener('message', (event) => {{
        if (event.source === parent && event.data?.signature === signature && typeof event.data.layer === 'string') {{
            showLayer(event.data.layer);
        }}
    }});
    addEventListener('pointerdown', (event) => {{
        if (!event.isTrusted) return;
        if (select && event.button === 0) event.preventDefault();
        if (!select) send('focus');
    }}, true);
    addEventListener('click', (event) => {{
        if (!event.isTrusted) return;
        const element = event.target instanceof Element ? event.target : null;
        if (select) {{
            event.preventDefault();
            const id = element?.closest(`[${{marker}}]`)?.getAttribute(marker);
            send(id ? 'select:' + id : 'select');
        }} else {{
            const link = element?.closest('a[href], area[href], a[*|href]');
            const href = link?.getAttribute('href');
            if (link && !href?.startsWith('#')) event.preventDefault();
        }}
    }}, true);
    addEventListener('keydown', (event) => {{
        if (!event.isTrusted) return;
        const editing = event.target.closest?.('input, textarea, select, [contenteditable]');
        if (select && editing && event.key !== 'Tab') event.preventDefault();
        if (event.isComposing || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        if (event.key === 'Escape') {{
            event.preventDefault();
            send('escape');
        }} else if (event.key === 'f' && (select || !editing)) {{
            event.preventDefault();
            send('frame');
        }}
    }}, true);
    addEventListener('DOMContentLoaded', () => send('ready'), {{once: true}});
}})();"#
    )
}

/// The trusted top-level wrapper is the only frame allowed to speak to the native bridge.
pub(super) fn wrapper_bridge(signature: u64, layer_id: Option<&str>) -> String {
    let layer = escape_js_string(layer_id.unwrap_or(""));
    format!(
        r#"(() => {{
    const signature = "{signature}";
    const iframe = document.getElementById('studio-artboard');
    let layer = "{layer}";
    const send = (input) => window.webkit?.messageHandlers?.studio?.postMessage(signature + ':' + input);
    const sendLayer = () => iframe?.contentWindow?.postMessage({{signature, layer}}, '*');
    window.studioHighlight = (documentId, id) => {{
        if (documentId !== signature) return;
        layer = id;
        sendLayer();
    }};
    addEventListener('message', (event) => {{
        if (event.source !== iframe?.contentWindow || event.data?.signature !== signature) return;
        const input = event.data.input;
        if (input === 'ready') sendLayer();
        if (typeof input === 'string') send(input);
    }});
    addEventListener('click', (event) => {{
        if (event.isTrusted) send('select');
    }});
    addEventListener('keydown', (event) => {{
        if (!event.isTrusted || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
        if (event.key === 'Escape' || event.key === 'f') {{
            event.preventDefault();
            send(event.key === 'Escape' ? 'escape' : 'frame');
        }}
    }});
}})();"#
    )
}

#[cfg(test)]
mod tests {
    use super::CanvasInput;

    #[test]
    fn canvas_selection_keeps_the_exact_layer_id() {
        assert_eq!(CanvasInput::parse("23:select:button:2"), Some((23, CanvasInput::Select(Some("button:2")))));
        assert_eq!(CanvasInput::parse("23:select"), Some((23, CanvasInput::Select(None))));
        assert!(CanvasInput::parse("23:select:").is_none());
        assert!(CanvasInput::parse("not-a-document:frame").is_none());
    }
}

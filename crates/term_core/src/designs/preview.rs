use super::{find_closing_tag_ci, html_attributes, is_raw_text_tag, next_html_tag};
use std::fmt::Write;
use uuid::Uuid;

/// Builds an offline preview document. Render it in a sandboxed iframe and block
/// frame navigation in the host; CSP controls resource loads, not link navigation.
pub fn offline_preview_html(raw: &str) -> String {
    build_preview(raw, None)
}

/// Like [`offline_preview_html`], but permits a single Studio-owned bootstrap.
/// `trusted_script` is the body of the inline script, never artboard source.
pub fn offline_preview_html_with_script(raw: &str, trusted_script: &str) -> String {
    build_preview(raw, Some(trusted_script))
}

fn build_preview(raw: &str, trusted_script: Option<&str>) -> String {
    let mut preview = String::with_capacity(raw.len() + 512 + trusted_script.map_or(0, str::len));
    let policy_at = preview_policy_position(raw);
    preview.push_str(&raw[..policy_at]);
    preview.push_str(concat!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; ",
        "style-src 'unsafe-inline'; img-src data: blob:; font-src data: blob:; ",
        "media-src data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; ",
        "base-uri 'none'; form-action 'none'; script-src ",
    ));
    let nonce = trusted_script.map(|_| Uuid::new_v4().simple());
    if let Some(nonce) = &nonce {
        let _ = write!(preview, "'nonce-{nonce}'");
    } else {
        preview.push_str("'none'");
    }
    preview.push_str("\"><meta http-equiv=\"X-DNS-Prefetch-Control\" content=\"off\">");
    if let (Some(script), Some(nonce)) = (trusted_script, nonce) {
        let _ = write!(preview, "<script nonce=\"{nonce}\">{script}</script>");
    }

    // Resource hints and redirects aren't consistently covered by a meta CSP.
    // Do not remove lookalike text from inside quoted attributes or raw-text tags.
    let lower = raw.to_ascii_lowercase();
    let mut copy_from = policy_at;
    let mut cursor = policy_at;
    while let Some(tag) = next_html_tag(&lower, cursor) {
        cursor = tag.end + 1;
        if tag.closing {
            continue;
        }
        match tag.name {
            "plaintext" => break,
            name if name != "noscript" && is_raw_text_tag(name) => {
                let Some((_, after_close)) = find_closing_tag_ci(&lower, cursor, tag.name) else {
                    break;
                };
                cursor = after_close;
                continue;
            }
            "meta" => {
                if !html_attributes(&raw[tag.name_end..tag.end])
                    .any(|(_, _, name, _)| name.eq_ignore_ascii_case("http-equiv"))
                {
                    continue;
                }
            }
            "link" | "base" => {}
            _ => continue,
        }
        preview.push_str(&raw[copy_from..tag.start]);
        copy_from = cursor;
    }
    preview.push_str(&raw[copy_from..]);
    preview
}

fn preview_policy_position(raw: &str) -> usize {
    let bom = raw
        .strip_prefix('\u{feff}')
        .map_or(0, |_| '\u{feff}'.len_utf8());
    let mut start = raw[bom..].trim_ascii_start();
    while let Some(comment) = start.strip_prefix("<!--") {
        let Some((body, rest)) = comment.split_once("-->") else {
            return bom;
        };
        // Malformed comments can terminate early in WebKit. Never skip over
        // a possible active tag before installing the policy.
        if body.starts_with('>')
            || body.starts_with("->")
            || body.contains("--!>")
            || body.contains("<!--")
        {
            return bom;
        }
        start = rest.trim_ascii_start();
    }
    // Keep normal HTML5 documents in standards mode, but don't delay the policy
    // for quoted declarations, malformed tags, or anything with active content.
    if let Some((declaration, _)) = start.split_once('>') {
        let mut words = declaration.split_ascii_whitespace();
        if words
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("<!doctype"))
            && words.next().is_some_and(|s| s.eq_ignore_ascii_case("html"))
            && words.next().is_none()
        {
            return raw.len() - start.len() + declaration.len() + 1;
        }
    }
    bom
}

#[cfg(test)]
mod tests;

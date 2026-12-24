use super::*;
use crate::designs::{
    DesignViewport, create_design, export_standalone_gallery, extract_artboard_layers,
    marked_layer_html, write_artboard_html,
};
use std::fs;

#[test]
fn preview_preserves_standards_mode_after_comments() {
    let prefix = "<!-- generated -->\n<!-- draft --! note --> <!doctype html>";
    assert!(offline_preview_html(prefix).starts_with(prefix));
    let malformed = "<!--><img src='https://remote.example'><!-- --> <!doctype html>";
    assert!(offline_preview_html(malformed).starts_with("<meta"));
    let early_close = "<!-- draft --!><img src=x><!-- --> <!doctype html>";
    assert!(offline_preview_html(early_close).starts_with("<meta"));
}

#[test]
fn offline_preview_removes_network_hints_without_touching_visible_markup() {
    let raw = concat!(
        "<!DOCTYPE HTML>\n<html lang=\"tr\"><head>",
        "<link rel='preconnect' href='https://remote.example'>",
        "<META content='0; URL=https://remote.example' HTTP-EQUIV = Refresh>",
        "<meta name='viewport' content='width=device-width'>",
        "<style>main { color: red }</style></head>",
        "<main title=\"<link rel=prefetch>\">İstanbul</main>",
        "<textarea><link rel=prefetch></textarea>",
    );
    let preview = offline_preview_html(raw);
    assert!(preview.starts_with("<!DOCTYPE HTML><meta http-equiv=\"Content-Security-Policy\""));
    assert!(preview.contains("default-src 'none'"));
    assert!(preview.contains("script-src 'none'"));
    assert!(preview.contains("form-action 'none'"));
    assert!(!preview.contains("remote.example"));
    assert!(preview.contains("<meta name='viewport' content='width=device-width'>"));
    assert!(preview.contains("<style>main { color: red }</style>"));
    assert!(preview.contains("<main title=\"<link rel=prefetch>\">İstanbul</main>"));
    assert!(preview.contains("<textarea><link rel=prefetch></textarea>"));
}

#[test]
fn preview_bootstrap_gets_an_exclusive_nonce_before_authored_content() {
    let raw = "<script>authored()</script><button onclick=\"authored()\">Go</button>";
    let preview = offline_preview_html_with_script(raw, "boot()");
    let second = offline_preview_html_with_script(raw, "boot()");
    let nonce = preview
        .split_once("script-src 'nonce-")
        .unwrap()
        .1
        .split_once('\'')
        .unwrap()
        .0;
    assert!(preview.contains(&format!("<script nonce=\"{nonce}\">boot()</script>{raw}")));
    assert!(!preview.contains("script-src 'unsafe-inline'"));
    assert!(!second.contains(nonce));
}

#[test]
fn gallery_exports_static_offline_frames() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let doc = create_design(root, "Offline", DesignViewport::Desktop).unwrap();
    write_artboard_html(root, &doc.id, "home", "<main>Home</main>").unwrap();
    let gallery = fs::read_to_string(export_standalone_gallery(root, &doc).unwrap()).unwrap();
    assert!(gallery.contains("<iframe sandbox=\"\" inert srcdoc=\"&lt;meta"));
    assert!(gallery.contains("script-src &#39;none&#39;"));
    assert!(gallery.contains("&lt;main&gt;Home&lt;/main&gt;"));
}

#[test]
fn preview_layer_markers_follow_the_same_opening_tags_as_extraction() {
    let raw = concat!(
        "<!-- <MAIN>Comment</MAIN> -->",
        "<script>let a = '<button>Not a button</button>'</script>",
        "<MAIN class = 'card' title='İstanbul > x'>",
        "<h1>Kakō <span>3 < 4</span></h1><input type = hidden>",
        "<textarea><h1>Not a heading</h1></textarea>",
        "<img alt='Cover'/><button>Next</button></MAIN>",
    );
    let ids: Vec<_> = extract_artboard_layers(raw)
        .into_iter()
        .map(|layer| layer.id)
        .collect();
    let marked = marked_layer_html(raw);
    assert_eq!(
        marked,
        format!(
            concat!(
                "<!-- <MAIN>Comment</MAIN> -->",
                "<script>let a = '<button>Not a button</button>'</script>",
                "<MAIN data-studio-layer=\"{}\" class = 'card' title='İstanbul > x'>",
                "<h1 data-studio-layer=\"{}\">Kakō <span>3 < 4</span></h1><input type = hidden>",
                "<textarea data-studio-layer=\"{}\"><h1>Not a heading</h1></textarea>",
                "<img data-studio-layer=\"{}\" alt='Cover'/><button data-studio-layer=\"{}\">Next</button></MAIN>",
            ),
            ids[0], ids[1], ids[2], ids[3], ids[4]
        ),
    );
}

#[test]
fn authored_markers_cannot_steal_selection() {
    let raw = concat!(
        "<span DATA-STUDIO-LAYER = 'layer-0-h1'>Decoy</span>",
        "<h1 data-studio-layer=wrong title='data-studio-layer=\"example\"'>Real</h1>",
    );
    assert_eq!(
        marked_layer_html(raw),
        concat!(
            "<span >Decoy</span>",
            "<h1 data-studio-layer=\"layer-0-h1\"  title='data-studio-layer=\"example\"'>Real</h1>",
        ),
    );
}

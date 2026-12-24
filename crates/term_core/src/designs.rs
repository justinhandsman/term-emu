use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

mod agent;
mod preview;
pub use agent::agent_design_request;
pub use preview::{offline_preview_html, offline_preview_html_with_script};

// Serialize Studio writes and agent revision checks in this process.
static DESIGN_WRITES: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Shared responsive device viewport inspired by Cydonia's Design Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DesignViewport {
    #[default]
    Desktop,
    Laptop,
    Tablet,
    Phone,
}

impl DesignViewport {
    pub const ALL: &'static [DesignViewport] = &[
        Self::Desktop,
        Self::Laptop,
        Self::Tablet,
        Self::Phone,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Laptop => "Laptop",
            Self::Tablet => "Tablet",
            Self::Phone => "Phone",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Desktop => (1440, 900),
            Self::Laptop => (1280, 800),
            Self::Tablet => (768, 1024),
            Self::Phone => (390, 844),
        }
    }

    pub fn dimension_label(self) -> &'static str {
        match self {
            Self::Desktop => "1440 × 900",
            Self::Laptop => "1280 × 800",
            Self::Tablet => "768 × 1024",
            Self::Phone => "390 × 844",
        }
    }
}

/// Grid coordinates on the design canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct ArtboardCell {
    pub row: usize,
    pub column: usize,
}

/// A single HTML/CSS/JS artboard inside a `DesignDoc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artboard {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub cell: ArtboardCell,
    #[serde(default)]
    pub notes: String,
}

/// A multi-artboard responsive design specification persisted in `<project>/.term-emu/designs/<id>/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignDoc {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub viewport: DesignViewport,
    #[serde(default)]
    pub artboards: Vec<Artboard>,
}

impl DesignDoc {
    pub fn next_free_cell(&self) -> ArtboardCell {
        let count = self.artboards.len();
        ArtboardCell {
            row: count / 3,
            column: count % 3,
        }
    }
}

/// Parsed semantic section/card inside an artboard HTML document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireframeSection {
    pub tag: String,
    pub heading: Option<String>,
    pub body: Option<String>,
    pub item_count: usize,
}

/// Parsed `<input>` or `<textarea>` control inside an artboard HTML document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireframeInput {
    pub input_type: String,
    pub placeholder: String,
}

/// Parsed CSS hex color swatch extracted from an artboard's `<style>` or inline styles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireframeColor {
    pub name: Option<String>,
    pub hex: String,
    pub rgb: u32,
}

/// Semantic visual category for a parsed DOM layer inside an artboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignLayerKind {
    Frame,
    Text,
    Button,
    Input,
    Image,
    Vector,
}

impl DesignLayerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Frame => "Frame",
            Self::Text => "Text",
            Self::Button => "Button",
            Self::Input => "Input",
            Self::Image => "Image",
            Self::Vector => "Vector",
        }
    }
}

/// A parsed DOM node representing a layer in the FigCraft Layers hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesignLayerNode {
    pub id: String,
    pub tag: String,
    pub name: String,
    pub kind: DesignLayerKind,
    pub depth: usize,
    pub classes: Vec<String>,
    pub text_preview: String,
    pub html_snippet: String,
}

/// Kind of external vector/design mockup file discovered in the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MockupFileKind {
    Svg,
    FigCraft,
    Html,
}

impl MockupFileKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Svg => "SVG",
            Self::FigCraft => "FigCraft",
            Self::Html => "HTML",
        }
    }
}

/// Discovered `.svg` or `.figcraft` mockup asset in the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockupFile {
    pub name: String,
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub kind: MockupFileKind,
}

/// Lightweight, UTF-8-safe native wireframe summary extracted from an artboard's HTML/CSS.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WireframeSummary {
    pub title: String,
    pub headings: Vec<(u8, String)>,
    pub paragraphs: Vec<String>,
    pub nav_links: Vec<String>,
    pub buttons: Vec<String>,
    pub inputs: Vec<WireframeInput>,
    pub cards: Vec<WireframeSection>,
    pub palette: Vec<WireframeColor>,
    pub badges: Vec<String>,
    pub line_count: usize,
    pub byte_count: usize,
}

pub fn designs_root(project_root: &Path) -> PathBuf {
    project_root.join(".term-emu").join("designs")
}

pub fn design_dir(project_root: &Path, design_id: &str) -> PathBuf {
    designs_root(project_root).join(design_id)
}

pub fn artboard_html_path(project_root: &Path, design_id: &str, artboard_id: &str) -> PathBuf {
    design_dir(project_root, design_id)
        .join(artboard_id)
        .join("index.html")
}

fn validate_safe_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || id.contains('/')
        || id.contains('\\')
        || id.contains('\0')
        || id.contains("..")
    {
        return Err(anyhow!("invalid identifier: {id:?}"));
    }
    let mut comps = Path::new(id).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(anyhow!("invalid identifier: {id:?}")),
    }
}

/// Walk project-relative components without following links, including broken links.
fn storage_path(root: &Path, path: &Path, directory: bool, create_dirs: bool) -> Result<bool> {
    let mut components = path.strip_prefix(root)?.components().peekable();
    let mut current = root.to_path_buf();
    while let Some(component) = components.next() {
        current.push(component);
        let is_dir = components.peek().is_some() || directory;
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if !is_dir || !create_dirs {
                    return Ok(false);
                }
                match fs::create_dir(&current) {
                    Ok(()) => continue,
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        fs::symlink_metadata(&current)?
                    }
                    Err(err) => {
                        return Err(err).with_context(|| format!("creating {}", current.display()));
                    }
                }
            }
            Err(err) => return Err(err).with_context(|| format!("checking {}", current.display())),
        };
        if metadata.file_type().is_symlink() {
            return Err(anyhow!("refusing to follow symlink: {}", current.display()));
        }
        if (is_dir && !metadata.is_dir()) || (!is_dir && !metadata.is_file()) {
            return Err(anyhow!("unexpected file type: {}", current.display()));
        }
    }
    Ok(true)
}

fn read_storage_file(root: &Path, path: &Path) -> Result<String> {
    if !storage_path(root, path, false, false)? {
        return Err(anyhow!("file not found: {}", path.display()));
    }
    fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

fn write_storage_file(root: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;

    storage_path(root, path, false, true)?;
    let temp = path.with_file_name(format!(".write-{}", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.with_context(|| format!("writing {}", path.display()))
}

fn load_design(project_root: &Path, design_id: &str) -> Result<DesignDoc> {
    validate_safe_id(design_id)?;
    let path = design_dir(project_root, design_id).join("design.json");
    let mut doc: DesignDoc = serde_json::from_str(&read_storage_file(project_root, &path)?)?;
    if doc.id != design_id {
        return Err(anyhow!("design ID does not match its directory: {design_id}"));
    }
    doc.artboards.retain(|ab| validate_safe_id(&ab.id).is_ok());
    Ok(doc)
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        // Leave room for a collision suffix within the filesystem component limit.
        if out.len() == 160 {
            break;
        }
    }
    if last_dash {
        out.pop();
    }
    if out.is_empty() {
        let uid = Uuid::new_v4().simple().to_string();
        format!("design-{}", &uid[..6])
    } else {
        out
    }
}

/// Lists all saved designs under `<project>/.term-emu/designs/`.
pub fn list_designs(project_root: &Path) -> Vec<DesignDoc> {
    let root = designs_root(project_root);
    if !matches!(storage_path(project_root, &root, true, false), Ok(true)) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut docs = Vec::new();
    for entry in entries.flatten() {
        if let Some(id) = entry.file_name().to_str()
            && let Ok(doc) = load_design(project_root, id)
        {
            docs.push(doc);
        }
    }
    docs.sort_by_key(|a| a.title.to_lowercase());
    docs
}

pub fn set_design_viewport(project_root: &Path, id: &str, viewport: DesignViewport) -> Result<()> {
    let _guard = DESIGN_WRITES.lock();
    let mut doc = load_design(project_root, id)?;
    doc.viewport = viewport;
    save_design_metadata(project_root, &doc)
}

fn save_design_metadata(project_root: &Path, doc: &DesignDoc) -> Result<()> {
    validate_safe_id(&doc.id)?;
    let dir = design_dir(project_root, &doc.id);
    let json = serde_json::to_vec_pretty(doc)?;
    write_storage_file(project_root, &dir.join("design.json"), &json)
}

/// Creates a new Design Studio document with an initial Material 3 Expressive starter artboard.
pub fn create_design(
    project_root: &Path,
    title: &str,
    viewport: DesignViewport,
) -> Result<DesignDoc> {
    let _guard = DESIGN_WRITES.lock();
    let clean_title = if title.trim().is_empty() {
        "Untitled Design"
    } else {
        title.trim()
    };

    let first_artboard = Artboard {
        id: "home".to_string(),
        title: "Home".to_string(),
        cell: ArtboardCell { row: 0, column: 0 },
        notes: "Primary landing layout".to_string(),
    };
    let doc = DesignDoc {
        id: String::new(),
        title: clean_title.to_string(),
        viewport,
        artboards: vec![first_artboard],
    };
    let html = starter_artboard_html(&doc.title, &doc.artboards[0].title, viewport);
    publish_new_design(project_root, doc, &html)
}

fn publish_new_design(project_root: &Path, mut doc: DesignDoc, html: &str) -> Result<DesignDoc> {
    let root = designs_root(project_root);
    storage_path(project_root, &root, true, true)?;
    let base_id = slugify(&doc.title);
    doc.id.clone_from(&base_id);
    let dir = loop {
        let dir = root.join(&doc.id);
        match fs::create_dir(&dir) {
            Ok(()) => break dir,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                doc.id = format!("{base_id}-{}", Uuid::new_v4().simple());
            }
            Err(err) => return Err(err).with_context(|| format!("creating {}", dir.display())),
        }
    };

    // Metadata is the publication point: readers cannot see an unfinished design.
    let html_path = dir.join(&doc.artboards[0].id).join("index.html");
    let result = write_storage_file(project_root, &html_path, html.as_bytes())
        .and_then(|()| save_design_metadata(project_root, &doc));
    if let Err(err) = result {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    Ok(doc)
}

/// Safely deletes an entire design directory with path-traversal protection.
pub fn delete_design(project_root: &Path, design_id: &str) -> Result<bool> {
    let _guard = DESIGN_WRITES.lock();
    validate_safe_id(design_id)?;
    let root = designs_root(project_root);
    let dir = root.join(design_id);
    if !storage_path(project_root, &dir, true, false)? {
        return Ok(false);
    }
    fs::remove_dir_all(&dir).with_context(|| format!("failed to delete {}", dir.display()))?;
    Ok(true)
}

/// Adds a new artboard to an existing design and writes its starter `index.html`.
pub fn add_artboard(
    project_root: &Path,
    doc: &mut DesignDoc,
    title: &str,
) -> Result<Artboard> {
    let _guard = DESIGN_WRITES.lock();
    *doc = load_design(project_root, &doc.id)?;
    let clean_title = if title.trim().is_empty() {
        format!("Screen {}", doc.artboards.len() + 1)
    } else {
        title.trim().to_string()
    };
    let html = starter_artboard_html(&doc.title, &clean_title, doc.viewport);
    publish_artboard(project_root, doc, clean_title, String::new(), &html)
}

/// Duplicates an existing artboard (including its HTML source) into a new artboard inside `doc`.
pub fn duplicate_artboard(
    project_root: &Path,
    doc: &mut DesignDoc,
    source_artboard_id: &str,
) -> Result<Artboard> {
    let _guard = DESIGN_WRITES.lock();
    *doc = load_design(project_root, &doc.id)?;
    validate_safe_id(source_artboard_id)?;
    let source = doc
        .artboards
        .iter()
        .find(|a| a.id == source_artboard_id)
        .cloned()
        .ok_or_else(|| anyhow!("artboard not found: {source_artboard_id}"))?;
    let source_html = read_artboard_html(project_root, &doc.id, &source.id)
        .unwrap_or_else(|_| starter_artboard_html(&doc.title, &source.title, doc.viewport));

    publish_artboard(
        project_root,
        doc,
        format!("{} Copy", source.title),
        source.notes,
        &source_html,
    )
}

fn publish_artboard(
    project_root: &Path,
    doc: &mut DesignDoc,
    title: String,
    notes: String,
    html: &str,
) -> Result<Artboard> {
    validate_safe_id(&doc.id)?;
    let dir = design_dir(project_root, &doc.id);
    if !storage_path(project_root, &dir, true, false)? {
        return Err(anyhow!("design not found: {}", doc.id));
    }
    let base_id = slugify(&title);
    let mut suffix = 1;
    let (id, artboard_dir) = loop {
        let id = if suffix == 1 {
            base_id.clone()
        } else {
            format!("{base_id}-{suffix}")
        };
        suffix += 1;
        if doc.artboards.iter().any(|a| a.id == id) {
            continue;
        }
        let path = dir.join(&id);
        match fs::create_dir(&path) {
            Ok(()) => break (id, path),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err).with_context(|| format!("creating {}", path.display())),
        }
    };

    let artboard = Artboard {
        id,
        title,
        cell: doc.next_free_cell(),
        notes,
    };
    doc.artboards.push(artboard.clone());
    let result = write_storage_file(project_root, &artboard_dir.join("index.html"), html.as_bytes())
        .and_then(|()| save_design_metadata(project_root, doc));
    if let Err(err) = result {
        doc.artboards.pop();
        let _ = fs::remove_dir_all(&artboard_dir);
        return Err(err);
    }
    Ok(artboard)
}

pub fn delete_artboard(
    project_root: &Path,
    doc: &mut DesignDoc,
    artboard_id: &str,
) -> Result<bool> {
    let _guard = DESIGN_WRITES.lock();
    *doc = load_design(project_root, &doc.id)?;
    validate_safe_id(artboard_id)?;
    let Some(idx) = doc.artboards.iter().position(|a| a.id == artboard_id) else {
        return Ok(false);
    };
    let ab_dir = design_dir(project_root, &doc.id).join(artboard_id);
    let exists = storage_path(project_root, &ab_dir, true, false)?;
    let removed = doc.artboards.remove(idx);
    if let Err(err) = save_design_metadata(project_root, doc) {
        doc.artboards.insert(idx, removed);
        return Err(err);
    }
    if exists {
        let _ = fs::remove_dir_all(ab_dir);
    }
    Ok(true)
}

pub fn read_artboard_html(
    project_root: &Path,
    design_id: &str,
    artboard_id: &str,
) -> Result<String> {
    validate_safe_id(design_id)?;
    validate_safe_id(artboard_id)?;
    read_storage_file(
        project_root,
        &artboard_html_path(project_root, design_id, artboard_id),
    )
}

pub fn write_artboard_html(
    project_root: &Path,
    design_id: &str,
    artboard_id: &str,
    html: &str,
) -> Result<PathBuf> {
    let _guard = DESIGN_WRITES.lock();
    validate_safe_id(design_id)?;
    validate_safe_id(artboard_id)?;
    let path = artboard_html_path(project_root, design_id, artboard_id);
    write_storage_file(project_root, &path, html.as_bytes())?;
    Ok(path)
}

/// Loads HTML and pre-parsed `WireframeSummary` for every artboard in `doc`.
/// Intended to be invoked off the UI thread (e.g. `background_executor`).
pub fn load_design_artboards(
    project_root: &Path,
    doc: &DesignDoc,
) -> Vec<(String, String, WireframeSummary)> {
    doc.artboards
        .iter()
        .map(|ab| {
            let html = read_artboard_html(project_root, &doc.id, &ab.id).unwrap_or_default();
            let summary = summarize_artboard_html(&html);
            (ab.id.clone(), html, summary)
        })
        .collect()
}

/// Exports a single self-contained gallery HTML file displaying all artboards side-by-side
/// in scaled responsive iframes so it can be opened directly in any browser.
pub fn export_standalone_gallery(project_root: &Path, doc: &DesignDoc) -> Result<PathBuf> {
    validate_safe_id(&doc.id)?;
    let out_path = design_dir(project_root, &doc.id).join("gallery.html");
    let (vw, vh) = doc.viewport.dimensions();
    let scale = match doc.viewport {
        DesignViewport::Desktop => 0.34,
        DesignViewport::Laptop => 0.38,
        DesignViewport::Tablet => 0.44,
        DesignViewport::Phone => 0.62,
    };
    let box_w = (vw as f32 * scale).round() as u32;
    let box_h = (vh as f32 * scale).round() as u32;

    let mut cards = String::new();
    for ab in &doc.artboards {
        let raw_html = read_artboard_html(project_root, &doc.id, &ab.id)?;
        let escaped = escape_html_attr(&offline_preview_html(&raw_html));
        cards.push_str(&format!(
            r#"<section class="board">
  <header>
    <h3>{}</h3>
    <span>{} × {}</span>
  </header>
  <div class="frame-shell" style="width:{}px;height:{}px;">
    <iframe sandbox="" inert srcdoc="{}" style="width:{}px;height:{}px;transform:scale({});transform-origin:0 0;"></iframe>
  </div>
</section>
"#,
            escape_html_text(&ab.title),
            vw,
            vh,
            box_w,
            box_h,
            escaped,
            vw,
            vh,
            scale,
        ));
    }

    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:; font-src data: blob:; media-src data: blob:; frame-src 'none'; form-action 'none'; base-uri 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{title} — Design Studio Gallery</title>
<style>
  :root {{ color-scheme: dark; }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", "Segoe UI", sans-serif;
    background: #141218;
    color: #e6e0e9;
    padding: 32px;
  }}
  .top {{ display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 24px; }}
  .top h1 {{ margin: 0; font-size: 24px; }}
  .top span {{ color: #cac4d0; font-size: 13px; }}
  .grid {{ display: flex; flex-wrap: wrap; gap: 24px; }}
  .board {{ background: #211f26; border: 1px solid #49454f; border-radius: 20px; padding: 16px; }}
  .board header {{ display: flex; justify-content: space-between; align-items: center; margin-bottom: 12px; }}
  .board h3 {{ margin: 0; font-size: 14px; font-weight: 600; }}
  .board span {{ color: #cac4d0; font-size: 11px; }}
  .frame-shell {{ overflow: hidden; border-radius: 12px; border: 1px solid #49454f; background: #fff; }}
  iframe {{ border: 0; display: block; pointer-events: none; }}
</style>
</head>
<body>
  <div class="top">
    <h1>{title}</h1>
    <span>{viewport} · {count} artboards</span>
  </div>
  <main class="grid">
    {cards}
  </main>
</body>
</html>
"#,
        title = escape_html_text(&doc.title),
        viewport = doc.viewport.label(),
        count = doc.artboards.len(),
        cards = cards,
    );

    write_storage_file(project_root, &out_path, html.as_bytes())?;
    Ok(out_path)
}

/// Returns whether `/Applications/FigCraft.app` is installed on this machine.
/// Intended to be called off the UI thread during workspace discovery.
pub fn is_figcraft_installed() -> bool {
    Path::new("/Applications/FigCraft.app").exists()
}

const MAX_MOCKUP_SCAN_DEPTH: usize = 4;
const MAX_MOCKUP_FILES: usize = 120;
const MOCKUP_SCAN_ROOTS: &[&str] = &["docs/mockups", "designs", ".term-emu/designs"];
const MOCKUP_SKIP_DIRS: &[&str] = &["target", ".git", "node_modules"];

/// Safely scans `docs/mockups/`, `designs/`, and `.term-emu/designs/` under `project_root`
/// for `.svg` and `.figcraft` files (bounded depth <= 4, max 120 files, skipping symlinks
/// and build/VCS directories).
pub fn discover_mockup_files(project_root: &Path) -> Vec<MockupFile> {
    let mut results = Vec::new();
    let mut seen_paths = HashSet::new();

    for rel_root in MOCKUP_SCAN_ROOTS {
        if results.len() >= MAX_MOCKUP_FILES {
            break;
        }
        let scan_dir = project_root.join(rel_root);
        if !matches!(storage_path(project_root, &scan_dir, true, false), Ok(true)) {
            continue;
        }
        let allow_html = *rel_root != ".term-emu/designs";
        scan_mockup_dir(
            project_root,
            &scan_dir,
            0,
            allow_html,
            &mut seen_paths,
            &mut results,
        );
    }

    results.sort_by_key(|f| f.rel_path.to_ascii_lowercase());
    results
}

fn scan_mockup_dir(
    project_root: &Path,
    dir: &Path,
    depth: usize,
    allow_html: bool,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<MockupFile>,
) {
    if depth > MAX_MOCKUP_SCAN_DEPTH || out.len() >= MAX_MOCKUP_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if MOCKUP_SKIP_DIRS
                .iter()
                .any(|skip| name_str.eq_ignore_ascii_case(skip))
            {
                continue;
            }
            if depth < MAX_MOCKUP_SCAN_DEPTH {
                children.push(path);
            }
        } else if ft.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            let kind = match ext.as_deref() {
                Some("svg") => MockupFileKind::Svg,
                Some("figcraft") => MockupFileKind::FigCraft,
                Some("html" | "htm") if allow_html => MockupFileKind::Html,
                _ => continue,
            };
            if !seen_paths.insert(path.clone()) {
                continue;
            }
            let rel_path = path
                .strip_prefix(project_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("mockup")
                .to_string();
            out.push(MockupFile {
                name,
                rel_path,
                abs_path: path,
                kind,
            });
            if out.len() >= MAX_MOCKUP_FILES {
                return;
            }
        }
    }

    children.sort();
    for child_dir in children {
        if out.len() >= MAX_MOCKUP_FILES {
            break;
        }
        scan_mockup_dir(
            project_root,
            &child_dir,
            depth + 1,
            allow_html,
            seen_paths,
            out,
        );
    }
}

fn truncate_svg_text(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn pick_palette_hex<'a>(
    palette: &'a [WireframeColor],
    keywords: &[&str],
    fallback: &'a str,
) -> &'a str {
    for kw in keywords {
        if let Some(found) = palette.iter().find(|c| {
            c.name
                .as_deref()
                .is_some_and(|n| n.to_ascii_lowercase().contains(kw))
        }) {
            return found.hex.as_str();
        }
    }
    fallback
}

/// Exports an HTML artboard into a clean, FigCraft-editable layered `.svg` file at
/// `<project>/.term-emu/designs/<doc.id>/<artboard.id>.svg`.
pub fn export_artboard_svg(
    project_root: &Path,
    doc: &DesignDoc,
    artboard: &Artboard,
    html: &str,
) -> Result<PathBuf> {
    validate_safe_id(&doc.id)?;
    validate_safe_id(&artboard.id)?;

    let dir = design_dir(project_root, &doc.id);
    let out_path = dir.join(format!("{}.svg", artboard.id));

    let summary = summarize_artboard_html(html);
    let (vw, vh) = doc.viewport.dimensions();
    let pad = if vw <= 480 { 24 } else { 48 };
    let content_w = vw.saturating_sub(pad * 2).max(240);

    let surface_bg = pick_palette_hex(&summary.palette, &["surface", "bg", "background"], "#141218");
    let card_bg = pick_palette_hex(
        &summary.palette,
        &["container", "card", "panel"],
        "#211f26",
    );
    let primary_hex = pick_palette_hex(&summary.palette, &["primary", "accent"], "#d0bcff");
    let on_primary_hex = pick_palette_hex(&summary.palette, &["on-primary"], "#381e72");
    let secondary_hex = pick_palette_hex(&summary.palette, &["secondary"], "#4a4458");
    let text_hex = pick_palette_hex(&summary.palette, &["on-surface", "text"], "#e6e0e9");
    let muted_hex = pick_palette_hex(&summary.palette, &["muted", "subtle"], "#cac4d0");
    let outline_hex = pick_palette_hex(&summary.palette, &["outline", "border"], "#49454f");

    let mut svg = String::with_capacity(4096);
    svg.push_str(&format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="{vw}" height="{vh}" viewBox="0 0 {vw} {vh}">
  <title>{doc_title} — {ab_title}</title>
  <defs>
    <style>
      .fc-sans {{ font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", "Inter", sans-serif; }}
      .fc-mono {{ font-family: "SF Mono", Menlo, monospace; }}
    </style>
  </defs>
  <g id="artboard-frame">
    <rect x="0" y="0" width="{vw}" height="{vh}" rx="20" fill="{surface_bg}" stroke="{outline_hex}" stroke-width="2" />
    <rect x="0" y="0" width="{vw}" height="44" rx="20" fill="{card_bg}" />
    <line x1="0" y1="44" x2="{vw}" y2="44" stroke="{outline_hex}" stroke-width="1" />
    <circle cx="24" cy="22" r="5" fill="#f38ba8" />
    <circle cx="42" cy="22" r="5" fill="#f9e2af" />
    <circle cx="60" cy="22" r="5" fill="#a6e3a1" />
    <text x="84" y="27" class="fc-sans" font-size="13" font-weight="600" fill="{text_hex}">{doc_title} / {ab_title}</text>
    <text x="{dim_x}" y="27" text-anchor="end" class="fc-mono" font-size="11" fill="{muted_hex}">{vp_label} · {vw}×{vh}</text>
  </g>
"##,
        vw = vw,
        vh = vh,
        doc_title = escape_html_text(&doc.title),
        ab_title = escape_html_text(&artboard.title),
        surface_bg = escape_html_attr(surface_bg),
        card_bg = escape_html_attr(card_bg),
        outline_hex = escape_html_attr(outline_hex),
        text_hex = escape_html_attr(text_hex),
        muted_hex = escape_html_attr(muted_hex),
        dim_x = vw.saturating_sub(20),
        vp_label = doc.viewport.label(),
    ));

    let mut cursor_y: u32 = 68;

    // Navigation layer
    if !summary.nav_links.is_empty() {
        svg.push_str(&format!(
            r##"  <g id="navigation">
    <rect x="{pad}" y="{y}" width="{content_w}" height="48" rx="12" fill="{card_bg}" stroke="{outline_hex}" stroke-width="1" />
    <circle cx="{dot_x}" cy="{dot_y}" r="6" fill="{primary_hex}" />
    <text x="{brand_x}" y="{text_y}" class="fc-sans" font-size="14" font-weight="600" fill="{text_hex}">{ab_title}</text>
"##,
            pad = pad,
            y = cursor_y,
            content_w = content_w,
            card_bg = escape_html_attr(card_bg),
            outline_hex = escape_html_attr(outline_hex),
            dot_x = pad + 20,
            dot_y = cursor_y + 24,
            primary_hex = escape_html_attr(primary_hex),
            brand_x = pad + 36,
            text_y = cursor_y + 29,
            text_hex = escape_html_attr(text_hex),
            ab_title = escape_html_text(&truncate_svg_text(&artboard.title, 24)),
        ));
        let link_count = summary.nav_links.len().min(5);
        for (i, link) in summary.nav_links.iter().take(link_count).enumerate() {
            let offset_from_right = ((link_count - i) as u32) * 92;
            let lx = (pad + content_w).saturating_sub(offset_from_right);
            svg.push_str(&format!(
                r##"    <text x="{lx}" y="{ty}" class="fc-sans" font-size="12" fill="{muted_hex}">{label}</text>
"##,
                lx = lx,
                ty = cursor_y + 28,
                muted_hex = escape_html_attr(muted_hex),
                label = escape_html_text(&truncate_svg_text(link, 14)),
            ));
        }
        svg.push_str("  </g>\n");
        cursor_y += 66;
    }

    // Palette swatches layer
    if !summary.palette.is_empty() {
        svg.push_str("  <g id=\"palette-swatches\">\n");
        let chip_w: u32 = if vw <= 480 { 104 } else { 142 };
        let cols = (content_w / (chip_w + 10)).max(1) as usize;
        for (idx, sw) in summary.palette.iter().take(6).enumerate() {
            let col = (idx % cols) as u32;
            let row = (idx / cols) as u32;
            let cx_pos = pad + col * (chip_w + 10);
            let cy_pos = cursor_y + row * 34;
            let label = sw
                .name
                .as_deref()
                .map(|n| format!("--{}", truncate_svg_text(n, 10)))
                .unwrap_or_else(|| sw.hex.clone());
            svg.push_str(&format!(
                r##"    <g id="swatch-{idx}">
      <rect x="{cx_pos}" y="{cy_pos}" width="{chip_w}" height="28" rx="14" fill="{card_bg}" stroke="{outline_hex}" stroke-width="1" />
      <circle cx="{dot_x}" cy="{dot_y}" r="6" fill="{hex}" stroke="{outline_hex}" stroke-width="1" />
      <text x="{tx}" y="{ty}" class="fc-mono" font-size="11" fill="{muted_hex}">{label}</text>
    </g>
"##,
                idx = idx,
                cx_pos = cx_pos,
                cy_pos = cy_pos,
                chip_w = chip_w,
                card_bg = escape_html_attr(card_bg),
                outline_hex = escape_html_attr(outline_hex),
                dot_x = cx_pos + 16,
                dot_y = cy_pos + 14,
                hex = escape_html_attr(&sw.hex),
                tx = cx_pos + 28,
                ty = cy_pos + 18,
                muted_hex = escape_html_attr(muted_hex),
                label = escape_html_text(&label),
            ));
        }
        let rows = summary.palette.len().min(6).div_ceil(cols) as u32;
        svg.push_str("  </g>\n");
        cursor_y += rows * 34 + 14;
    }

    // Hero content & buttons layer
    let hero_h: u32 = 170
        + if !summary.badges.is_empty() { 30 } else { 0 }
        + if !summary.buttons.is_empty() { 48 } else { 0 };
    svg.push_str(&format!(
        r##"  <g id="hero-content">
    <rect x="{pad}" y="{y}" width="{content_w}" height="{hero_h}" rx="20" fill="{card_bg}" stroke="{outline_hex}" stroke-width="1.2" />
"##,
        pad = pad,
        y = cursor_y,
        content_w = content_w,
        hero_h = hero_h,
        card_bg = escape_html_attr(card_bg),
        outline_hex = escape_html_attr(outline_hex),
    ));

    let mut inner_y = cursor_y + 32;
    if let Some(badge) = summary.badges.first() {
        svg.push_str(&format!(
            r##"    <rect x="{bx}" y="{by}" width="160" height="26" rx="13" fill="{secondary_hex}" />
    <text x="{tx}" y="{ty}" class="fc-sans" font-size="11" font-weight="600" fill="{text_hex}">{label}</text>
"##,
            bx = pad + 28,
            by = inner_y - 12,
            secondary_hex = escape_html_attr(secondary_hex),
            tx = pad + 42,
            ty = inner_y + 5,
            text_hex = escape_html_attr(text_hex),
            label = escape_html_text(&truncate_svg_text(badge, 22)),
        ));
        inner_y += 38;
    }

    let heading_size = if vw <= 480 { 22 } else { 30 };
    let max_heading_chars = if vw <= 480 { 26 } else { 52 };
    svg.push_str(&format!(
        r##"    <text x="{hx}" y="{hy}" class="fc-sans" font-size="{heading_size}" font-weight="700" fill="{text_hex}">{title}</text>
"##,
        hx = pad + 28,
        hy = inner_y + 18,
        heading_size = heading_size,
        text_hex = escape_html_attr(text_hex),
        title = escape_html_text(&truncate_svg_text(&summary.title, max_heading_chars)),
    ));
    inner_y += 42;

    let max_para_chars = if vw <= 480 { 42 } else { 90 };
    for para in summary.paragraphs.iter().take(2) {
        svg.push_str(&format!(
            r##"    <text x="{px_pos}" y="{py_pos}" class="fc-sans" font-size="14" fill="{muted_hex}">{text}</text>
"##,
            px_pos = pad + 28,
            py_pos = inner_y + 12,
            muted_hex = escape_html_attr(muted_hex),
            text = escape_html_text(&truncate_svg_text(para, max_para_chars)),
        ));
        inner_y += 24;
    }

    if !summary.buttons.is_empty() {
        svg.push_str("    <g id=\"buttons\">\n");
        let mut bx = pad + 28;
        let by = inner_y + 14;
        for (idx, btn) in summary.buttons.iter().take(4).enumerate() {
            let label = truncate_svg_text(btn, 18);
            let bw = ((label.chars().count() as u32) * 8 + 36).clamp(96, 200);
            if bx + bw > pad + content_w - 16 {
                break;
            }
            let (fill, fg) = if idx == 0 {
                (primary_hex, on_primary_hex)
            } else {
                (secondary_hex, text_hex)
            };
            svg.push_str(&format!(
                r##"      <g id="button-{idx}">
        <rect x="{bx}" y="{by}" width="{bw}" height="38" rx="19" fill="{fill}" />
        <text x="{tx}" y="{ty}" text-anchor="middle" class="fc-sans" font-size="13" font-weight="600" fill="{fg}">{label}</text>
      </g>
"##,
                idx = idx,
                bx = bx,
                by = by,
                bw = bw,
                fill = escape_html_attr(fill),
                tx = bx + bw / 2,
                ty = by + 23,
                fg = escape_html_attr(fg),
                label = escape_html_text(&label),
            ));
            bx += bw + 12;
        }
        svg.push_str("    </g>\n");
    }
    svg.push_str("  </g>\n");
    cursor_y += hero_h + 22;

    // Form inputs layer
    if !summary.inputs.is_empty() && cursor_y + 70 < vh {
        svg.push_str("  <g id=\"form-controls\">\n");
        for (idx, inp) in summary.inputs.iter().take(3).enumerate() {
            if cursor_y + 44 >= vh {
                break;
            }
            let iy = cursor_y;
            svg.push_str(&format!(
                r##"    <g id="input-{idx}">
      <rect x="{pad}" y="{iy}" width="{w}" height="40" rx="10" fill="{surface_bg}" stroke="{outline_hex}" stroke-width="1.2" />
      <text x="{tx}" y="{ty}" class="fc-sans" font-size="13" fill="{muted_hex}">{placeholder}</text>
      <text x="{rx}" y="{ty}" text-anchor="end" class="fc-mono" font-size="11" fill="{primary_hex}">{kind}</text>
    </g>
"##,
                idx = idx,
                pad = pad,
                iy = iy,
                w = content_w,
                surface_bg = escape_html_attr(surface_bg),
                outline_hex = escape_html_attr(outline_hex),
                tx = pad + 16,
                ty = iy + 25,
                muted_hex = escape_html_attr(muted_hex),
                placeholder = escape_html_text(&truncate_svg_text(&inp.placeholder, 42)),
                rx = pad + content_w - 16,
                primary_hex = escape_html_attr(primary_hex),
                kind = escape_html_text(&inp.input_type),
            ));
            cursor_y += 50;
        }
        svg.push_str("  </g>\n");
        cursor_y += 10;
    }

    // Cards grid layer
    if !summary.cards.is_empty() && cursor_y + 110 < vh {
        svg.push_str("  <g id=\"cards-grid\">\n");
        let cols: u32 = if vw <= 480 {
            1
        } else if vw <= 900 {
            2
        } else {
            3
        };
        let gap: u32 = 16;
        let card_w = (content_w.saturating_sub(gap * (cols - 1))) / cols;
        let card_h: u32 = 136;

        for (idx, card) in summary.cards.iter().take(6).enumerate() {
            let col = (idx as u32) % cols;
            let row = (idx as u32) / cols;
            let cx_pos = pad + col * (card_w + gap);
            let cy_pos = cursor_y + row * (card_h + gap);
            if cy_pos + card_h > vh.saturating_sub(16) {
                break;
            }
            let heading = card
                .heading
                .as_deref()
                .unwrap_or("Section");
            let body = card.body.as_deref().unwrap_or("");
            svg.push_str(&format!(
                r##"    <g id="card-{idx}">
      <rect x="{cx_pos}" y="{cy_pos}" width="{card_w}" height="{card_h}" rx="16" fill="{card_bg}" stroke="{outline_hex}" stroke-width="1" />
      <text x="{tx}" y="{tag_y}" class="fc-mono" font-size="10" fill="{primary_hex}">{tag}</text>
      <text x="{tx}" y="{head_y}" class="fc-sans" font-size="16" font-weight="600" fill="{text_hex}">{heading}</text>
      <text x="{tx}" y="{body_y}" class="fc-sans" font-size="12" fill="{muted_hex}">{body}</text>
    </g>
"##,
                idx = idx,
                cx_pos = cx_pos,
                cy_pos = cy_pos,
                card_w = card_w,
                card_h = card_h,
                card_bg = escape_html_attr(card_bg),
                outline_hex = escape_html_attr(outline_hex),
                tx = cx_pos + 18,
                tag_y = cy_pos + 28,
                primary_hex = escape_html_attr(primary_hex),
                tag = escape_html_text(&card.tag.to_ascii_uppercase()),
                head_y = cy_pos + 56,
                text_hex = escape_html_attr(text_hex),
                heading = escape_html_text(&truncate_svg_text(heading, 28)),
                body_y = cy_pos + 84,
                muted_hex = escape_html_attr(muted_hex),
                body = escape_html_text(&truncate_svg_text(body, 40)),
            ));
        }
        svg.push_str("  </g>\n");
    }

    svg.push_str("</svg>\n");

    write_storage_file(project_root, &out_path, svg.as_bytes())?;
    Ok(out_path)
}

/// Extracts inner visible text for all occurrences of `<tag ...>...</tag>` in `html`.
///
/// Uses ASCII-only case folding (`to_ascii_lowercase`) and checked `.get(...)` slicing so
/// multi-byte Unicode characters (including `'İ'`, `'ß'`, CJK, and emoji) can never cause
/// UTF-8 char-boundary panics.
pub fn extract_all_tags(html: &str, tag: &str) -> Vec<String> {
    extract_tag_blocks(html, tag)
        .into_iter()
        .filter_map(|(_, inner)| {
            let cleaned = decode_basic_entities(&strip_inline_tags(inner));
            (!cleaned.is_empty()).then_some(cleaned)
        })
        .collect()
}

/// Extracts the first inner visible text matching `<tag ...>...</tag>`.
pub fn extract_first_tag(html: &str, tag: &str) -> Option<String> {
    extract_all_tags(html, tag).into_iter().next()
}

/// Extracts raw `(opening_tag_attrs, inner_html)` pairs for `<tag ...>...</tag>` safely.
fn extract_tag_blocks<'a>(html: &'a str, tag: &str) -> Vec<(&'a str, &'a str)> {
    let tag_lower = tag.to_ascii_lowercase();
    if tag_lower.is_empty() {
        return Vec::new();
    }
    // `to_ascii_lowercase` preserves exact byte offsets and UTF-8 char boundaries 1:1.
    let ascii_lower = html.to_ascii_lowercase();
    let open = format!("<{tag_lower}");
    let close = format!("</{tag_lower}>");

    let mut results = Vec::new();
    let mut cursor = 0usize;

    while let Some(tail) = ascii_lower.get(cursor..) {
        let Some(rel_start) = tail.find(&open) else {
            break;
        };
        let start = cursor + rel_start;
        let after_tag = start + open.len();

        // Ensure tag name boundary so `<p` does not match `<pre>` or `<picture>`.
        let next_byte = ascii_lower.as_bytes().get(after_tag).copied();
        let is_boundary = matches!(
            next_byte,
            Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')
        );
        if !is_boundary {
            cursor = after_tag;
            continue;
        }

        let Some(tag_tail) = ascii_lower.get(after_tag..) else {
            break;
        };
        let Some(rel_gt) = tag_tail.find('>') else {
            break;
        };
        let gt_pos = after_tag + rel_gt;
        // Skip self-closing `<tag ... />`.
        if ascii_lower
            .get(after_tag..gt_pos)
            .is_some_and(|attrs| attrs.trim_end().ends_with('/'))
        {
            cursor = gt_pos + 1;
            continue;
        }

        let content_start = gt_pos + 1;
        let Some(content_tail) = ascii_lower.get(content_start..) else {
            break;
        };
        let Some(rel_end) = content_tail.find(&close) else {
            break;
        };
        let content_end = content_start + rel_end;

        if let (Some(attrs), Some(inner)) = (
            html.get(after_tag..gt_pos),
            html.get(content_start..content_end),
        ) {
            results.push((attrs, inner));
        }
        cursor = content_end + close.len();
    }

    results
}

fn extract_attr(attrs: &str, name: &str) -> Option<String> {
    html_attributes(attrs)
        .find(|(_, _, key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, _, _, value)| decode_basic_entities(value.trim()))
}

fn html_attributes(attrs: &str) -> impl Iterator<Item = (usize, usize, &str, &str)> {
    let mut rest = attrs;
    std::iter::from_fn(move || {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let start = attrs.len() - rest.len();
        let key_end = rest
            .char_indices()
            .skip(1)
            .find(|(_, c)| c.is_ascii_whitespace() || matches!(*c, '=' | '/'))
            .map_or(rest.len(), |(i, _)| i);
        let (key, tail) = rest.split_at(key_end);
        let value;
        if let Some(tail) = tail.trim_ascii_start().strip_prefix('=') {
            let tail = tail.trim_ascii_start();
            if tail.starts_with(['"', '\'']) {
                let quote = tail.as_bytes()[0] as char;
                let after_quote = &tail[1..];
                let end = after_quote.find(quote)?;
                value = &after_quote[..end];
                rest = &after_quote[end + 1..];
            } else {
                let end = tail.find(|c: char| c.is_ascii_whitespace()).unwrap_or(tail.len());
                value = &tail[..end];
                rest = &tail[end..];
            }
        } else {
            value = "";
            rest = tail;
        }
        Some((start, attrs.len() - rest.len(), key, value))
    })
}

fn extract_inputs(html: &str) -> Vec<WireframeInput> {
    let lower = html.to_ascii_lowercase();
    let mut inputs = Vec::new();

    for (tag, default_type) in [("input", "text"), ("textarea", "textarea")] {
        let open = format!("<{tag}");
        let mut cursor = 0usize;
        while let Some(tail) = lower.get(cursor..) {
            let Some(rel) = tail.find(&open) else {
                break;
            };
            let start = cursor + rel;
            let after = start + open.len();
            let boundary = matches!(
                lower.as_bytes().get(after).copied(),
                Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')
            );
            if !boundary {
                cursor = after;
                continue;
            }
            let Some(gt_rel) = lower.get(after..).and_then(|s| s.find('>')) else {
                break;
            };
            let gt_pos = after + gt_rel;
            if let Some(attrs) = html.get(after..gt_pos) {
                let input_type = extract_attr(attrs, "type")
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| default_type.to_string());
                if !input_type.eq_ignore_ascii_case("hidden") {
                    let placeholder = extract_attr(attrs, "placeholder")
                        .or_else(|| extract_attr(attrs, "aria-label"))
                        .or_else(|| extract_attr(attrs, "name"))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("Enter {input_type}..."));
                    inputs.push(WireframeInput {
                        input_type,
                        placeholder,
                    });
                    if inputs.len() >= 6 {
                        return inputs;
                    }
                }
            }
            cursor = gt_pos + 1;
        }
    }

    inputs
}

/// Extracts up to 8 distinct hex color swatches from `<style>` blocks (or full HTML).
pub fn extract_palette_swatches(html: &str) -> Vec<WireframeColor> {
    let style_blocks = extract_tag_blocks(html, "style");
    let source = if style_blocks.is_empty() {
        html.to_string()
    } else {
        style_blocks
            .into_iter()
            .map(|(_, inner)| inner)
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut swatches = Vec::new();
    let mut seen_rgb = HashSet::new();

    // First pass: capture named CSS custom properties (`--primary: #d0bcff;`).
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("--")
            && let Some((var_name, value_part)) = rest.split_once(':')
            && let Some((hex, rgb)) = find_first_hex_color(value_part)
            && seen_rgb.insert(rgb)
        {
            swatches.push(WireframeColor {
                name: Some(var_name.trim().to_string()),
                hex,
                rgb,
            });
            if swatches.len() >= 8 {
                return swatches;
            }
        }
    }

    // Second pass: capture any additional standalone hex colors.
    let bytes = source.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && swatches.len() < 8 {
        if bytes.get(idx) == Some(&b'#')
            && let Some(slice) = source.get(idx..)
            && let Some((hex, rgb, consumed)) = parse_leading_hex_color(slice)
        {
            if seen_rgb.insert(rgb) {
                swatches.push(WireframeColor {
                    name: None,
                    hex,
                    rgb,
                });
            }
            idx += consumed;
            continue;
        }
        idx += 1;
    }

    swatches
}

fn find_first_hex_color(text: &str) -> Option<(String, u32)> {
    let mut idx = 0usize;
    while let Some(tail) = text.get(idx..) {
        let rel = tail.find('#')?;
        let pos = idx + rel;
        if let Some(slice) = text.get(pos..)
            && let Some((hex, rgb, _)) = parse_leading_hex_color(slice)
        {
            return Some((hex, rgb));
        }
        idx = pos + 1;
    }
    None
}

fn parse_leading_hex_color(slice: &str) -> Option<(String, u32, usize)> {
    let rest = slice.strip_prefix('#')?;
    let hex_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_hexdigit())
        .count();
    let digits = rest.get(..hex_len)?;
    let (normalized, rgb) = match hex_len {
        6 | 8 => {
            let six = digits.get(..6)?;
            let val = u32::from_str_radix(six, 16).ok()?;
            (format!("#{}", six.to_ascii_lowercase()), val)
        }
        3 => {
            let b = digits.as_bytes();
            let r = hex_nibble(*b.first()?)?;
            let g = hex_nibble(*b.get(1)?)?;
            let bl = hex_nibble(*b.get(2)?)?;
            let r8 = (r << 4) | r;
            let g8 = (g << 4) | g;
            let b8 = (bl << 4) | bl;
            let val = ((r8 as u32) << 16) | ((g8 as u32) << 8) | (b8 as u32);
            (format!("#{val:06x}"), val)
        }
        _ => return None,
    };
    Some((normalized, rgb, 1 + hex_len))
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const MAX_DESIGN_LAYERS: usize = 80;
const MAX_DESIGN_LAYER_DEPTH: usize = 8;

/// Finds the closing `>` of an HTML tag starting at `from`, respecting single/double quotes.
fn find_html_tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    enum State {
        BeforeName,
        Name,
        AfterName,
        BeforeValue,
        Unquoted,
        Quoted(u8),
    }
    use State::*;

    let mut state = BeforeName;
    for (i, &b) in bytes.iter().enumerate().skip(from) {
        state = match state {
            Quoted(quote) if b == quote => BeforeName,
            Quoted(quote) => Quoted(quote),
            _ if b == b'>' => return Some(i),
            Name | AfterName if b == b'=' => BeforeValue,
            Name | AfterName if b.is_ascii_whitespace() => AfterName,
            BeforeName | Name | AfterName if b == b'/' => BeforeName,
            BeforeName if b.is_ascii_whitespace() => BeforeName,
            BeforeName | Name | AfterName => Name,
            BeforeValue if b.is_ascii_whitespace() => BeforeValue,
            BeforeValue if matches!(b, b'\'' | b'"') => Quoted(b),
            BeforeValue => Unquoted,
            Unquoted if b.is_ascii_whitespace() => BeforeName,
            Unquoted => Unquoted,
        };
    }
    None
}

fn find_closing_tag_ci(lower: &str, from: usize, tag: &str) -> Option<(usize, usize)> {
    let needle = format!("</{tag}");
    let bytes = lower.as_bytes();
    let mut cursor = from;
    while let Some(tail) = lower.get(cursor..) {
        let rel = tail.find(&needle)?;
        let pos = cursor + rel;
        let after = pos + needle.len();
        let boundary = bytes
            .get(after)
            .is_some_and(|b| matches!(*b, b'>' | b'/') || b.is_ascii_whitespace());
        if boundary && let Some(gt) = find_html_tag_end(bytes, after) {
            return Some((pos, gt + 1));
        }
        cursor = after;
    }
    None
}

struct HtmlTag<'a> {
    start: usize,
    end: usize,
    name_end: usize,
    name: &'a str,
    closing: bool,
}

fn next_html_tag(lower: &str, mut cursor: usize) -> Option<HtmlTag<'_>> {
    let bytes = lower.as_bytes();
    loop {
        let start = cursor + lower.get(cursor..)?.find('<')?;
        if let Some(comment) = lower[start..].strip_prefix("<!--") {
            let end = if comment.starts_with('>') {
                1
            } else if comment.starts_with("->") {
                2
            } else {
                let bytes = comment.as_bytes();
                bytes.windows(3).enumerate().find_map(|(i, token)| {
                    if token == b"-->" {
                        Some(i + 3)
                    } else if token == b"--!" && bytes.get(i + 3) == Some(&b'>') {
                        Some(i + 4)
                    } else {
                        None
                    }
                })?
            };
            cursor = start + 4 + end;
            continue;
        }
        let closing = bytes.get(start + 1) == Some(&b'/');
        let name_start = if closing { start + 2 } else { start + 1 };
        if matches!(bytes.get(start + 1), Some(b'!' | b'?')) {
            cursor = start + 2 + lower[start + 2..].find('>')? + 1;
            continue;
        }
        if !bytes.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
            cursor = if closing {
                name_start + lower.get(name_start..)?.find('>')? + 1
            } else {
                start + 1
            };
            continue;
        }
        let name_end = name_start + bytes[name_start..]
            .iter()
            .position(|b| b.is_ascii_whitespace() || matches!(*b, b'/' | b'>'))?;
        let end = find_html_tag_end(bytes, name_end)?;
        return Some(HtmlTag {
            start,
            end,
            name_end,
            name: &lower[name_start..name_end],
            closing,
        });
    }
}

/// Marks selectable layer elements in a preview copy without changing the saved source.
pub fn marked_layer_html(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut markers = Vec::new();
    scan_artboard_layers(raw, &lower, |at, layer| markers.push((at, layer.id)));
    let mut markers = markers.into_iter().peekable();
    let mut marked = String::with_capacity(raw.len() + 36 * markers.len());
    let mut copy_from = 0;
    let mut cursor = 0;
    while let Some(tag) = next_html_tag(&lower, cursor) {
        cursor = tag.end + 1;
        if tag.closing {
            continue;
        }
        if markers.peek().is_some_and(|(at, _)| *at == tag.name_end)
            && let Some((at, id)) = markers.next()
        {
            use std::fmt::Write;
            marked.push_str(&raw[copy_from..at]);
            let _ = write!(marked, " data-studio-layer=\"{id}\"");
            copy_from = at;
        }

        // An authored attribute, even on an unselectable element, must not
        // masquerade as a Studio layer or intercept its selection.
        for (start, end, name, _) in html_attributes(&raw[tag.name_end..tag.end]) {
            if name.eq_ignore_ascii_case("data-studio-layer") {
                marked.push_str(&raw[copy_from..tag.name_end + start]);
                copy_from = tag.name_end + end;
            }
        }
        if tag.name == "plaintext" {
            break;
        }
        if is_raw_text_tag(tag.name) {
            let Some((_, after_close)) = find_closing_tag_ci(&lower, cursor, tag.name) else {
                break;
            };
            cursor = after_close;
        }
    }
    marked.push_str(&raw[copy_from..]);
    marked
}

fn is_raw_text_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "textarea" | "title" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript"
    )
}

fn truncate_layer_text(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn capitalize_tag(tag: &str) -> String {
    let mut chars = tag.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Parses structural and interactive HTML elements from an artboard into a hierarchical,
/// bounded FigCraft layer list (`DesignLayerNode`).
///
/// Uses ASCII-only byte scanning and checked `.get(...)` slicing so multibyte Unicode and
/// malformed HTML can never panic.
pub fn extract_artboard_layers(html: &str) -> Vec<DesignLayerNode> {
    let mut layers = Vec::new();
    scan_artboard_layers(html, &html.to_ascii_lowercase(), |_, layer| layers.push(layer));
    layers
}

fn scan_artboard_layers(html: &str, lower: &str, mut emit: impl FnMut(usize, DesignLayerNode)) {
    #[derive(Debug)]
    struct OpenContainer {
        tag: String,
        emitted: bool,
    }

    let mut stack: Vec<OpenContainer> = Vec::new();
    let mut cursor = 0usize;
    let mut count = 0;

    while count < MAX_DESIGN_LAYERS {
        let Some(HtmlTag {
            start: lt_pos,
            end: gt_pos,
            name_end,
            name: tag,
            closing: is_closing,
        }) = next_html_tag(lower, cursor)
        else {
            break;
        };

        if is_closing {
            // Pop matching open container from top of stack (handles mismatched tags gracefully).
            if let Some(idx) = stack.iter().rposition(|c| c.tag == tag) {
                stack.truncate(idx);
            }
            cursor = gt_pos + 1;
            continue;
        }

        // Raw text is not markup, even if it resembles an opening tag.
        if tag == "plaintext" {
            break;
        }
        if tag != "textarea" && is_raw_text_tag(tag) {
            let Some((_, after_close)) = find_closing_tag_ci(lower, gt_pos + 1, tag) else {
                break;
            };
            cursor = after_close;
            continue;
        }
        if matches!(tag, "head" | "template") {
            cursor = find_closing_tag_ci(lower, gt_pos + 1, tag)
                .map_or(gt_pos + 1, |(_, after_close)| after_close);
            continue;
        }

        let attrs = html.get(name_end..gt_pos).unwrap_or("");
        let self_closing = attrs.trim_end().ends_with('/');
        let is_void = self_closing
            || matches!(
                tag,
                "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
                    | "param" | "source" | "track" | "wbr"
            );

        let id_attr = extract_attr(attrs, "id").filter(|s| !s.is_empty());
        let classes: Vec<String> = extract_attr(attrs, "class")
            .map(|c| {
                c.split_ascii_whitespace()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let aria_label = extract_attr(attrs, "aria-label").filter(|s| !s.is_empty());

        let depth = stack
            .iter()
            .filter(|c| c.emitted)
            .count()
            .min(MAX_DESIGN_LAYER_DEPTH);

        let open_raw = html.get(lt_pos..=gt_pos).unwrap_or("");

        // 1. Structural container tags
        let is_semantic_container = matches!(
            tag,
            "header" | "nav" | "main" | "section" | "article" | "aside" | "footer" | "form"
        );
        if is_semantic_container || tag == "div" {
            let should_emit = is_semantic_container || id_attr.is_some() || !classes.is_empty();
            if should_emit {
                let name = if tag == "div" {
                    if let Some(ref id) = id_attr {
                        format!("#{id}")
                    } else if let Some(first_cls) = classes.first() {
                        format!(".{first_cls}")
                    } else {
                        "Div".to_string()
                    }
                } else if let Some(ref id) = id_attr {
                    format!("{tag}#{id}")
                } else if let Some(first_cls) = classes.first() {
                    format!("{tag}.{first_cls}")
                } else {
                    capitalize_tag(tag)
                };

                // Direct immediate text before the next child tag (or aria-label).
                let direct_text = html
                    .get(gt_pos + 1..)
                    .and_then(|rest| {
                        let end = rest.find('<').unwrap_or(rest.len());
                        rest.get(..end)
                    })
                    .map(|raw| truncate_layer_text(&decode_basic_entities(raw), 64))
                    .filter(|s| !s.is_empty())
                    .or(aria_label)
                    .unwrap_or_default();

                let snippet = if self_closing {
                    truncate_layer_text(open_raw, 220)
                } else {
                    truncate_layer_text(&format!("{open_raw}…</{tag}>"), 220)
                };

                emit(name_end, DesignLayerNode {
                    id: format!("layer-{count}-{tag}"),
                    tag: tag.to_string(),
                    name,
                    kind: DesignLayerKind::Frame,
                    depth,
                    classes,
                    text_preview: direct_text,
                    html_snippet: snippet,
                });
                count += 1;
            }
            if !is_void {
                stack.push(OpenContainer {
                    tag: tag.to_string(),
                    emitted: should_emit,
                });
            }
            cursor = gt_pos + 1;
            continue;
        }

        // 2. Vector `<svg>` block (emit one Vector layer and skip internal primitives)
        if tag == "svg" {
            let view_box = extract_attr(attrs, "viewBox").filter(|s| !s.is_empty());
            let name = aria_label
                .clone()
                .or_else(|| id_attr.as_ref().map(|id| format!("svg#{id}")))
                .or_else(|| classes.first().map(|c| format!("svg.{c}")))
                .unwrap_or_else(|| "Vector SVG".to_string());
            let text_preview = aria_label
                .or_else(|| view_box.map(|vb| format!("viewBox {vb}")))
                .unwrap_or_default();
            let snippet = truncate_layer_text(&format!("{open_raw}…</svg>"), 220);

            emit(name_end, DesignLayerNode {
                id: format!("layer-{count}-svg"),
                tag: "svg".to_string(),
                name,
                kind: DesignLayerKind::Vector,
                depth,
                classes,
                text_preview,
                html_snippet: snippet,
            });
            count += 1;

            if !is_void
                && let Some((_, after_close)) = find_closing_tag_ci(lower, gt_pos + 1, "svg")
            {
                cursor = after_close;
                continue;
            }
            cursor = gt_pos + 1;
            continue;
        }

        // 3. Image `<img>`
        if tag == "img" {
            let alt = extract_attr(attrs, "alt").filter(|s| !s.is_empty());
            let src = extract_attr(attrs, "src").filter(|s| !s.is_empty());
            let src_name = src
                .as_deref()
                .and_then(|s| s.rsplit('/').next())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let name = alt
                .clone()
                .or_else(|| aria_label.clone())
                .or_else(|| id_attr.as_ref().map(|id| format!("#{id}")))
                .or(src_name)
                .unwrap_or_else(|| "Image".to_string());
            let text_preview = alt
                .or(aria_label)
                .or(src)
                .map(|s| truncate_layer_text(&s, 80))
                .unwrap_or_default();

            emit(name_end, DesignLayerNode {
                id: format!("layer-{count}-img"),
                tag: "img".to_string(),
                name: truncate_layer_text(&name, 44),
                kind: DesignLayerKind::Image,
                depth,
                classes,
                text_preview,
                html_snippet: truncate_layer_text(open_raw, 220),
            });
            count += 1;
            cursor = gt_pos + 1;
            continue;
        }

        // 4. Form inputs `<input>` / `<textarea>`
        if matches!(tag, "input" | "textarea") {
            let input_type = extract_attr(attrs, "type")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if tag == "textarea" {
                        "textarea".to_string()
                    } else {
                        "text".to_string()
                    }
                });
            if !input_type.eq_ignore_ascii_case("hidden") {
                let placeholder = extract_attr(attrs, "placeholder").filter(|s| !s.is_empty());
                let field_name = extract_attr(attrs, "name").filter(|s| !s.is_empty());
                let label = placeholder
                    .clone()
                    .or_else(|| aria_label.clone())
                    .or_else(|| field_name.clone())
                    .or_else(|| id_attr.as_ref().map(|id| format!("#{id}")))
                    .unwrap_or_else(|| format!("Input ({input_type})"));
                let text_preview = placeholder
                    .or(aria_label)
                    .or(field_name)
                    .unwrap_or(input_type);

                let (snippet, next_cursor) = if tag == "textarea" {
                    (
                        truncate_layer_text(&format!("{open_raw}</textarea>"), 220),
                        find_closing_tag_ci(lower, gt_pos + 1, tag)
                            .map_or(html.len(), |(_, after_close)| after_close),
                    )
                } else {
                    (truncate_layer_text(open_raw, 220), gt_pos + 1)
                };

                emit(name_end, DesignLayerNode {
                    id: format!("layer-{count}-{tag}"),
                    tag: tag.to_string(),
                    name: truncate_layer_text(&label, 44),
                    kind: DesignLayerKind::Input,
                    depth,
                    classes,
                    text_preview: truncate_layer_text(&text_preview, 80),
                    html_snippet: snippet,
                });
                count += 1;
                cursor = next_cursor;
                continue;
            }
            cursor = if tag == "textarea" {
                find_closing_tag_ci(lower, gt_pos + 1, tag)
                    .map_or(html.len(), |(_, after_close)| after_close)
            } else {
                gt_pos + 1
            };
            continue;
        }

        // 5. Headings (`h1`..`h3`), buttons (`button`), links (`a`)
        if matches!(tag, "h1" | "h2" | "h3" | "button" | "a") {
            let (inner_text, next_cursor) = if !is_void
                && let Some((close_start, after_close)) =
                    find_closing_tag_ci(lower, gt_pos + 1, tag)
            {
                let raw_inner = html.get(gt_pos + 1..close_start).unwrap_or("");
                let cleaned = decode_basic_entities(&strip_inline_tags(raw_inner));
                (truncate_layer_text(&cleaned, 80), after_close)
            } else {
                (String::new(), gt_pos + 1)
            };

            let kind = match tag {
                "button" => DesignLayerKind::Button,
                "a" => {
                    let looks_like_btn = classes.iter().any(|c| {
                        let lc = c.to_ascii_lowercase();
                        lc == "btn" || lc.contains("btn-") || lc.contains("button")
                    });
                    if looks_like_btn {
                        DesignLayerKind::Button
                    } else {
                        DesignLayerKind::Text
                    }
                }
                _ => DesignLayerKind::Text,
            };

            let name = if !inner_text.is_empty() {
                truncate_layer_text(&inner_text, 44)
            } else if let Some(ref lbl) = aria_label {
                truncate_layer_text(lbl, 44)
            } else if let Some(ref id) = id_attr {
                format!("#{id}")
            } else if let Some(first_cls) = classes.first() {
                format!(".{first_cls}")
            } else {
                capitalize_tag(tag)
            };

            let snippet = if is_void {
                truncate_layer_text(open_raw, 220)
            } else {
                truncate_layer_text(&format!("{open_raw}{inner_text}</{tag}>"), 220)
            };

            emit(name_end, DesignLayerNode {
                id: format!("layer-{count}-{tag}"),
                tag: tag.to_string(),
                name,
                kind,
                depth,
                classes,
                text_preview: inner_text,
                html_snippet: snippet,
            });
            count += 1;
            cursor = next_cursor;
            continue;
        }

        cursor = gt_pos + 1;
    }
}

/// Parses an artboard HTML/CSS document into a rich, UTF-8-safe native `WireframeSummary`.
pub fn summarize_artboard_html(html: &str) -> WireframeSummary {
    let mut headings = Vec::new();
    for (level, tag) in [(1u8, "h1"), (2u8, "h2"), (3u8, "h3")] {
        for text in extract_all_tags(html, tag) {
            headings.push((level, text));
            if headings.len() >= 8 {
                break;
            }
        }
        if headings.len() >= 8 {
            break;
        }
    }

    let title = headings
        .iter()
        .find(|(lvl, _)| *lvl == 1)
        .map(|(_, t)| t.clone())
        .or_else(|| headings.first().map(|(_, t)| t.clone()))
        .or_else(|| extract_first_tag(html, "title"))
        .unwrap_or_else(|| "HTML Artboard".to_string());

    let paragraphs: Vec<String> = extract_all_tags(html, "p").into_iter().take(6).collect();
    let buttons: Vec<String> = extract_all_tags(html, "button")
        .into_iter()
        .take(8)
        .collect();
    let inputs = extract_inputs(html);
    let palette = extract_palette_swatches(html);

    let mut nav_links = Vec::new();
    for (_, nav_inner) in extract_tag_blocks(html, "nav")
        .into_iter()
        .chain(extract_tag_blocks(html, "header"))
    {
        for link in extract_all_tags(nav_inner, "a") {
            if !nav_links.contains(&link) {
                nav_links.push(link);
            }
            if nav_links.len() >= 6 {
                break;
            }
        }
        if nav_links.len() >= 6 {
            break;
        }
    }

    let mut badges = Vec::new();
    for (attrs, inner) in extract_tag_blocks(html, "span") {
        let cls = extract_attr(attrs, "class")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if cls.contains("pill")
            || cls.contains("badge")
            || cls.contains("chip")
            || cls.contains("tag")
        {
            let text = decode_basic_entities(&strip_inline_tags(inner));
            if !text.is_empty() && !badges.contains(&text) {
                badges.push(text);
            }
            if badges.len() >= 6 {
                break;
            }
        }
    }

    let mut cards = Vec::new();
    for tag in ["section", "article", "aside"] {
        for (_, inner) in extract_tag_blocks(html, tag) {
            let heading = extract_first_tag(inner, "h2")
                .or_else(|| extract_first_tag(inner, "h3"))
                .or_else(|| extract_first_tag(inner, "h1"));
            let body = extract_first_tag(inner, "p");
            let item_count =
                extract_tag_blocks(inner, "li").len() + extract_tag_blocks(inner, "button").len();
            if heading.is_some() || body.is_some() || item_count > 0 {
                cards.push(WireframeSection {
                    tag: tag.to_string(),
                    heading,
                    body,
                    item_count,
                });
                if cards.len() >= 6 {
                    break;
                }
            }
        }
        if cards.len() >= 6 {
            break;
        }
    }

    // Fallback: pick `<div class="...card...">` blocks if no semantic sections were found.
    if cards.is_empty() {
        for (attrs, inner) in extract_tag_blocks(html, "div") {
            let cls = extract_attr(attrs, "class")
                .unwrap_or_default()
                .to_ascii_lowercase();
            if cls.contains("card") || cls.contains("panel") || cls.contains("tier") {
                let heading = extract_first_tag(inner, "h2")
                    .or_else(|| extract_first_tag(inner, "h3"))
                    .or_else(|| extract_first_tag(inner, "h1"));
                let body = extract_first_tag(inner, "p");
                let item_count = extract_tag_blocks(inner, "li").len()
                    + extract_tag_blocks(inner, "button").len();
                if heading.is_some() || body.is_some() || item_count > 0 {
                    cards.push(WireframeSection {
                        tag: "card".to_string(),
                        heading,
                        body,
                        item_count,
                    });
                    if cards.len() >= 6 {
                        break;
                    }
                }
            }
        }
    }

    WireframeSummary {
        title,
        headings,
        paragraphs,
        nav_links,
        buttons,
        inputs,
        cards,
        palette,
        badges,
        line_count: html.lines().count(),
        byte_count: html.len(),
    }
}

fn strip_inline_tags(raw: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_basic_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&middot;", "·")
        .replace("&times;", "×")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
}

fn escape_html_text(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_html_attr(input: &str) -> String {
    escape_html_text(input)
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn starter_artboard_html(
    design_title: &str,
    artboard_title: &str,
    viewport: DesignViewport,
) -> String {
    let (w, h) = viewport.dimensions();
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{design_title} — {artboard_title}</title>
  <style>
    :root {{
      --surface: #141218;
      --surface-container: #211f26;
      --primary: #d0bcff;
      --on-primary: #381e72;
      --secondary-container: #4a4458;
      --on-surface: #e6e0e9;
      --muted: #cac4d0;
      --outline: #49454f;
    }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      min-height: 100vh;
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", sans-serif;
      background: var(--surface);
      color: var(--on-surface);
      display: grid;
      place-items: center;
      padding: 32px;
    }}
    .card {{
      width: min(720px, 100%);
      background: var(--surface-container);
      border: 1px solid var(--outline);
      border-radius: 28px;
      padding: 36px;
      box-shadow: 0 24px 60px rgba(0, 0, 0, 0.35);
    }}
    .pill {{
      display: inline-flex;
      align-items: center;
      gap: 8px;
      padding: 6px 14px;
      border-radius: 999px;
      background: var(--secondary-container);
      font-size: 12px;
      font-weight: 600;
      letter-spacing: 0.02em;
    }}
    h1 {{ margin: 18px 0 10px; font-size: 32px; line-height: 1.15; }}
    p {{ margin: 0 0 24px; color: var(--muted); line-height: 1.6; }}
    .actions {{ display: flex; gap: 12px; flex-wrap: wrap; }}
    .btn {{
      padding: 12px 22px;
      border-radius: 999px;
      font-weight: 600;
      font-size: 14px;
      border: 0;
      cursor: pointer;
    }}
    .btn-primary {{ background: var(--primary); color: var(--on-primary); }}
    .btn-tonal {{ background: var(--secondary-container); color: var(--on-surface); }}
  </style>
</head>
<body>
  <main class="card">
    <span class="pill">{viewport_label} · {w}×{h}</span>
    <h1>{artboard_title}</h1>
    <p>Artboard inside <strong>{design_title}</strong>. Ask your Coding Agent to iterate directly on this HTML file.</p>
    <div class="actions">
      <button class="btn btn-primary">Primary Action</button>
      <button class="btn btn-tonal">Secondary</button>
    </div>
  </main>
</body>
</html>
"#,
        design_title = escape_html_text(design_title),
        artboard_title = escape_html_text(artboard_title),
        viewport_label = viewport.label(),
        w = w,
        h = h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_tags_handles_multibyte_unicode_without_panicking() {
        // `'İ'` (U+0130) expands from 2 UTF-8 bytes to 3 bytes under `.to_lowercase()`,
        // which used to panic when slicing the original string with lowered byte offsets.
        let html = r#"
            <html>
              <head><title>İstanbul 🚀 Design</title></head>
              <body>
                <p>Öncesi İİİİİ Straße 日本語 🎨</p>
                <H1 class="hero">İstanbul ✨ Studio</H1>
                <pre>Not a paragraph</pre>
                <p>İkinci paragraf &amp; <strong>bold</strong></p>
                <BUTTON>Başla 🚀</BUTTON>
                <button>İptal</button>
              </body>
            </html>
        "#;

        assert_eq!(
            extract_first_tag(html, "h1").as_deref(),
            Some("İstanbul ✨ Studio")
        );
        let paragraphs = extract_all_tags(html, "p");
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(paragraphs[0], "Öncesi İİİİİ Straße 日本語 🎨");
        assert_eq!(paragraphs[1], "İkinci paragraf & bold");

        let buttons = extract_all_tags(html, "button");
        assert_eq!(buttons, vec!["Başla 🚀", "İptal"]);
    }

    #[test]
    fn summarize_artboard_extracts_sections_inputs_nav_and_palette() {
        let html = r##"
            <!doctype html>
            <html>
            <head>
              <style>
                :root {
                  --surface: #141218;
                  --primary: #d0bcff;
                  --accent: #0f8;
                }
              </style>
            </head>
            <body>
              <nav><a href="#home">Home</a><a href="#pricing">Pricing</a></nav>
              <span class="pill">Beta ✨</span>
              <h1>Meridian Launch</h1>
              <p>Ship expressive interfaces fast.</p>
              <input type="email" placeholder="you@company.com" />
              <textarea placeholder="Tell us about your team..."></textarea>
              <section>
                <h2>Starter</h2>
                <p>Free forever for solo builders.</p>
                <button>Get Started</button>
              </section>
              <section>
                <h2>Pro</h2>
                <p>Unlimited artboards &amp; agents.</p>
                <button>Upgrade</button>
              </section>
            </body>
            </html>
        "##;

        let summary = summarize_artboard_html(html);
        assert_eq!(summary.title, "Meridian Launch");
        assert_eq!(summary.nav_links, vec!["Home", "Pricing"]);
        assert_eq!(summary.badges, vec!["Beta ✨"]);
        assert_eq!(summary.buttons, vec!["Get Started", "Upgrade"]);
        assert_eq!(summary.inputs.len(), 2);
        assert_eq!(summary.inputs[0].input_type, "email");
        assert_eq!(summary.inputs[0].placeholder, "you@company.com");
        assert_eq!(summary.inputs[1].input_type, "textarea");
        assert_eq!(summary.cards.len(), 2);
        assert_eq!(summary.cards[0].heading.as_deref(), Some("Starter"));
        assert_eq!(summary.palette.len(), 3);
        assert_eq!(summary.palette[0].name.as_deref(), Some("surface"));
        assert_eq!(summary.palette[0].rgb, 0x141218);
        assert_eq!(summary.palette[2].rgb, 0x00ff88);
    }

    #[test]
    fn delete_design_and_path_traversal_protection() {
        let tmp = std::env::temp_dir().join(format!("term_emu_designs_del_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let doc = create_design(&tmp, "Marketing Site", DesignViewport::Desktop).unwrap();
        assert_eq!(list_designs(&tmp).len(), 1);

        // Path traversal attempts must be rejected
        assert!(delete_design(&tmp, "").is_err());
        assert!(delete_design(&tmp, "..").is_err());
        assert!(delete_design(&tmp, "../outside").is_err());
        assert!(delete_design(&tmp, "a/b").is_err());
        assert!(delete_design(&tmp, "a\\b").is_err());
        assert!(read_artboard_html(&tmp, "../escape", "home").is_err());
        assert!(write_artboard_html(&tmp, &doc.id, "../escape", "<html/>").is_err());

        // Nonexistent valid ID returns Ok(false)
        assert!(!delete_design(&tmp, "does-not-exist").unwrap());

        // Deleting existing design succeeds and removes directory
        assert!(delete_design(&tmp, &doc.id).unwrap());
        assert!(list_designs(&tmp).is_empty());
        assert!(!design_dir(&tmp, &doc.id).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn add_artboard_id_deduplication_survives_deletions() {
        let tmp = std::env::temp_dir().join(format!("term_emu_designs_dedup_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut doc = create_design(&tmp, "Dedup Test", DesignViewport::Desktop).unwrap();
        assert_eq!(doc.artboards.len(), 1);
        assert_eq!(doc.artboards[0].id, "home");

        let ab2 = add_artboard(&tmp, &mut doc, "Home").unwrap();
        assert_eq!(ab2.id, "home-2");
        let ab3 = add_artboard(&tmp, &mut doc, "Home").unwrap();
        assert_eq!(ab3.id, "home-3");
        assert_eq!(
            doc.artboards.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec!["home", "home-2", "home-3"]
        );

        // Delete middle artboard "home-2", leaving ["home", "home-3"]
        assert!(delete_artboard(&tmp, &mut doc, "home-2").unwrap());
        assert_eq!(
            doc.artboards.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec!["home", "home-3"]
        );

        // Adding another "Home" must NOT collide with "home-3"
        let ab_next = add_artboard(&tmp, &mut doc, "Home").unwrap();
        assert_ne!(ab_next.id, "home-3");
        assert_eq!(ab_next.id, "home-2");

        // Adding yet another "Home" must skip both "home-2" and "home-3" -> "home-4"
        let ab_fourth = add_artboard(&tmp, &mut doc, "Home").unwrap();
        assert_eq!(ab_fourth.id, "home-4");

        let unique_ids: HashSet<&str> = doc.artboards.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(unique_ids.len(), doc.artboards.len());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn list_designs_skips_invalid_doc_and_artboard_ids() {
        let tmp = std::env::temp_dir().join(format!("term_emu_designs_list_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        // Malicious design with traversal doc.id must be skipped entirely
        let bad_dir = designs_root(&tmp).join("bad-entry");
        fs::create_dir_all(&bad_dir).unwrap();
        let bad_doc = DesignDoc {
            id: "../escape".to_string(),
            title: "Evil".to_string(),
            viewport: DesignViewport::Desktop,
            artboards: vec![],
        };
        fs::write(
            bad_dir.join("design.json"),
            serde_json::to_string_pretty(&bad_doc).unwrap(),
        )
        .unwrap();

        // Valid design containing one valid artboard and one invalid traversal artboard
        let mixed_dir = designs_root(&tmp).join("mixed");
        fs::create_dir_all(&mixed_dir).unwrap();
        let mixed_doc = DesignDoc {
            id: "mixed".to_string(),
            title: "Mixed".to_string(),
            viewport: DesignViewport::Desktop,
            artboards: vec![
                Artboard {
                    id: "home".to_string(),
                    title: "Home".to_string(),
                    cell: ArtboardCell::default(),
                    notes: String::new(),
                },
                Artboard {
                    id: "../sneaky".to_string(),
                    title: "Sneaky".to_string(),
                    cell: ArtboardCell::default(),
                    notes: String::new(),
                },
            ],
        };
        fs::write(
            mixed_dir.join("design.json"),
            serde_json::to_string_pretty(&mixed_doc).unwrap(),
        )
        .unwrap();

        let listed = list_designs(&tmp);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "mixed");
        assert_eq!(listed[0].artboards.len(), 1);
        assert_eq!(listed[0].artboards[0].id, "home");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discover_mockup_files_finds_svg_and_figcraft_and_skips_ignored_dirs() {
        let tmp = std::env::temp_dir().join(format!("term_emu_mockups_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs/mockups/figcraft")).unwrap();
        fs::create_dir_all(tmp.join("designs/nested")).unwrap();
        fs::create_dir_all(tmp.join("designs/node_modules/pkg")).unwrap();
        fs::create_dir_all(tmp.join(".term-emu/designs/app")).unwrap();
        // Depth > 4 under docs/mockups should be ignored
        fs::create_dir_all(tmp.join("docs/mockups/a/b/c/d/e")).unwrap();

        fs::write(
            tmp.join("docs/mockups/figcraft/01-home.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
        )
        .unwrap();
        fs::write(
            tmp.join("docs/mockups/figcraft/00-overview.figcraft"),
            "figcraft-data",
        )
        .unwrap();
        fs::write(
            tmp.join("designs/nested/card.SVG"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
        )
        .unwrap();
        fs::write(
            tmp.join("designs/node_modules/pkg/ignored.svg"),
            "<svg></svg>",
        )
        .unwrap();
        fs::write(
            tmp.join("docs/mockups/a/b/c/d/e/too-deep.svg"),
            "<svg></svg>",
        )
        .unwrap();
        fs::write(
            tmp.join(".term-emu/designs/app/home.svg"),
            "<svg></svg>",
        )
        .unwrap();
        fs::write(tmp.join("docs/mockups/readme.md"), "not a mockup").unwrap();

        let found = discover_mockup_files(&tmp);
        let rels: Vec<&str> = found.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(
            rels,
            vec![
                ".term-emu/designs/app/home.svg",
                "designs/nested/card.SVG",
                "docs/mockups/figcraft/00-overview.figcraft",
                "docs/mockups/figcraft/01-home.svg",
            ]
        );
        assert_eq!(found[2].kind, MockupFileKind::FigCraft);
        assert_eq!(found[3].kind, MockupFileKind::Svg);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn export_artboard_svg_writes_layered_vector_svg_and_blocks_traversal() {
        let tmp = std::env::temp_dir().join(format!("term_emu_svg_export_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let doc = create_design(&tmp, "FigCraft Export", DesignViewport::Desktop).unwrap();
        let ab = &doc.artboards[0];
        let html = r##"
            <!doctype html>
            <html>
            <head>
              <style>
                :root { --surface: #141218; --primary: #d0bcff; }
              </style>
            </head>
            <body>
              <nav><a href="#">Home</a><a href="#">Pricing</a></nav>
              <span class="pill">M3 Expressive</span>
              <h1>Ship &amp; Polish Fast</h1>
              <p>Editable vector export for FigCraft.</p>
              <button>Launch Studio</button>
              <button>Docs</button>
              <input type="email" placeholder="team@studio.dev" />
              <section>
                <h2>Vector Layers</h2>
                <p>Clean SVG groups ready to inspect.</p>
              </section>
            </body>
            </html>
        "##;

        let svg_path = export_artboard_svg(&tmp, &doc, ab, html).unwrap();
        assert_eq!(
            svg_path,
            design_dir(&tmp, &doc.id).join(format!("{}.svg", ab.id))
        );
        let svg_raw = fs::read_to_string(&svg_path).unwrap();
        assert!(svg_raw.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg_raw.contains("viewBox=\"0 0 1440 900\""));
        assert!(svg_raw.contains("id=\"artboard-frame\""));
        assert!(svg_raw.contains("id=\"palette-swatches\""));
        assert!(svg_raw.contains("id=\"navigation\""));
        assert!(svg_raw.contains("id=\"hero-content\""));
        assert!(svg_raw.contains("id=\"buttons\""));
        assert!(svg_raw.contains("id=\"form-controls\""));
        assert!(svg_raw.contains("id=\"cards-grid\""));
        assert!(svg_raw.contains("Ship &amp; Polish Fast"));

        // Path traversal must be rejected
        let mut evil_doc = doc.clone();
        evil_doc.id = "../escape".to_string();
        assert!(export_artboard_svg(&tmp, &evil_doc, ab, html).is_err());

        let mut evil_ab = ab.clone();
        evil_ab.id = "../bad".to_string();
        assert!(export_artboard_svg(&tmp, &doc, &evil_ab, html).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extract_artboard_layers_parses_hierarchy_depth_and_kinds() {
        let html = r##"
            <!doctype html>
            <html>
            <head>
              <title>Ignored Head Title</title>
              <style>.card { color: #fff; }</style>
            </head>
            <body>
              <header id="top-bar" class="topbar sticky">
                <nav class="primary-nav">
                  <a href="#home">Home</a>
                  <a href="#cta" class="btn btn-primary">Sign Up</a>
                </nav>
              </header>
              <main class="workspace">
                <div>
                  <h1>Ship Faster</h1>
                </div>
                <section id="pricing" class="grid">
                  <h2>Pro Plan</h2>
                  <form class="signup-form">
                    <input type="email" placeholder="you@company.com" />
                    <button class="submit-btn">Start Trial</button>
                  </form>
                  <img src="/assets/hero.png" alt="Product Preview" />
                  <svg viewBox="0 0 24 24" aria-label="Spark Icon"><path d="M0 0h24v24H0z"/></svg>
                </section>
              </main>
              <footer><p>Copyright</p></footer>
            </body>
            </html>
        "##;

        let layers = extract_artboard_layers(html);
        let summary: Vec<(&str, &str, DesignLayerKind, usize)> = layers
            .iter()
            .map(|n| (n.tag.as_str(), n.name.as_str(), n.kind, n.depth))
            .collect();

        assert_eq!(
            summary,
            vec![
                ("header", "header#top-bar", DesignLayerKind::Frame, 0),
                ("nav", "nav.primary-nav", DesignLayerKind::Frame, 1),
                ("a", "Home", DesignLayerKind::Text, 2),
                ("a", "Sign Up", DesignLayerKind::Button, 2),
                ("main", "main.workspace", DesignLayerKind::Frame, 0),
                // Plain <div> without id/class does not emit a noisy node or inflate depth
                ("h1", "Ship Faster", DesignLayerKind::Text, 1),
                ("section", "section#pricing", DesignLayerKind::Frame, 1),
                ("h2", "Pro Plan", DesignLayerKind::Text, 2),
                ("form", "form.signup-form", DesignLayerKind::Frame, 2),
                ("input", "you@company.com", DesignLayerKind::Input, 3),
                ("button", "Start Trial", DesignLayerKind::Button, 3),
                ("img", "Product Preview", DesignLayerKind::Image, 2),
                ("svg", "Spark Icon", DesignLayerKind::Vector, 2),
                ("footer", "Footer", DesignLayerKind::Frame, 0),
            ]
        );
        assert_eq!(layers[0].classes, vec!["topbar", "sticky"]);
        assert_eq!(layers[9].text_preview, "you@company.com");
        assert_eq!(layers[10].text_preview, "Start Trial");
        assert!(layers[10].html_snippet.contains("Start Trial"));
    }

    #[test]
    fn extract_artboard_layers_handles_class_id_naming_and_unicode() {
        let html = r##"
            <!-- <section id="commented-out"><h1>Hidden</h1></section> -->
            <script>const x = "<button>Not a layer</button>";</script>
            <div id="hero-card" class="glass elevated">
              <div class="inner-wrap">
                <h3>İstanbul ✨ Tasarım</h3>
                <button>Başla 🚀</button>
              </div>
            </div>
        "##;

        let layers = extract_artboard_layers(html);
        assert_eq!(layers.len(), 4);
        assert_eq!(layers[0].name, "#hero-card");
        assert_eq!(layers[0].depth, 0);
        assert_eq!(layers[0].classes, vec!["glass", "elevated"]);
        assert_eq!(layers[1].name, ".inner-wrap");
        assert_eq!(layers[1].depth, 1);
        assert_eq!(layers[2].name, "İstanbul ✨ Tasarım");
        assert_eq!(layers[2].kind, DesignLayerKind::Text);
        assert_eq!(layers[2].depth, 2);
        assert_eq!(layers[3].name, "Başla 🚀");
        assert_eq!(layers[3].kind, DesignLayerKind::Button);
        assert_eq!(layers[3].depth, 2);
    }

    #[test]
    fn extract_artboard_layers_bounds_output_on_large_html() {
        let mut huge = String::from("<main>");
        for i in 0..200 {
            huge.push_str(&format!(
                "<section class=\"s-{i}\"><h2>Heading {i}</h2><button>Action {i}</button></section>"
            ));
        }
        huge.push_str("</main>");

        let layers = extract_artboard_layers(&huge);
        assert_eq!(layers.len(), MAX_DESIGN_LAYERS);

        // Deeply nested sections should cap depth cleanly at MAX_DESIGN_LAYER_DEPTH
        let mut deep = String::new();
        for _ in 0..20 {
            deep.push_str("<section>");
        }
        deep.push_str("<h1>Deep Leaf</h1>");
        for _ in 0..20 {
            deep.push_str("</section>");
        }
        let deep_layers = extract_artboard_layers(&deep);
        assert!(deep_layers.iter().all(|n| n.depth <= MAX_DESIGN_LAYER_DEPTH));
        assert!(deep_layers.iter().any(|n| n.tag == "h1" && n.depth == MAX_DESIGN_LAYER_DEPTH));
    }

    #[test]
    fn duplicate_artboard_copies_html_and_assigns_unique_id() {
        let tmp = std::env::temp_dir().join(format!("term_emu_dup_ab_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut doc = create_design(&tmp, "Dup Studio", DesignViewport::Laptop).unwrap();
        let custom_html = "<html><body><h1>Custom Hero</h1></body></html>";
        write_artboard_html(&tmp, &doc.id, "home", custom_html).unwrap();

        let dup = duplicate_artboard(&tmp, &mut doc, "home").unwrap();
        assert_eq!(dup.id, "home-copy");
        assert_eq!(dup.title, "Home Copy");
        assert_eq!(doc.artboards.len(), 2);
        assert_eq!(read_artboard_html(&tmp, &doc.id, &dup.id).unwrap(), custom_html);

        let dup2 = duplicate_artboard(&tmp, &mut doc, "home").unwrap();
        assert_eq!(dup2.id, "home-copy-2");

        let _ = fs::remove_dir_all(&tmp);
    }
}

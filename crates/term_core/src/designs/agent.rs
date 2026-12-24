use super::{
    Artboard, ArtboardCell, DESIGN_WRITES, DesignDoc, DesignViewport, artboard_html_path,
    discover_mockup_files, extract_artboard_layers, list_designs, load_design, publish_artboard,
    publish_new_design, read_artboard_html, slugify, write_storage_file,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

/// Inspect returns source and layers. Capture returns source for the renderer.
/// Update and capture require the revision from inspect or a successful write.
pub fn agent_design_request(root: &Path, action: &str, args: &Value) -> Result<Value> {
    let args = args.as_object().context("design arguments must be an object")?;
    match action {
        "list" => Ok(json!({
            "designs": list_designs(root).iter().map(|doc| json!({
                "id": doc.id,
                "title": doc.title,
                "viewport": viewport_name(doc.viewport),
                "artboards": doc.artboards,
            })).collect::<Vec<_>>(),
            "mockups": discover_mockup_files(root).iter().map(|file| json!({
                "name": file.name,
                "rel_path": file.rel_path,
                "kind": file.kind,
            })).collect::<Vec<_>>(),
        })),
        "create" => create(root, args),
        "inspect" | "update" | "capture" => access_artboard(root, action, args),
        _ => bail!("unknown design action: {action}"),
    }
}

fn create(root: &Path, args: &Map<String, Value>) -> Result<Value> {
    let html = required_html(args)?;
    let title = required_text(args, "artboard_title")?.trim();
    let design_id = optional_text(args, "design_id")?;
    let design_title = optional_text(args, "design_title")?.map(str::trim);
    let viewport = requested_viewport(args)?.unwrap_or_default();
    let root = root.canonicalize().context("cannot resolve project root")?;
    let _guard = DESIGN_WRITES.lock();
    let existing = match (design_id, design_title) {
        (Some(_), Some(_)) => bail!("provide either design_id or design_title, not both"),
        (Some(id), None) => Some(load_design(&root, id)?),
        (None, Some(title)) => {
            let mut matches = list_designs(&root)
                .into_iter()
                .filter(|doc| doc.title.eq_ignore_ascii_case(title));
            let doc = matches.next();
            if matches.next().is_some() {
                bail!("design title {title:?} is ambiguous; provide design_id");
            }
            doc
        }
        (None, None) => None,
    };
    if let Some(mut doc) = existing {
        let artboard = publish_artboard(&root, &mut doc, title.to_owned(), String::new(), html)?;
        Ok(artboard_metadata(
            &doc,
            &artboard,
            doc.viewport,
            revision(&root, &doc, &artboard, html),
        ))
    } else {
        let doc = publish_new_design(
            &root,
            DesignDoc {
                id: String::new(),
                title: design_title.unwrap_or(title).to_owned(),
                viewport,
                artboards: vec![Artboard {
                    id: slugify(title),
                    title: title.to_owned(),
                    cell: ArtboardCell::default(),
                    notes: String::new(),
                }],
            },
            html,
        )?;
        let artboard = &doc.artboards[0];
        Ok(artboard_metadata(
            &doc,
            artboard,
            doc.viewport,
            revision(&root, &doc, artboard, html),
        ))
    }
}

fn access_artboard(root: &Path, action: &str, args: &Map<String, Value>) -> Result<Value> {
    let design_id = required_text(args, "design_id")?;
    let artboard_id = required_text(args, "artboard_id")?;
    let expected = if action == "inspect" {
        None
    } else {
        Some(required_text(args, "revision")?)
    };
    let replacement = if action == "update" {
        Some(required_html(args)?)
    } else {
        None
    };
    let viewport = if action == "capture" {
        requested_viewport(args)?
    } else {
        None
    };
    let root = root.canonicalize().context("cannot resolve project root")?;
    let guard = DESIGN_WRITES.lock();
    let doc = load_design(&root, design_id)?;
    let artboard = doc
        .artboards
        .iter()
        .find(|artboard| artboard.id == artboard_id)
        .ok_or_else(|| anyhow!("artboard not found: {artboard_id}"))?;
    let html = read_artboard_html(&root, design_id, artboard_id)?;
    let current_revision = revision(&root, &doc, artboard, &html);
    if expected.is_some_and(|expected| expected != current_revision) {
        bail!("revision conflict for {design_id}/{artboard_id}; inspect the artboard again");
    }
    if let Some(replacement) = replacement {
        let next_revision = if html == replacement {
            current_revision
        } else {
            write_storage_file(
                &root,
                &artboard_html_path(&root, design_id, artboard_id),
                replacement.as_bytes(),
            )?;
            revision(&root, &doc, artboard, replacement)
        };
        return Ok(artboard_metadata(&doc, artboard, doc.viewport, next_revision));
    }
    drop(guard);
    let mut response = artboard_metadata(
        &doc,
        artboard,
        viewport.unwrap_or(doc.viewport),
        current_revision,
    );
    if action == "inspect" {
        response["layers"] = serde_json::to_value(extract_artboard_layers(&html))?;
    }
    response["html"] = Value::String(html);
    Ok(response)
}

fn required_html(args: &Map<String, Value>) -> Result<&str> {
    args.get("html")
        .and_then(Value::as_str)
        .context("html must be a string")
}

fn required_text<'a>(args: &'a Map<String, Value>, name: &str) -> Result<&'a str> {
    optional_text(args, name)?.ok_or_else(|| anyhow!("missing required field: {name}"))
}

fn optional_text<'a>(args: &'a Map<String, Value>, name: &str) -> Result<Option<&'a str>> {
    args.get(name)
        .map(|value| {
            value
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| anyhow!("{name} must be a nonempty string"))
        })
        .transpose()
}

fn requested_viewport(args: &Map<String, Value>) -> Result<Option<DesignViewport>> {
    Ok(match optional_text(args, "viewport")? {
        None => None,
        Some("desktop") => Some(DesignViewport::Desktop),
        Some("tablet") => Some(DesignViewport::Tablet),
        Some("mobile") => Some(DesignViewport::Phone),
        Some(_) => bail!("viewport must be desktop, tablet, or mobile"),
    })
}

fn viewport_name(viewport: DesignViewport) -> &'static str {
    match viewport {
        DesignViewport::Desktop => "desktop",
        DesignViewport::Laptop => "laptop",
        DesignViewport::Tablet => "tablet",
        DesignViewport::Phone => "mobile",
    }
}

fn revision(root: &Path, doc: &DesignDoc, artboard: &Artboard, html: &str) -> String {
    let mut hash = DefaultHasher::new();
    (
        root,
        &doc.id,
        &doc.title,
        doc.viewport,
        &artboard.id,
        &artboard.title,
        html,
    )
        .hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn artboard_metadata(
    doc: &DesignDoc,
    artboard: &Artboard,
    viewport: DesignViewport,
    revision: String,
) -> Value {
    json!({
        "design_id": doc.id,
        "design_title": doc.title,
        "artboard_id": artboard.id,
        "artboard_title": artboard.title,
        "viewport": viewport_name(viewport),
        "revision": revision,
    })
}

#[cfg(test)]
mod tests;

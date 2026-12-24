use super::super::{add_artboard, create_design, design_dir, designs_root};
use super::*;
use std::fs;

#[test]
fn queued_editor_operations_keep_new_agent_artboards() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let mut stale = create_design(root, "Product", DesignViewport::Desktop).unwrap();
    let result = agent_design_request(root, "create", &json!({
        "design_id": stale.id, "artboard_title": "Agent", "html": "<p>Agent</p>"
    })).unwrap();
    super::super::set_design_viewport(root, &stale.id, DesignViewport::Tablet).unwrap();
    add_artboard(root, &mut stale, "User").unwrap();
    assert_eq!(stale.viewport, DesignViewport::Tablet);
    assert!(stale.artboards.iter().any(|board| board.id == result["artboard_id"]));
}

#[test]
fn create_preserves_existing_artboards_and_inherits_viewport() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let original = agent_design_request(root, "create", &json!({
        "design_title": "Product",
        "artboard_title": "Home",
        "viewport": "mobile",
        "html": "<h1>Original</h1>",
    })).unwrap();
    let design_id = original["design_id"].as_str().unwrap();
    let first_id = original["artboard_id"].as_str().unwrap();
    let untracked = design_dir(root, design_id).join("home-2");
    fs::create_dir(&untracked).unwrap();
    fs::write(untracked.join("index.html"), "untracked work").unwrap();

    let appended = agent_design_request(root, "create", &json!({
        "design_title": "PRODUCT",
        "artboard_title": "Home",
        "viewport": "desktop",
        "html": "<h1>New</h1>",
    })).unwrap();
    assert_eq!(appended["design_id"], design_id);
    assert_eq!(appended["viewport"], "mobile");
    assert_ne!(appended["artboard_id"], first_id);
    assert_eq!(fs::read_to_string(untracked.join("index.html")).unwrap(), "untracked work");
    assert_eq!(read_artboard_html(root, design_id, first_id).unwrap(), "<h1>Original</h1>");
    assert_eq!(
        read_artboard_html(root, design_id, appended["artboard_id"].as_str().unwrap()).unwrap(),
        "<h1>New</h1>",
    );

    let mockup = root.join("docs/mockups");
    fs::create_dir_all(&mockup).unwrap();
    fs::write(mockup.join("external.svg"), "<svg/>").unwrap();
    let listed = agent_design_request(root, "list", &json!({})).unwrap();
    assert_eq!(listed["designs"][0]["artboards"][1]["id"], appended["artboard_id"]);
    assert_eq!(listed["mockups"][0]["rel_path"], "docs/mockups/external.svg");
}

#[test]
fn capture_and_update_require_revision_from_the_same_project() {
    let project = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let root = project.path();
    let create = json!({ "artboard_title": "Home", "html": "<h1>First</h1>" });
    let created = agent_design_request(root, "create", &create).unwrap();
    agent_design_request(other.path(), "create", &create).unwrap();
    let mut target = json!({
        "design_id": created["design_id"],
        "artboard_id": created["artboard_id"],
        "revision": created["revision"],
    });
    assert!(agent_design_request(other.path(), "capture", &target)
        .unwrap_err().to_string().contains("revision conflict"));

    target["viewport"] = json!("mobile");
    let capture = agent_design_request(root, "capture", &target).unwrap();
    assert_eq!(capture["viewport"], "mobile");
    assert_eq!(capture["html"], "<h1>First</h1>");

    target["html"] = json!(" <button>Second</button>\n");
    let updated = agent_design_request(root, "update", &target).unwrap();
    assert_ne!(updated["revision"], target["revision"]);
    assert_eq!(updated["viewport"], "desktop");
    target["html"] = json!("<p>Stale</p>");
    for action in ["capture", "update"] {
        assert!(agent_design_request(root, action, &target)
            .unwrap_err().to_string().contains("revision conflict"));
    }
    let latest = agent_design_request(root, "inspect", &target).unwrap();
    assert_eq!(latest["revision"], updated["revision"]);
    assert_eq!(latest["html"], " <button>Second</button>\n");
    assert_eq!(latest["layers"][0]["kind"], "button");
}

#[test]
fn ambiguous_design_titles_require_ids() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    create_design(root, "Same", DesignViewport::Desktop).unwrap();
    create_design(root, "Same", DesignViewport::Tablet).unwrap();
    assert!(agent_design_request(root, "create", &json!({
        "design_title": "Same",
        "artboard_title": "New",
        "html": "<h1>New</h1>",
    })).unwrap_err().to_string().contains("ambiguous"));
    assert!(list_designs(root).iter().all(|doc| doc.artboards.len() == 1));
}

#[cfg(unix)]
#[test]
fn design_and_mockup_access_do_not_follow_symlinks() {
    use std::os::unix::fs::symlink;

    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = project.path();
    let outside_doc = create_design(outside.path(), "Outside", DesignViewport::Desktop).unwrap();
    symlink(outside.path().join(".term-emu"), root.join(".term-emu")).unwrap();
    assert!(list_designs(root).is_empty());
    assert!(agent_design_request(root, "inspect", &json!({
        "design_id": outside_doc.id,
        "artboard_id": "home",
    })).unwrap_err().to_string().contains("symlink"));
    assert!(agent_design_request(root, "create", &json!({
        "artboard_title": "Still outside",
        "html": "<h1>Never written</h1>",
    })).unwrap_err().to_string().contains("symlink"));
    assert_eq!(list_designs(outside.path()), vec![outside_doc]);

    fs::remove_file(root.join(".term-emu")).unwrap();
    let mut doc = create_design(root, "Local", DesignViewport::Desktop).unwrap();
    let path = artboard_html_path(root, &doc.id, "home");
    let outside_file = outside.path().join("never-touch.html");
    fs::write(&outside_file, "private").unwrap();
    fs::remove_file(&path).unwrap();
    symlink(&outside_file, &path).unwrap();
    assert!(agent_design_request(root, "update", &json!({
        "design_id": doc.id, "artboard_id": "home", "revision": "wrong", "html": "changed",
    })).unwrap_err().to_string().contains("symlink"));
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "private");

    symlink(outside.path(), root.join("docs")).unwrap();
    fs::create_dir(outside.path().join("mockups")).unwrap();
    fs::write(outside.path().join("mockups/private.svg"), "<svg/>").unwrap();
    assert!(discover_mockup_files(root).is_empty());

    let meta = designs_root(root).join(&doc.id).join("design.json");
    fs::remove_file(&meta).unwrap();
    symlink(&outside_file, meta).unwrap();
    assert!(add_artboard(root, &mut doc, "Unpublished").is_err());
    assert_eq!(doc.artboards.len(), 1);
    assert!(!design_dir(root, &doc.id).join("unpublished").exists());
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "private");
}

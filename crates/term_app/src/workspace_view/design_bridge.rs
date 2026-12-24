use super::*;
use serde_json::{Value, json};
use term_core::designs::agent_design_request;

pub(super) struct Request {
    pub request_id: String,
    pub space_id: String,
    pub implicit_space: bool,
    pub pane_id: Option<PaneId>,
    pub action: String,
    pub args: Value,
}

fn resolve_space<'a>(
    model: &'a WorkspaceModel,
    pane: Option<PaneId>,
    requested: &str,
    implicit: bool,
    primary: impl FnOnce(PaneId) -> Option<SpaceId>,
) -> Result<&'a Space, &'static str> {
    if let Some(pane) = pane {
        let id = model
            .find_pane_location(pane)
            .map(|(id, _)| id)
            .or_else(|| primary(pane))
            .ok_or("The requesting pane has closed")?;
        if !requested.is_empty() && requested != id.0.to_string() {
            return Err("The requesting pane belongs to a different space. List designs again.");
        }
        return model.space(id).ok_or("Space no longer exists");
    }
    if implicit && requested != model.active_space_id.0.to_string() {
        return Err("The active space changed. List designs again or specify a space ID.");
    }
    model
        .spaces
        .iter()
        .find(|space| space.id.0.to_string() == requested)
        .ok_or("Unknown space. List designs again.")
}

impl WorkspaceView {
    pub(super) fn handle_design_request(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bridge) = self.app_bridge.clone() else {
            return;
        };
        let Request {
            request_id,
            space_id,
            implicit_space,
            pane_id,
            action,
            args,
        } = request;
        if !bridge.design_pending(&request_id) {
            return;
        }
        let space = match resolve_space(&self.model, pane_id, &space_id, implicit_space, |pane| {
            self.find_primary_agent_space(pane, cx)
        }) {
            Ok(space) => space,
            Err(error) => return bridge.complete_design(&request_id, 409, json!({"error":error})),
        };
        let sid = space.id;
        let root = space.root_dir.clone();
        if matches!(action.as_str(), "create" | "update") {
            let canonical = root.canonicalize().ok();
            let studios: Vec<_> = self
                .pane_surfaces
                .values()
                .chain(self.primary_view_surfaces.values())
                .filter_map(|surface| {
                    let PaneSurface::DesignStudio(view) = surface else {
                        return None;
                    };
                    let dir = &view.read(cx).root_dir;
                    (dir == &root
                        || canonical
                            .as_ref()
                            .is_some_and(|path| dir.canonicalize().as_ref().ok() == Some(path)))
                    .then(|| view.clone())
                })
                .collect();
            let design = args["design_id"].as_str().unwrap_or_default();
            let board = args["artboard_id"].as_str().unwrap_or_default();
            // Do not yield between checking local drafts, committing and updating
            // open editors. Otherwise a keystroke can be lost during the write.
            if action == "update"
                && studios
                    .iter()
                    .any(|view| view.read(cx).design_busy(design, board))
            {
                return bridge.complete_design(&request_id, 409, json!({"error":"Studio has an unsaved edit or a save in progress. Save first, then inspect again."}));
            }
            let mut result = match agent_design_request(&root, &action, &args) {
                Ok(value) => value,
                Err(error) => {
                    return bridge.complete_design(
                        &request_id,
                        409,
                        json!({"error":error.to_string()}),
                    );
                }
            };
            for view in studios {
                view.update(cx, |studio, cx| {
                    if let Some(html) = args["html"].as_str().filter(|_| action == "update") {
                        studio.accept_design_update(design, board, html, cx);
                    } else {
                        studio.refresh_designs(cx);
                    }
                });
            }
            result["space_id"] = json!(sid.0);
            bridge.complete_design(&request_id, 200, result);
            if self.model.active_space_id == sid {
                self.refresh_app_bridge_disk_assets(cx);
            }
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let capture = action == "capture";
            let result = cx
                .background_spawn(async move { agent_design_request(&root, &action, &args) })
                .await;
            let mut result = match result {
                Ok(value) => value,
                Err(error) => {
                    return bridge.complete_design(
                        &request_id,
                        409,
                        json!({"error":error.to_string()}),
                    );
                }
            };
            result["space_id"] = json!(sid.0);
            if !capture {
                return bridge.complete_design(&request_id, 200, result);
            }
            let Some(viewport) = result["viewport"]
                .as_str()
                .and_then(term_core::parse_design_viewport)
            else {
                return bridge.complete_design(
                    &request_id,
                    400,
                    json!({"error":"Unsupported viewport"}),
                );
            };
            let fields = result.as_object_mut().expect("inspection object");
            let Some(Value::String(html)) = fields.remove("html") else {
                return bridge.complete_design(
                    &request_id,
                    500,
                    json!({"error":"Missing artboard source"}),
                );
            };
            let (width, height) = viewport.dimensions();
            let _ = this.update_in(cx, |_, window, cx| {
                if !bridge.design_pending(&request_id) {
                    return;
                }
                crate::design_capture::capture_design(window, cx, html, viewport, move |png| {
                    match png {
                        Ok(png) => {
                            result["width"] = json!(width);
                            result["height"] = json!(height);
                            result["png_base64"] = Value::String(png);
                            bridge.complete_design(&request_id, 200, result);
                        }
                        Err(error) => {
                            bridge.complete_design(&request_id, 500, json!({"error":error}))
                        }
                    }
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn design_request_never_follows_focus_or_falls_back_after_pane_close() {
        let mut model = WorkspaceModel::new_default(PathBuf::from("/a"));
        let original = model.active_space_id;
        let pane = model.focused_pane_id().unwrap();
        let (other, _, _) = model.create_space("other", PathBuf::from("/b"), None);
        model.select_space(other);
        let resolve =
            |pane, requested: &str| resolve_space(&model, pane, requested, false, |_| None);
        assert_eq!(resolve(Some(pane), "").unwrap().id, original);
        let synthetic = PaneId::new();
        let primary = |id| (id == synthetic).then_some(original);
        assert_eq!(
            resolve_space(&model, Some(synthetic), "", false, primary)
                .unwrap()
                .id,
            original
        );
        assert!(
            resolve_space(
                &model,
                Some(synthetic),
                &other.0.to_string(),
                false,
                primary
            )
            .is_err()
        );
        assert!(resolve_space(&model, None, &original.0.to_string(), true, primary).is_err());
        assert_eq!(resolve(None, &original.0.to_string()).unwrap().id, original);
        assert!(resolve(Some(pane), &other.0.to_string()).is_err());
        assert!(resolve(Some(PaneId::new()), &original.0.to_string()).is_err());
        assert!(resolve(None, "").is_err());
    }
}

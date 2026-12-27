use crate::automations::model::{
    AutomationWorkflow, EdgeCondition, IncomingAutomationEvent, TriggerSpec, WorkflowNodeKind,
};
use crate::automations::schedule::CronSchedule;
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    pub severity: ValidationSeverity,
    pub node_id: Option<String>,
    pub message: String,
}

/// Validates a workflow DAG before simulation or live execution.
pub fn validate_workflow(wf: &AutomationWorkflow) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();

    if wf.nodes.is_empty() {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            node_id: None,
            message: "Workflow has no nodes.".to_string(),
        });
        return issues;
    }

    let mut seen_ids = HashSet::new();
    let mut trigger_ids = Vec::new();
    for node in &wf.nodes {
        if !seen_ids.insert(node.id.as_str()) {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                node_id: Some(node.id.clone()),
                message: format!("Duplicate node ID `{}`.", node.id),
            });
        }
        match &node.kind {
            WorkflowNodeKind::Trigger { trigger } => {
                trigger_ids.push(node.id.as_str());
                if let TriggerSpec::Schedule(sched) = trigger
                    && let Err(err) = CronSchedule::parse(&sched.cron)
                {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Error,
                        node_id: Some(node.id.clone()),
                        message: format!("Invalid schedule cron `{}`: {err}", sched.cron),
                    });
                }
            }
            WorkflowNodeKind::Agent { prompt, .. } => {
                if prompt.trim().is_empty() {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Error,
                        node_id: Some(node.id.clone()),
                        message: format!("OMP Agent step `{}` has an empty prompt.", node.label),
                    });
                }
            }
            WorkflowNodeKind::Tests { command, .. } => {
                if command.trim().is_empty() {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Error,
                        node_id: Some(node.id.clone()),
                        message: format!("Test step `{}` has an empty command.", node.label),
                    });
                }
            }
            WorkflowNodeKind::Git {
                operation,
                custom_args,
                ..
            } => {
                if matches!(operation, crate::automations::model::GitOperation::Custom)
                    && custom_args.trim().is_empty()
                {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Error,
                        node_id: Some(node.id.clone()),
                        message: format!(
                            "Git step `{}` requires arguments for Custom operation.",
                            node.label
                        ),
                    });
                }
            }
            WorkflowNodeKind::Condition { rule, pattern } => {
                if rule.needs_pattern() && pattern.trim().is_empty() {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Warning,
                        node_id: Some(node.id.clone()),
                        message: format!(
                            "Condition `{}` has an empty match pattern.",
                            node.label
                        ),
                    });
                }
            }
            WorkflowNodeKind::Notify { title, .. } => {
                if title.trim().is_empty() {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Warning,
                        node_id: Some(node.id.clone()),
                        message: format!("Notify step `{}` has an empty title.", node.label),
                    });
                }
            }
        }
    }

    if trigger_ids.is_empty() {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            node_id: None,
            message: "Workflow requires a Trigger node.".to_string(),
        });
    } else if trigger_ids.len() > 1 {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Warning,
            node_id: Some(trigger_ids[1].to_string()),
            message: "Multiple Trigger nodes exist; only the first acts as entry point.".to_string(),
        });
    }

    // Check dangling edges & self loops
    for edge in &wf.edges {
        if edge.from == edge.to {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                node_id: Some(edge.from.clone()),
                message: format!("Self-loop edge on `{}` is not allowed.", edge.from),
            });
        }
        if !seen_ids.contains(edge.from.as_str()) || !seen_ids.contains(edge.to.as_str()) {
            issues.push(ValidationIssue {
                severity: ValidationSeverity::Error,
                node_id: None,
                message: format!("Edge `{}` references a missing node.", edge.id),
            });
        }
    }

    // Cycle detection via Kahn's topological sort
    if topological_order(wf).is_err() {
        issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            node_id: None,
            message: "Workflow graph contains a cycle. Remove cyclic edges before running."
                .to_string(),
        });
    }

    // Reachability check from primary trigger
    if let Some(&root) = trigger_ids.first() {
        let mut reachable = HashSet::new();
        let mut q = VecDeque::new();
        reachable.insert(root);
        q.push_back(root);
        while let Some(cur) = q.pop_front() {
            for edge in &wf.edges {
                if edge.from == cur && reachable.insert(edge.to.as_str()) {
                    q.push_back(edge.to.as_str());
                }
            }
        }
        for node in &wf.nodes {
            if !reachable.contains(node.id.as_str()) {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Warning,
                    node_id: Some(node.id.clone()),
                    message: format!(
                        "Step `{}` is disconnected from the Trigger and will not run.",
                        node.label
                    ),
                });
            }
        }
    }

    issues
}

/// Returns node IDs in deterministic topological order (or `Err` if a cycle exists).
pub fn topological_order(wf: &AutomationWorkflow) -> Result<Vec<String>, String> {
    let mut in_deg: HashMap<&str, usize> = HashMap::new();
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();

    for node in &wf.nodes {
        in_deg.insert(node.id.as_str(), 0);
        adj.entry(node.id.as_str()).or_default();
    }
    for edge in &wf.edges {
        if in_deg.contains_key(edge.from.as_str()) && in_deg.contains_key(edge.to.as_str()) {
            *in_deg.get_mut(edge.to.as_str()).unwrap() += 1;
            adj.entry(edge.from.as_str())
                .or_default()
                .push(edge.to.as_str());
        }
    }

    // Deterministic tie-breaking: preserve node declaration order, Triggers first.
    let mut ready: VecDeque<&str> = VecDeque::new();
    for node in &wf.nodes {
        if in_deg.get(node.id.as_str()).copied() == Some(0) {
            ready.push_back(node.id.as_str());
        }
    }

    let mut order = Vec::with_capacity(wf.nodes.len());
    while let Some(u) = ready.pop_front() {
        order.push(u.to_string());
        if let Some(neighbors) = adj.get(u) {
            for &v in neighbors {
                let d = in_deg.get_mut(v).unwrap();
                *d -= 1;
                if *d == 0 {
                    ready.push_back(v);
                }
            }
        }
    }

    if order.len() != wf.nodes.len() {
        return Err("Cycle detected in workflow graph".to_string());
    }
    Ok(order)
}

/// Checks whether adding an edge `from -> to` would introduce a cycle.
pub fn would_create_cycle(wf: &AutomationWorkflow, from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    // Cycle exists iff `from` is already reachable starting from `to`.
    let mut visited = HashSet::new();
    let mut q = VecDeque::new();
    visited.insert(to);
    q.push_back(to);
    while let Some(cur) = q.pop_front() {
        if cur == from {
            return true;
        }
        for edge in &wf.edges {
            if edge.from == cur && visited.insert(edge.to.as_str()) {
                q.push_back(edge.to.as_str());
            }
        }
    }
    false
}

/// Assigns clean left-to-right layered DAG positions to all workflow nodes.
pub fn auto_layout_workflow(wf: &mut AutomationWorkflow) {
    let Ok(order) = topological_order(wf) else {
        // Fallback grid if cyclic
        for (ix, node) in wf.nodes.iter_mut().enumerate() {
            node.x = 64.0 + (ix % 4) as f32 * 290.0;
            node.y = 80.0 + (ix / 4) as f32 * 160.0;
        }
        return;
    };

    let mut layer_of: HashMap<String, usize> = HashMap::new();
    for id in &order {
        let mut depth = 0usize;
        for edge in &wf.edges {
            if edge.to == *id
                && let Some(&parent_depth) = layer_of.get(&edge.from)
            {
                depth = depth.max(parent_depth + 1);
            }
        }
        layer_of.insert(id.clone(), depth);
    }

    let mut columns: HashMap<usize, Vec<String>> = HashMap::new();
    for id in &order {
        let col = layer_of.get(id).copied().unwrap_or(0);
        columns.entry(col).or_default().push(id.clone());
    }

    // Order nodes within each column so OnSuccess branches sit above OnFailure branches.
    for ids in columns.values_mut() {
        ids.sort_by_key(|id| {
            let incoming_priority = wf
                .edges
                .iter()
                .filter(|e| e.to == *id)
                .map(|e| match e.condition {
                    EdgeCondition::OnSuccess => 0,
                    EdgeCondition::Always => 1,
                    EdgeCondition::OnFailure => 2,
                })
                .min()
                .unwrap_or(1);
            incoming_priority
        });
    }

    const START_X: f32 = 36.0;
    const COL_SPACING: f32 = 252.0;
    const ROW_SPACING: f32 = 132.0;
    const CENTER_Y: f32 = 186.0;

    for (col, ids) in columns {
        let count = ids.len();
        let total_h = (count.saturating_sub(1)) as f32 * ROW_SPACING;
        let top_y = (CENTER_Y - total_h * 0.5).max(56.0);
        for (row, id) in ids.into_iter().enumerate() {
            if let Some(node) = wf.node_by_id_mut(&id) {
                node.x = START_X + col as f32 * COL_SPACING;
                node.y = top_y + row as f32 * ROW_SPACING;
            }
        }
    }
}

/// Interpolates `{{...}}` workflow template placeholders against workflow metadata,
/// incoming trigger event fields, and prior step outputs (`{{prev.output}}`, `{{steps.<id>.output}}`).
pub fn render_template(
    template: &str,
    workflow_name: &str,
    cwd: &str,
    event: Option<&IncomingAutomationEvent>,
    prev_output: &str,
    step_outputs: &HashMap<String, String>,
) -> String {
    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;

    while let Some(open_ix) = rest.find("{{") {
        out.push_str(&rest[..open_ix]);
        let after_open = &rest[open_ix + 2..];
        let Some(close_ix) = after_open.find("}}") else {
            out.push_str(&rest[open_ix..]);
            return out;
        };
        let key = after_open[..close_ix].trim();
        let replacement = resolve_template_var(key, workflow_name, cwd, event, prev_output, step_outputs);
        match replacement {
            Some(val) => out.push_str(&val),
            None => {
                out.push_str("{{");
                out.push_str(key);
                out.push_str("}}");
            }
        }
        rest = &after_open[close_ix + 2..];
    }
    out.push_str(rest);
    out
}

fn resolve_template_var(
    key: &str,
    workflow_name: &str,
    cwd: &str,
    event: Option<&IncomingAutomationEvent>,
    prev_output: &str,
    step_outputs: &HashMap<String, String>,
) -> Option<String> {
    match key {
        "workflow.name" => Some(workflow_name.to_string()),
        "workspace.cwd" | "cwd" => Some(cwd.to_string()),
        "prev.output" => Some(prev_output.to_string()),
        "event.source" => Some(
            event
                .map(|e| e.source.label().to_string())
                .unwrap_or_else(|| "Schedule".to_string()),
        ),
        "event.type" => Some(
            event
                .map(|e| e.event_type.clone())
                .unwrap_or_else(|| "scheduled".to_string()),
        ),
        "event.repo" | "event.project" => Some(
            event
                .map(|e| e.repo_or_project.clone())
                .unwrap_or_default(),
        ),
        "event.branch" | "event.channel" => Some(
            event
                .map(|e| e.branch_or_channel.clone())
                .unwrap_or_default(),
        ),
        "event.author" => Some(event.map(|e| e.author.clone()).unwrap_or_default()),
        "event.title" => Some(event.map(|e| e.title.clone()).unwrap_or_default()),
        "event.body" => Some(event.map(|e| e.body.clone()).unwrap_or_default()),
        "event.url" => Some(event.map(|e| e.url.clone()).unwrap_or_default()),
        "event.labels" => Some(
            event
                .map(|e| e.labels.join(", "))
                .unwrap_or_default(),
        ),
        other => {
            if let Some(rest) = other.strip_prefix("steps.")
                && let Some(step_id) = rest.strip_suffix(".output")
            {
                return Some(step_outputs.get(step_id).cloned().unwrap_or_default());
            }
            None
        }
    }
}

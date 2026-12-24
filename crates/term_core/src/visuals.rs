use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const MAX_CHART_POINTS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    #[default]
    Bar,
    Line,
    Area,
    Stat,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartSeriesPoint {
    pub label: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualChartSpec {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub kind: ChartKind,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub points: Vec<ChartSeriesPoint>,
}

/// Parses and sanitizes a JSON chart specification.
///
/// Filters non-finite values, caps the series to 128 points, returns `None`
/// if no valid points remain, and defaults blank titles to `"Chart"`.
pub fn parse_chart_spec(raw_json: &str) -> Option<VisualChartSpec> {
    let mut spec: VisualChartSpec = serde_json::from_str(raw_json).ok()?;
    spec.points.retain(|p| p.value.is_finite());
    spec.points.truncate(MAX_CHART_POINTS);
    if spec.points.is_empty() {
        return None;
    }
    if spec.title.trim().is_empty() {
        spec.title = "Chart".to_string();
    }
    Some(spec)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidNode {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidGraph {
    pub diagram_type: String,
    pub direction: String,
    pub nodes: Vec<MermaidNode>,
    pub edges: Vec<MermaidEdge>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagramFamily {
    Flowchart,
    Sequence,
    State,
}

/// Parses a subset of Mermaid diagrams (`flowchart`, `graph`, `sequenceDiagram`,
/// `stateDiagram`, `stateDiagram-v2`) into a structured graph representation.
pub fn parse_mermaid_diagram(source: &str) -> Option<MermaidGraph> {
    let mut lines = source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("%%"));

    let header_line = lines.next()?;
    let (diagram_type, mut direction, family) = parse_mermaid_header(header_line)?;

    let mut nodes: Vec<MermaidNode> = Vec::new();
    let mut node_index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<MermaidEdge> = Vec::new();

    for raw_line in lines {
        let line = raw_line.trim_end_matches(';').trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }

        if let Some(dir) = parse_direction_directive(line) {
            direction = dir;
            continue;
        }

        match family {
            DiagramFamily::Sequence => {
                parse_sequence_line(line, &mut nodes, &mut node_index, &mut edges);
            }
            DiagramFamily::Flowchart => {
                parse_flowchart_line(line, false, &mut nodes, &mut node_index, &mut edges);
            }
            DiagramFamily::State => {
                if let Some((id, label)) = parse_state_alias_line(line) {
                    upsert_node(&mut nodes, &mut node_index, id, Some(label));
                } else {
                    parse_flowchart_line(line, true, &mut nodes, &mut node_index, &mut edges);
                }
            }
        }
    }

    if nodes.is_empty() && edges.is_empty() {
        return None;
    }

    Some(MermaidGraph {
        diagram_type,
        direction,
        nodes,
        edges,
    })
}

fn parse_mermaid_header(header_line: &str) -> Option<(String, String, DiagramFamily)> {
    let cleaned = header_line.trim_end_matches(';').trim();
    let mut parts = cleaned.split_whitespace();
    let kind = parts.next()?;

    match kind {
        "flowchart" | "graph" => {
            let dir = match parts.next() {
                Some(raw_dir) => normalize_direction(raw_dir)?,
                None => "TD".to_string(),
            };
            Some((kind.to_string(), dir, DiagramFamily::Flowchart))
        }
        "sequenceDiagram" => Some((
            "sequenceDiagram".to_string(),
            "TD".to_string(),
            DiagramFamily::Sequence,
        )),
        "stateDiagram" | "stateDiagram-v2" => {
            Some((kind.to_string(), "TD".to_string(), DiagramFamily::State))
        }
        _ => None,
    }
}

fn normalize_direction(raw: &str) -> Option<String> {
    match raw.to_ascii_uppercase().as_str() {
        "TD" => Some("TD".to_string()),
        "TB" => Some("TB".to_string()),
        "LR" => Some("LR".to_string()),
        "BT" => Some("BT".to_string()),
        "RL" => Some("RL".to_string()),
        _ => None,
    }
}

fn parse_direction_directive(line: &str) -> Option<String> {
    let mut parts = line.split_whitespace();
    if parts.next()? == "direction" {
        let raw_dir = parts.next()?;
        if parts.next().is_none() {
            return normalize_direction(raw_dir);
        }
    }
    None
}

fn upsert_node(
    nodes: &mut Vec<MermaidNode>,
    node_index: &mut HashMap<String, usize>,
    id: String,
    label: Option<String>,
) {
    let clean_id = id.trim().to_string();
    if clean_id.is_empty() {
        return;
    }
    let clean_label = label
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty());

    if let Some(&idx) = node_index.get(&clean_id) {
        if let Some(new_label) = clean_label
            && let Some(existing) = nodes.get_mut(idx)
            && existing.label == existing.id
            && new_label != existing.id
        {
            existing.label = new_label;
        }
    } else {
        let idx = nodes.len();
        let resolved_label = clean_label.unwrap_or_else(|| clean_id.clone());
        nodes.push(MermaidNode {
            id: clean_id.clone(),
            label: resolved_label,
        });
        node_index.insert(clean_id, idx);
    }
}

fn parse_sequence_line(
    line: &str,
    nodes: &mut Vec<MermaidNode>,
    node_index: &mut HashMap<String, usize>,
    edges: &mut Vec<MermaidEdge>,
) {
    if let Some(rest) = line
        .strip_prefix("participant ")
        .or_else(|| line.strip_prefix("actor "))
    {
        let rest = rest.trim();
        if let Some((raw_id, raw_label)) = rest.split_once(" as ") {
            upsert_node(
                nodes,
                node_index,
                raw_id.trim().to_string(),
                Some(raw_label.trim().to_string()),
            );
        } else if !rest.is_empty() {
            upsert_node(nodes, node_index, rest.to_string(), None);
        }
        return;
    }

    const SEQ_ARROWS: [&str; 8] = ["-->>", "->>", "-->", "->", "--x", "-x", "--)", "-)"];
    let mut best_match: Option<(usize, &str)> = None;
    for arrow in SEQ_ARROWS {
        if let Some(pos) = line.find(arrow) {
            let replace = match best_match {
                None => true,
                Some((best_pos, best_arrow)) => {
                    pos < best_pos || (pos == best_pos && arrow.len() > best_arrow.len())
                }
            };
            if replace {
                best_match = Some((pos, arrow));
            }
        }
    }

    let Some((arrow_pos, arrow)) = best_match else {
        return;
    };

    let Some(from_raw) = line.get(..arrow_pos) else {
        return;
    };
    let Some(after_arrow) = line.get(arrow_pos + arrow.len()..) else {
        return;
    };

    let from = from_raw.trim();
    if from.is_empty() {
        return;
    }

    let (to_raw, msg_opt) = match after_arrow.split_once(':') {
        Some((target, msg)) => {
            let msg_trimmed = msg.trim();
            let label = if msg_trimmed.is_empty() {
                None
            } else {
                Some(msg_trimmed.to_string())
            };
            (target, label)
        }
        None => (after_arrow, None),
    };

    let to = to_raw.trim().trim_start_matches(['+', '-']).trim();
    if to.is_empty() {
        return;
    }

    upsert_node(nodes, node_index, from.to_string(), None);
    upsert_node(nodes, node_index, to.to_string(), None);
    edges.push(MermaidEdge {
        from: from.to_string(),
        to: to.to_string(),
        label: msg_opt,
    });
}

fn parse_state_alias_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("state ")?.trim();
    let (label_raw, id_raw) = rest.rsplit_once(" as ")?;
    let id = id_raw.trim();
    if id.is_empty() || id.chars().any(char::is_whitespace) {
        return None;
    }
    let label = strip_matching_quotes(label_raw.trim()).trim();
    if label.is_empty() {
        return None;
    }
    Some((id.to_string(), label.to_string()))
}

struct FoundArrow {
    start: usize,
    end: usize,
    label: Option<String>,
}

fn is_flowchart_directive(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    matches!(
        first,
        "subgraph"
            | "end"
            | "classDef"
            | "class"
            | "style"
            | "linkStyle"
            | "click"
            | "note"
            | "Note"
            | "state"
    )
}

fn parse_flowchart_line(
    line: &str,
    allow_colon_label: bool,
    nodes: &mut Vec<MermaidNode>,
    node_index: &mut HashMap<String, usize>,
    edges: &mut Vec<MermaidEdge>,
) {
    if is_flowchart_directive(line) {
        return;
    }

    let mut remaining = line;
    let mut parsed_any_edge = false;
    let mut prev_node_id: Option<String> = None;

    while let Some(arrow) = find_next_flowchart_arrow(remaining) {
        let Some(left_raw) = remaining.get(..arrow.start) else {
            break;
        };
        let Some(right_raw) = remaining.get(arrow.end..) else {
            break;
        };

        let left_trimmed = left_raw.trim();
        let from_id = if left_trimmed.is_empty() {
            prev_node_id.clone()
        } else if let Some((id, label)) = parse_node_token(left_trimmed) {
            upsert_node(nodes, node_index, id.clone(), label);
            Some(id)
        } else {
            None
        };

        // Determine the right segment (up to the next arrow if chained).
        let (right_segment, next_remaining) = match find_next_flowchart_arrow(right_raw) {
            Some(next_arrow) => (
                right_raw.get(..next_arrow.start).unwrap_or(""),
                right_raw.get(next_arrow.start..).unwrap_or(""),
            ),
            None => (right_raw, ""),
        };

        let (target_raw, colon_label) = if allow_colon_label && arrow.label.is_none() {
            split_top_level_colon(right_segment)
        } else {
            (right_segment, None)
        };

        let to_id = parse_node_token(target_raw.trim()).map(|(id, label)| {
            upsert_node(nodes, node_index, id.clone(), label);
            id
        });

        let edge_label = arrow.label.or(colon_label);

        if let (Some(from), Some(to)) = (from_id, to_id.clone()) {
            edges.push(MermaidEdge {
                from,
                to,
                label: edge_label,
            });
            parsed_any_edge = true;
        }

        prev_node_id = to_id;
        remaining = next_remaining;
    }

    if !parsed_any_edge && let Some((id, label)) = parse_node_token(line.trim()) {
        upsert_node(nodes, node_index, id, label);
    }
}

fn split_top_level_colon(segment: &str) -> (&str, Option<String>) {
    let mut bracket_depth: usize = 0;
    let mut paren_depth: usize = 0;
    let mut brace_depth: usize = 0;
    let mut in_quotes = false;

    for (idx, ch) in segment.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '[' if !in_quotes => bracket_depth += 1,
            ']' if !in_quotes => bracket_depth = bracket_depth.saturating_sub(1),
            '(' if !in_quotes => paren_depth += 1,
            ')' if !in_quotes => paren_depth = paren_depth.saturating_sub(1),
            '{' if !in_quotes => brace_depth += 1,
            '}' if !in_quotes => brace_depth = brace_depth.saturating_sub(1),
            ':' if !in_quotes && bracket_depth == 0 && paren_depth == 0 && brace_depth == 0 => {
                let left = segment.get(..idx).unwrap_or(segment);
                let right = segment.get(idx + 1..).unwrap_or("").trim();
                let label = if right.is_empty() {
                    None
                } else {
                    Some(strip_matching_quotes(right).to_string())
                };
                return (left, label);
            }
            _ => {}
        }
    }

    (segment, None)
}

fn find_next_flowchart_arrow(input: &str) -> Option<FoundArrow> {
    let mut bracket_depth: usize = 0;
    let mut paren_depth: usize = 0;
    let mut brace_depth: usize = 0;
    let mut in_quotes = false;

    for (idx, ch) in input.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '[' if !in_quotes => bracket_depth += 1,
            ']' if !in_quotes => bracket_depth = bracket_depth.saturating_sub(1),
            '(' if !in_quotes => paren_depth += 1,
            ')' if !in_quotes => paren_depth = paren_depth.saturating_sub(1),
            '{' if !in_quotes => brace_depth += 1,
            '}' if !in_quotes => brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }

        if in_quotes || bracket_depth > 0 || paren_depth > 0 || brace_depth > 0 {
            continue;
        }

        let Some(rest) = input.get(idx..) else {
            continue;
        };

        // 1. Direct arrows with optional |label|
        for arrow in ["-.->", "-->", "==>", "->"] {
            if let Some(after_arrow) = rest.strip_prefix(arrow) {
                let (end, label) = parse_pipe_label(idx + arrow.len(), after_arrow);
                return Some(FoundArrow {
                    start: idx,
                    end,
                    label,
                });
            }
        }

        // 2. Inline labeled arrows: `-- label -->`, `-. label .->`, `== label ==>`
        for (open, close) in [("--", "-->"), ("-.", ".->"), ("==", "==>")] {
            if let Some(after_open) = rest.strip_prefix(open)
                && after_open.starts_with(char::is_whitespace)
                && let Some(close_rel) = after_open.find(close)
            {
                let raw_label = after_open.get(..close_rel).unwrap_or("").trim();
                let label = if raw_label.is_empty() {
                    None
                } else {
                    Some(strip_matching_quotes(raw_label).to_string())
                };
                let end = idx + open.len() + close_rel + close.len();
                return Some(FoundArrow {
                    start: idx,
                    end,
                    label,
                });
            }
        }
    }

    None
}

fn parse_pipe_label(after_arrow_offset: usize, after_arrow: &str) -> (usize, Option<String>) {
    let trimmed_start = after_arrow.trim_start();
    let ws_len = after_arrow.len().saturating_sub(trimmed_start.len());
    if let Some(inside) = trimmed_start.strip_prefix('|')
        && let Some(close_pipe) = inside.find('|')
    {
        let raw_label = inside.get(..close_pipe).unwrap_or("").trim();
        let label = if raw_label.is_empty() {
            None
        } else {
            Some(strip_matching_quotes(raw_label).to_string())
        };
        let end = after_arrow_offset + ws_len + 1 + close_pipe + 1;
        return (end, label);
    }
    (after_arrow_offset, None)
}

fn parse_node_token(raw: &str) -> Option<(String, Option<String>)> {
    let token = raw.trim();
    if token.is_empty() {
        return None;
    }

    // Special stateDiagram start/end marker
    if token == "[*]" {
        return Some(("[*]".to_string(), None));
    }

    // Strip optional trailing Mermaid class shorthand (e.g. `A[Client]:::highlight`)
    let token = token.split(":::").next().unwrap_or(token).trim();
    if token.is_empty() {
        return None;
    }

    if let Some(delim_pos) = token.find(['[', '(', '{']) {
        let id = token.get(..delim_pos)?.trim();
        let shape = token.get(delim_pos..)?.trim();
        if id.is_empty() || id.chars().any(char::is_whitespace) {
            return None;
        }
        let label = strip_node_shape_wrappers(shape);
        let label_opt = if label.is_empty() { None } else { Some(label) };
        Some((id.to_string(), label_opt))
    } else {
        if token.chars().any(char::is_whitespace) {
            return None;
        }
        Some((token.to_string(), None))
    }
}

fn strip_node_shape_wrappers(shape: &str) -> String {
    let mut current = shape.trim();
    loop {
        let next = if let Some(inner) = current
            .strip_prefix("((")
            .and_then(|s| s.strip_suffix("))"))
        {
            inner
        } else if let Some(inner) = current
            .strip_prefix("([")
            .and_then(|s| s.strip_suffix("])"))
        {
            inner
        } else if let Some(inner) = current
            .strip_prefix("[(")
            .and_then(|s| s.strip_suffix(")]"))
        {
            inner
        } else if let Some(inner) = current
            .strip_prefix("[[")
            .and_then(|s| s.strip_suffix("]]"))
        {
            inner
        } else if let Some(inner) = current
            .strip_prefix("{{")
            .and_then(|s| s.strip_suffix("}}"))
        {
            inner
        } else if let Some(inner) = current
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
        {
            inner
        } else if let Some(inner) = current
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
        {
            inner
        } else if let Some(inner) = current
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
        {
            inner
        } else {
            let unquoted = strip_matching_quotes(current);
            if unquoted.len() == current.len() {
                break;
            }
            unquoted
        };
        current = next.trim();
    }
    current.to_string()
}

fn strip_matching_quotes(s: &str) -> &str {
    if let Some(inner) = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        inner
    } else if let Some(inner) = s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        inner
    } else {
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalLinkTarget {
    Url(String),
    FileLine { path: String, line: usize },
}

/// Extracts a clickable URL or `file:line` target at character column `col`
/// from a terminal line without raw byte-index slicing.
pub fn extract_terminal_link_at_col(line: &str, col: usize) -> Option<TerminalLinkTarget> {
    let chars: Vec<char> = line.chars().collect();
    let clicked = *chars.get(col)?;
    if clicked.is_whitespace() {
        return None;
    }

    let mut start = col;
    while start > 0 && chars.get(start - 1).is_some_and(|c| !c.is_whitespace()) {
        start -= 1;
    }

    let mut end = col + 1;
    while chars.get(end).is_some_and(|c| !c.is_whitespace()) {
        end += 1;
    }

    let raw_token: String = chars.get(start..end)?.iter().collect();
    let token = trim_link_token(&raw_token);
    if token.is_empty() {
        return None;
    }

    if let Some(rest) = token
        .strip_prefix("https://")
        .or_else(|| token.strip_prefix("http://"))
    {
        if !rest.is_empty() {
            return Some(TerminalLinkTarget::Url(token.to_string()));
        }
        return None;
    }

    parse_file_line_target(token)
}

fn trim_link_token(raw: &str) -> &str {
    let leading = ['"', '\'', '`', '(', '[', '{', '<'];
    let trailing = [',', ';', '.', ':', ')', ']', '}', '>', '\'', '"', '`'];
    raw.trim_start_matches(leading).trim_end_matches(trailing)
}

fn parse_file_line_target(token: &str) -> Option<TerminalLinkTarget> {
    let (left, last) = token.rsplit_once(':')?;
    let last_num = last.parse::<usize>().ok()?;

    // Try `<path>:<line>:<col>` first if `left` also ends with `:<line>`.
    let (path, line) = if let Some((path_candidate, line_str)) = left.rsplit_once(':')
        && let Ok(line_num) = line_str.parse::<usize>()
        && is_valid_file_path_candidate(path_candidate)
    {
        (path_candidate, line_num)
    } else {
        (left, last_num)
    };

    if line >= 1 && is_valid_file_path_candidate(path) {
        Some(TerminalLinkTarget::FileLine {
            path: path.to_string(),
            line,
        })
    } else {
        None
    }
}

fn is_valid_file_path_candidate(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('-')
        && !path.contains("://")
        && (path.contains('/') || path.contains('.'))
}

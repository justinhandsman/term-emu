use crate::activity::now_unix_ms;
use crate::kanban::{
    ExternalIssueRef, ExternalLabel, IssueSyncProvider, JiraSyncConfig, KanbanTask,
    LinearSyncConfig, SyncMember, SyncViewerIdentity, TaskColumn, TaskPriority,
};
use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncMergeStats {
    pub added: usize,
    pub updated: usize,
    pub total_remote: usize,
}

/// Complete payload returned by a Linear GraphQL sync pull, including viewer identity and team members.
#[derive(Debug, Clone, Default)]
pub struct LinearSyncBundle {
    pub tasks: Vec<KanbanTask>,
    pub viewer: Option<SyncViewerIdentity>,
    pub members: Vec<SyncMember>,
}

/// Parses an RFC-3339 / ISO-8601 timestamp (e.g. `2026-12-08T14:30:12.345Z`,
/// `2026-12-08T14:30:12+00:00`, `2026-12-08T14:30:12-05:00`, or Jira's `+0000` offset)
/// into Unix epoch milliseconds using pure `std`.
pub fn parse_iso8601_to_unix_ms(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    let (date_part, rest) = trimmed
        .split_once('T')
        .or_else(|| trimmed.split_once('t'))
        .or_else(|| trimmed.split_once(' '))?;

    let mut date_iter = date_part.split('-');
    let year: i64 = date_iter.next()?.parse().ok()?;
    let month: u32 = date_iter.next()?.parse().ok()?;
    let day: u32 = date_iter.next()?.parse().ok()?;
    if date_iter.next().is_some()
        || !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
    {
        return None;
    }

    // Split timezone suffix (`Z`, `z`, `+HH:MM`, `-HH:MM`, `+HHMM`, `-HHMM`).
    let (time_and_frac, offset_secs): (&str, i64) =
        if let Some(t) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
            (t, 0)
        } else {
            let sign_idx = rest.rfind(['+', '-'])?;
            let sign = if rest.as_bytes().get(sign_idx) == Some(&b'-') {
                -1i64
            } else {
                1i64
            };
            let tz_part = &rest[sign_idx + 1..];
            let (tz_h, tz_m) = if let Some((h_str, m_str)) = tz_part.split_once(':') {
                if h_str.len() != 2 || m_str.len() != 2 {
                    return None;
                }
                (h_str.parse::<i64>().ok()?, m_str.parse::<i64>().ok()?)
            } else if tz_part.len() == 4 {
                (
                    tz_part[0..2].parse::<i64>().ok()?,
                    tz_part[2..4].parse::<i64>().ok()?,
                )
            } else {
                return None;
            };
            if !(0..=23).contains(&tz_h) || !(0..=59).contains(&tz_m) {
                return None;
            }
            (&rest[..sign_idx], sign * (tz_h * 3_600 + tz_m * 60))
        };

    let (hms_part, millis) = if let Some((hms, frac)) = time_and_frac.split_once('.') {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut ms: u64 = 0;
        let mut scale: u64 = 100;
        for b in frac.bytes().take(3) {
            ms += u64::from(b - b'0') * scale;
            scale /= 10;
        }
        (hms, ms)
    } else {
        (time_and_frac, 0u64)
    };

    let mut time_iter = hms_part.split(':');
    let hour: i64 = time_iter.next()?.parse().ok()?;
    let minute: i64 = time_iter.next()?.parse().ok()?;
    let second: i64 = time_iter.next()?.parse().ok()?;
    if time_iter.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    let utc_secs = local_secs.checked_sub(offset_secs)?;
    if utc_secs < 0 {
        return None;
    }
    (utc_secs as u64).checked_mul(1_000)?.checked_add(millis)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn has_word(lower_text: &str, needle: &str) -> bool {
    lower_text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == needle)
}

fn has_any_word(lower_text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| has_word(lower_text, w))
}

fn is_review_state_name(lower_name: &str) -> bool {
    has_any_word(
        lower_name,
        &["review", "reviewing", "qa", "verify", "verification", "testing"],
    )
}

/// Maps a Linear workflow state `(type, name)` into a Kanban column.
pub fn map_linear_state_to_column(state_type: &str, state_name: &str) -> TaskColumn {
    let st_type = state_type.trim().to_ascii_lowercase();
    let st_name = state_name.trim().to_ascii_lowercase();

    match st_type.as_str() {
        "completed" | "canceled" | "cancelled" => TaskColumn::Done,
        "triage" | "backlog" | "unstarted" => TaskColumn::Todo,
        "started" => {
            if is_review_state_name(&st_name) {
                TaskColumn::Review
            } else {
                TaskColumn::InProgress
            }
        }
        _ => {
            if has_any_word(
                &st_name,
                &[
                    "done",
                    "complete",
                    "completed",
                    "closed",
                    "resolved",
                    "cancel",
                    "canceled",
                    "cancelled",
                ],
            ) {
                TaskColumn::Done
            } else if is_review_state_name(&st_name) {
                TaskColumn::Review
            } else if has_any_word(&st_name, &["progress", "doing", "active", "started"]) {
                TaskColumn::InProgress
            } else {
                TaskColumn::Todo
            }
        }
    }
}

/// Selects the best Linear team workflow state `(state_id, state_name)` for a target Kanban column.
///
/// Guarantees:
/// - Targeting `TaskColumn::Done` ONLY chooses `type == "completed"` (never `"canceled"`).
/// - Targeting `TaskColumn::Todo` prefers `type == "unstarted"` over `"backlog"` or `"triage"`.
pub fn pick_linear_target_state_id<'a>(
    states: &'a [Value],
    target_column: TaskColumn,
) -> Option<(&'a str, String)> {
    let extract = |st: &'a Value| -> Option<(&'a str, &'a str, String)> {
        let id = st.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())?;
        let st_type = st.get("type").and_then(Value::as_str).unwrap_or("");
        let name = st
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(target_column.label())
            .to_string();
        Some((id, st_type, name))
    };

    match target_column {
        TaskColumn::Done => {
            let completed: Vec<_> = states
                .iter()
                .filter_map(extract)
                .filter(|(_, ty, _)| ty.trim().eq_ignore_ascii_case("completed"))
                .collect();
            completed
                .iter()
                .find(|(_, _, name)| name.trim().eq_ignore_ascii_case("done"))
                .or_else(|| completed.first())
                .map(|(id, _, name)| (*id, name.clone()))
        }
        TaskColumn::Todo => {
            for preferred_type in ["unstarted", "backlog", "triage"] {
                if let Some((id, _, name)) = states
                    .iter()
                    .filter_map(extract)
                    .find(|(_, ty, _)| ty.trim().eq_ignore_ascii_case(preferred_type))
                {
                    return Some((id, name));
                }
            }
            states
                .iter()
                .filter_map(extract)
                .find(|(_, ty, name)| map_linear_state_to_column(ty, name) == TaskColumn::Todo)
                .map(|(id, _, name)| (id, name))
        }
        TaskColumn::Review => states
            .iter()
            .filter_map(extract)
            .find(|(_, ty, name)| {
                ty.trim().eq_ignore_ascii_case("started")
                    && is_review_state_name(&name.to_ascii_lowercase())
            })
            .or_else(|| {
                states
                    .iter()
                    .filter_map(extract)
                    .find(|(_, ty, name)| map_linear_state_to_column(ty, name) == TaskColumn::Review)
            })
            .map(|(id, _, name)| (id, name)),
        TaskColumn::InProgress => states
            .iter()
            .filter_map(extract)
            .find(|(_, ty, name)| {
                ty.trim().eq_ignore_ascii_case("started")
                    && !is_review_state_name(&name.to_ascii_lowercase())
            })
            .or_else(|| {
                states
                    .iter()
                    .filter_map(extract)
                    .find(|(_, ty, _)| ty.trim().eq_ignore_ascii_case("started"))
            })
            .map(|(id, _, name)| (id, name)),
    }
}

/// Maps a Linear numeric priority (0=None, 1=Urgent, 2=High, 3=Medium, 4=Low) to `TaskPriority`.
pub fn map_linear_priority(priority: i64) -> TaskPriority {
    match priority {
        1 => TaskPriority::Urgent,
        2 => TaskPriority::High,
        3 => TaskPriority::Medium,
        4 => TaskPriority::Low,
        _ => TaskPriority::None,
    }
}

/// Maps a Jira status `(statusCategory.key, status.name)` into a Kanban column.
pub fn map_jira_status_to_column(category_key: &str, status_name: &str) -> TaskColumn {
    let cat = category_key.trim().to_ascii_lowercase();
    let lower_name = status_name.trim().to_ascii_lowercase();

    match cat.as_str() {
        "done" => TaskColumn::Done,
        "new" => TaskColumn::Todo,
        "indeterminate" => {
            if is_review_state_name(&lower_name) {
                TaskColumn::Review
            } else {
                TaskColumn::InProgress
            }
        }
        _ => {
            if has_any_word(
                &lower_name,
                &[
                    "done",
                    "closed",
                    "resolved",
                    "complete",
                    "completed",
                    "canceled",
                    "cancelled",
                ],
            ) {
                TaskColumn::Done
            } else if is_review_state_name(&lower_name) {
                TaskColumn::Review
            } else if has_any_word(&lower_name, &["progress", "doing", "active"]) {
                TaskColumn::InProgress
            } else {
                TaskColumn::Todo
            }
        }
    }
}

/// Maps a Jira priority name into `TaskPriority`.
pub fn map_jira_priority(priority_name: &str) -> TaskPriority {
    let lower = priority_name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "none" {
        TaskPriority::None
    } else if lower.contains("highest")
        || lower.contains("critical")
        || lower.contains("blocker")
        || lower.contains("urgent")
        || lower == "p0"
    {
        TaskPriority::Urgent
    } else if lower.contains("high") || lower == "p1" {
        TaskPriority::High
    } else if lower.contains("low")
        || lower.contains("trivial")
        || lower.contains("minor")
        || lower == "p3"
        || lower == "p4"
    {
        TaskPriority::Low
    } else {
        TaskPriority::Medium
    }
}

fn opt_non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn check_linear_graphql_errors(root: &Value) -> Result<()> {
    if let Some(errors) = root.get("errors").and_then(Value::as_array)
        && let Some(first) = errors.first()
    {
        let msg = first
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Linear GraphQL error");
        return Err(anyhow!("Linear API error: {msg}"));
    }
    Ok(())
}

fn verify_linear_issue_update_response(raw_json: &str) -> Result<()> {
    let parsed: Value =
        serde_json::from_str(raw_json).context("invalid JSON returned by Linear issueUpdate")?;
    check_linear_graphql_errors(&parsed)?;
    let success = parsed
        .pointer("/data/issueUpdate/success")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !success {
        return Err(anyhow!(
            "Linear rejected issueUpdate mutation (success=false)"
        ));
    }
    Ok(())
}

/// Parses a Linear GraphQL pull response into `(LinearSyncBundle, next_page_cursor)`.
///
/// If `/data/issues/nodes` is present alongside partial GraphQL `errors` (for example restricted
/// permissions on `users` or `viewer`), `viewer` / `members` degrade gracefully to `None` / `vec![]`
/// so issue sync still succeeds.
pub fn parse_linear_sync_bundle_response(
    raw_json: &str,
) -> Result<(LinearSyncBundle, Option<String>)> {
    let root: Value =
        serde_json::from_str(raw_json).context("invalid JSON returned by Linear GraphQL API")?;

    let Some(nodes) = root.pointer("/data/issues/nodes").and_then(Value::as_array) else {
        check_linear_graphql_errors(&root)?;
        return Err(anyhow!("missing data.issues.nodes in Linear response"));
    };

    let viewer = root.pointer("/data/viewer").and_then(|v| {
        if v.is_null() {
            return None;
        }
        let id = opt_non_empty_str(v.get("id")).unwrap_or_default();
        let name = opt_non_empty_str(v.get("name")).unwrap_or_default();
        let display_name = opt_non_empty_str(v.get("displayName")).unwrap_or_default();
        let email = opt_non_empty_str(v.get("email"));
        if id.is_empty() && name.is_empty() && display_name.is_empty() && email.is_none() {
            None
        } else {
            Some(SyncViewerIdentity {
                id,
                name,
                display_name,
                email,
            })
        }
    });

    let members = root
        .pointer("/data/users/nodes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|u| u.get("active").and_then(Value::as_bool) != Some(false))
                .filter_map(|u| {
                    let id = opt_non_empty_str(u.get("id")).unwrap_or_default();
                    let name = opt_non_empty_str(u.get("name")).unwrap_or_default();
                    let display_name = opt_non_empty_str(u.get("displayName")).unwrap_or_default();
                    let email = opt_non_empty_str(u.get("email"));
                    if id.is_empty() && name.is_empty() && display_name.is_empty() {
                        None
                    } else {
                        Some(SyncMember {
                            id,
                            name,
                            display_name,
                            email,
                        })
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let next_cursor = root
        .pointer("/data/issues/pageInfo")
        .and_then(|pi| {
            let has_next = pi
                .get("hasNextPage")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if has_next {
                opt_non_empty_str(pi.get("endCursor"))
            } else {
                None
            }
        });

    let now = now_unix_ms();
    let mut tasks = Vec::with_capacity(nodes.len());
    for node in nodes {
        let Some(external_id) = node.get("id").and_then(Value::as_str) else {
            continue;
        };
        let key = node
            .get("identifier")
            .and_then(Value::as_str)
            .unwrap_or(external_id)
            .to_string();
        let title = node
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Untitled issue")
            .to_string();
        let description = node
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = node
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let priority = node
            .get("priority")
            .and_then(Value::as_i64)
            .map(map_linear_priority)
            .unwrap_or(TaskPriority::None);
        let state_id = opt_non_empty_str(node.pointer("/state/id"));
        let state_type = node
            .pointer("/state/type")
            .and_then(Value::as_str)
            .unwrap_or("unstarted");
        let state_name = node
            .pointer("/state/name")
            .and_then(Value::as_str)
            .unwrap_or("Todo");
        let state_color = opt_non_empty_str(node.pointer("/state/color"));

        let assignee = opt_non_empty_str(node.pointer("/assignee/name"))
            .or_else(|| opt_non_empty_str(node.pointer("/assignee/displayName")));
        let assignee_id = opt_non_empty_str(node.pointer("/assignee/id"));
        let assignee_email = opt_non_empty_str(node.pointer("/assignee/email"));
        let assignee_avatar_url = opt_non_empty_str(node.pointer("/assignee/avatarUrl"));
        let creator = opt_non_empty_str(node.pointer("/creator/name"))
            .or_else(|| opt_non_empty_str(node.pointer("/creator/displayName")));

        let team_key = opt_non_empty_str(node.pointer("/team/key"));
        let team_name = opt_non_empty_str(node.pointer("/team/name"));
        let project_name = opt_non_empty_str(node.pointer("/project/name"));
        let project_color = opt_non_empty_str(node.pointer("/project/color"));
        let cycle_name = opt_non_empty_str(node.pointer("/cycle/name"));
        let cycle_number = node
            .pointer("/cycle/number")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());

        let estimate = node
            .get("estimate")
            .and_then(Value::as_f64)
            .map(|v| v as f32);
        let due_date = opt_non_empty_str(node.get("dueDate"));
        let branch_name = opt_non_empty_str(node.get("branchName"));
        let parent_key = opt_non_empty_str(node.pointer("/parent/identifier"));

        let (sub_issue_count, sub_issue_done_count) = node
            .pointer("/children/nodes")
            .and_then(Value::as_array)
            .map(|children| {
                let total = children.len() as u32;
                let done = children
                    .iter()
                    .filter(|c| {
                        c.pointer("/state/type")
                            .and_then(Value::as_str)
                            .is_some_and(|t| {
                                let lt = t.trim().to_ascii_lowercase();
                                lt == "completed" || lt == "canceled" || lt == "cancelled"
                            })
                    })
                    .count() as u32;
                (total, done)
            })
            .unwrap_or((0, 0));

        let comment_count = node
            .pointer("/comments/totalCount")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .or_else(|| {
                node.pointer("/comments/nodes")
                    .and_then(Value::as_array)
                    .map(|arr| arr.len() as u32)
            })
            .unwrap_or(0);

        let mut labels = Vec::new();
        let mut label_colors = Vec::new();
        if let Some(arr) = node.pointer("/labels/nodes").and_then(Value::as_array) {
            for v in arr {
                if let Some(name) = opt_non_empty_str(v.get("name")) {
                    let color = opt_non_empty_str(v.get("color"));
                    labels.push(name.clone());
                    label_colors.push(ExternalLabel { name, color });
                }
            }
        }

        let remote_created_ms = node
            .get("createdAt")
            .and_then(Value::as_str)
            .and_then(parse_iso8601_to_unix_ms);
        let remote_updated_ms = node
            .get("updatedAt")
            .and_then(Value::as_str)
            .and_then(parse_iso8601_to_unix_ms);

        let created_ms = remote_created_ms.unwrap_or(now);
        let updated_ms = remote_updated_ms.or(remote_created_ms).unwrap_or(now);

        tasks.push(KanbanTask {
            id: Uuid::new_v4(),
            title,
            description,
            column: map_linear_state_to_column(state_type, state_name),
            priority,
            labels: Vec::new(),
            subtasks: Vec::new(),
            linked_pane_id: None,
            linked_backend: None,
            external: Some(ExternalIssueRef {
                provider: IssueSyncProvider::Linear,
                external_id: external_id.to_string(),
                key,
                url,
                remote_status: state_name.to_string(),
                assignee,
                labels,
                assignee_id,
                assignee_email,
                assignee_avatar_url,
                creator,
                team_key,
                team_name,
                project_name,
                project_color,
                cycle_name,
                cycle_number,
                remote_state_id: state_id,
                remote_state_type: Some(state_type.to_string()),
                remote_state_color: state_color,
                estimate,
                due_date,
                branch_name,
                parent_key,
                sub_issue_count,
                sub_issue_done_count,
                comment_count,
                label_colors,
                remote_created_ms,
                remote_updated_ms,
            }),
            assignee: None,
            due_date: None,
            estimate: None,
            created_ms,
            updated_ms,
        });
    }

    Ok((
        LinearSyncBundle {
            tasks,
            viewer,
            members,
        },
        next_cursor,
    ))
}

/// Parses a Linear GraphQL response JSON into `KanbanTask` cards.
pub fn parse_linear_issues_response(raw_json: &str) -> Result<Vec<KanbanTask>> {
    parse_linear_sync_bundle_response(raw_json).map(|(bundle, _)| bundle.tasks)
}

/// Extracts plain text from either a Jira v2 string description or a Jira v3 ADF JSON object.
fn extract_jira_description(value: Option<&Value>) -> String {
    let Some(v) = value else {
        return String::new();
    };
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    let mut blocks = Vec::new();
    let mut current_line = String::new();
    collect_adf_text(v, &mut blocks, &mut current_line);
    flush_adf_line(&mut blocks, &mut current_line);
    blocks.join("\n").trim().to_string()
}

fn flush_adf_line(blocks: &mut Vec<String>, current_line: &mut String) {
    if !current_line.is_empty() {
        blocks.push(std::mem::take(current_line));
    }
}

fn collect_adf_text(node: &Value, blocks: &mut Vec<String>, current_line: &mut String) {
    let node_type = node.get("type").and_then(Value::as_str).unwrap_or("");
    match node_type {
        "text" => {
            if let Some(text) = node.get("text").and_then(Value::as_str) {
                current_line.push_str(text);
            }
            return;
        }
        "hardBreak" => {
            flush_adf_line(blocks, current_line);
            return;
        }
        "mention" => {
            if let Some(text) = node.pointer("/attrs/text").and_then(Value::as_str) {
                current_line.push_str(text);
            }
            return;
        }
        "emoji" => {
            if let Some(text) = node
                .pointer("/attrs/text")
                .or_else(|| node.pointer("/attrs/shortName"))
                .and_then(Value::as_str)
            {
                current_line.push_str(text);
            }
            return;
        }
        "inlineCard" => {
            if let Some(url) = node.pointer("/attrs/url").and_then(Value::as_str) {
                current_line.push_str(url);
            }
            return;
        }
        _ => {}
    }

    let is_block = matches!(
        node_type,
        "paragraph"
            | "heading"
            | "blockquote"
            | "codeBlock"
            | "listItem"
            | "panel"
            | "tableRow"
            | "rule"
    );

    if is_block {
        flush_adf_line(blocks, current_line);
    }

    if let Some(text) = node.get("text").and_then(Value::as_str) {
        current_line.push_str(text);
    }

    if let Some(content) = node.get("content").and_then(Value::as_array) {
        for child in content {
            collect_adf_text(child, blocks, current_line);
        }
    }

    if is_block {
        flush_adf_line(blocks, current_line);
    }
}

/// Builds a bounded JQL query string for Jira Cloud `/rest/api/3/search/jql`.
pub fn build_jira_jql(project_key: &str) -> String {
    let project = project_key.trim();
    if project.is_empty() {
        "updated >= -90d ORDER BY updated DESC".to_string()
    } else {
        let safe_proj = project.replace(['"', '\\'], "");
        format!("project = \"{safe_proj}\" ORDER BY updated DESC")
    }
}

fn is_valid_jira_issue_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Parses a Jira REST API v3 search response JSON into `KanbanTask` cards.
pub fn parse_jira_issues_response(base_url: &str, raw_json: &str) -> Result<Vec<KanbanTask>> {
    let root: Value =
        serde_json::from_str(raw_json).context("invalid JSON returned by Jira REST API")?;

    if let Some(errs) = root.get("errorMessages").and_then(Value::as_array)
        && let Some(first) = errs.first().and_then(Value::as_str)
    {
        return Err(anyhow!("Jira API error: {first}"));
    }

    let issues = root
        .get("issues")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing issues array in Jira response"))?;

    let base = base_url.trim_end_matches('/');
    let now = now_unix_ms();
    let mut tasks = Vec::with_capacity(issues.len());
    for issue in issues {
        let Some(key) = issue.get("key").and_then(Value::as_str) else {
            continue;
        };
        let external_id = issue
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(key)
            .to_string();
        let fields = issue.get("fields").unwrap_or(&Value::Null);
        let title = fields
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("Untitled Jira issue")
            .to_string();
        let description = extract_jira_description(fields.get("description"));
        let status_name = fields
            .pointer("/status/name")
            .and_then(Value::as_str)
            .unwrap_or("To Do");
        let status_id = opt_non_empty_str(fields.pointer("/status/id"));
        let category_key = fields
            .pointer("/status/statusCategory/key")
            .and_then(Value::as_str)
            .unwrap_or("new");
        let priority = fields
            .pointer("/priority/name")
            .and_then(Value::as_str)
            .map(map_jira_priority)
            .unwrap_or(TaskPriority::Medium);
        let assignee = opt_non_empty_str(fields.pointer("/assignee/displayName"));
        let assignee_id = opt_non_empty_str(fields.pointer("/assignee/accountId"));
        let assignee_email = opt_non_empty_str(fields.pointer("/assignee/emailAddress"));
        let assignee_avatar_url = opt_non_empty_str(fields.pointer("/assignee/avatarUrls/48x48"))
            .or_else(|| opt_non_empty_str(fields.pointer("/assignee/avatarUrls/32x32")));
        let creator = opt_non_empty_str(fields.pointer("/reporter/displayName"));
        let team_key = opt_non_empty_str(fields.pointer("/project/key"));
        let team_name = opt_non_empty_str(fields.pointer("/project/name"));
        let project_name = team_name.clone();
        let due_date = opt_non_empty_str(fields.get("duedate"));
        let comment_count = fields
            .pointer("/comment/total")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let labels = fields
            .get("labels")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        let remote_created_ms = fields
            .get("created")
            .and_then(Value::as_str)
            .and_then(parse_iso8601_to_unix_ms);
        let remote_updated_ms = fields
            .get("updated")
            .and_then(Value::as_str)
            .and_then(parse_iso8601_to_unix_ms);
        let created_ms = remote_created_ms.unwrap_or(now);
        let updated_ms = remote_updated_ms.or(remote_created_ms).unwrap_or(now);

        tasks.push(KanbanTask {
            id: Uuid::new_v4(),
            title,
            description,
            column: map_jira_status_to_column(category_key, status_name),
            priority,
            labels: Vec::new(),
            subtasks: Vec::new(),
            linked_pane_id: None,
            linked_backend: None,
            external: Some(ExternalIssueRef {
                provider: IssueSyncProvider::Jira,
                external_id,
                key: key.to_string(),
                url: format!("{base}/browse/{key}"),
                remote_status: status_name.to_string(),
                assignee,
                labels,
                assignee_id,
                assignee_email,
                assignee_avatar_url,
                creator,
                team_key,
                team_name,
                project_name,
                remote_state_id: status_id,
                remote_state_type: Some(category_key.to_string()),
                due_date,
                comment_count,
                remote_created_ms,
                remote_updated_ms,
                ..Default::default()
            }),
            assignee: None,
            due_date: None,
            estimate: None,
            created_ms,
            updated_ms,
        });
    }

    Ok(tasks)
}

/// Merges incoming remote issues into the local Space's Kanban tasks without losing local-only cards,
/// local subtasks/labels, or live `linked_pane_id` / `linked_backend` coding agent links.
///
/// Only increments `stats.updated` and updates timestamps when remote content/state/metadata changed.
pub fn merge_synced_tasks(
    existing: &[KanbanTask],
    incoming: Vec<KanbanTask>,
) -> (Vec<KanbanTask>, SyncMergeStats) {
    let mut merged = existing.to_vec();
    let mut stats = SyncMergeStats {
        added: 0,
        updated: 0,
        total_remote: incoming.len(),
    };

    for remote in incoming {
        let Some(remote_ext) = &remote.external else {
            continue;
        };
        if let Some(local) = merged.iter_mut().find(|t| {
            t.external.as_ref().is_some_and(|e| {
                e.provider == remote_ext.provider
                    && (e.external_id == remote_ext.external_id || e.key == remote_ext.key)
            })
        }) {
            let changed = local.title != remote.title
                || local.description != remote.description
                || local.column != remote.column
                || local.priority != remote.priority
                || local.external != remote.external
                || local.assignee.is_some();

            if changed {
                let incoming_remote_updated = remote_ext.remote_updated_ms;
                local.title = remote.title;
                local.description = remote.description;
                local.column = remote.column;
                local.priority = remote.priority;
                local.external = remote.external;
                local.assignee = None;
                if let Some(ts) = incoming_remote_updated {
                    local.updated_ms = local.updated_ms.max(ts);
                } else {
                    local.touch();
                }
                stats.updated += 1;
            }
        } else {
            merged.push(remote);
            stats.added += 1;
        }
    }

    (merged, stats)
}

struct TempPayloadGuard {
    path: PathBuf,
}

impl TempPayloadGuard {
    fn create(contents: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("term-emu-sync-{}.json", Uuid::new_v4()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&path)
            .with_context(|| format!("failed to create temp sync payload {}", path.display()))?;
        file.write_all(contents.as_bytes())
            .with_context(|| format!("failed to write temp sync payload {}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for TempPayloadGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn escape_curl_config_value(raw: &str) -> Result<String> {
    if raw.contains('\r') || raw.contains('\n') || raw.contains('\0') {
        return Err(anyhow!(
            "invalid control character in sync credential or header"
        ));
    }
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    Ok(out)
}

fn build_curl_stdin_config(
    headers: &[(&str, String)],
    basic_auth: Option<(&str, &str)>,
) -> Result<String> {
    let mut cfg = String::new();
    for (k, v) in headers {
        let escaped = escape_curl_config_value(&format!("{k}: {v}"))?;
        cfg.push_str("header = \"");
        cfg.push_str(&escaped);
        cfg.push_str("\"\n");
    }
    if let Some((user, pass)) = basic_auth {
        let escaped = escape_curl_config_value(&format!("{user}:{pass}"))?;
        cfg.push_str("user = \"");
        cfg.push_str(&escaped);
        cfg.push_str("\"\n");
    }
    Ok(cfg)
}

fn run_curl_json(
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    basic_auth: Option<(&str, &str)>,
    body: Option<&str>,
) -> Result<String> {
    let stdin_cfg = build_curl_stdin_config(headers, basic_auth)?;
    let _payload_guard = match body {
        Some(payload) => Some(TempPayloadGuard::create(payload)?),
        None => None,
    };

    let mut cmd = Command::new("curl");
    cmd.arg("-sS")
        .arg("--max-time")
        .arg("15")
        .arg("-X")
        .arg(method)
        .arg("-w")
        .arg("\n%{http_code}")
        .arg("-H")
        .arg("Accept: application/json")
        .arg("--config")
        .arg("-");

    if let Some(guard) = &_payload_guard {
        cmd.arg("-H")
            .arg("Content-Type: application/json")
            .arg("--data-binary")
            .arg(format!("@{}", guard.path.display()));
    }
    cmd.arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .context("failed to execute curl for issue tracker sync")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(stdin_cfg.as_bytes())
            .context("failed to pass auth config to curl stdin")?;
    }

    let output = child
        .wait_with_output()
        .context("failed waiting for curl issue tracker sync")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("Network error: {}", stderr.trim()));
    }

    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    let (resp_body, status_str) = raw
        .rsplit_once('\n')
        .map(|(b, s)| (b.to_string(), s.trim().to_string()))
        .unwrap_or((raw, String::new()));

    let status_code: u16 = status_str.parse().unwrap_or(0);
    if !(200..300).contains(&status_code) {
        let snippet: String = resp_body.chars().take(240).collect();
        return Err(anyhow!("HTTP {status_code}: {snippet}"));
    }
    Ok(resp_body)
}

const LINEAR_ISSUE_FIELDS: &str = r#"
    id
    identifier
    title
    description
    url
    priority
    branchName
    estimate
    dueDate
    createdAt
    updatedAt
    state { id name type color }
    assignee { id name displayName email avatarUrl }
    creator { name displayName }
    team { id key name }
    project { id name color }
    cycle { name number }
    parent { identifier }
    children(first: 25) { nodes { state { type } } }
    comments(first: 50) { nodes { id } }
    labels(first: 20) { nodes { name color } }
"#;

fn build_linear_pull_payload(
    team_key: &str,
    cursor: Option<&str>,
    include_workspace_meta: bool,
) -> String {
    let meta_block = if include_workspace_meta {
        r#"
            viewer { id name displayName email }
            users(first: 100) { nodes { id name displayName email active } }
        "#
    } else {
        ""
    };

    let team = team_key.trim();
    if team.is_empty() {
        let query = format!(
            r#"query($first: Int!, $after: String) {{
                {meta_block}
                issues(first: $first, after: $after, orderBy: updatedAt) {{
                    pageInfo {{ hasNextPage endCursor }}
                    nodes {{ {LINEAR_ISSUE_FIELDS} }}
                }}
            }}"#
        );
        json!({
            "query": query,
            "variables": {
                "first": 100,
                "after": cursor,
            }
        })
        .to_string()
    } else {
        let query = format!(
            r#"query($first: Int!, $after: String, $teamKey: String!) {{
                {meta_block}
                issues(first: $first, after: $after, orderBy: updatedAt, filter: {{ team: {{ key: {{ eq: $teamKey }} }} }}) {{
                    pageInfo {{ hasNextPage endCursor }}
                    nodes {{ {LINEAR_ISSUE_FIELDS} }}
                }}
            }}"#
        );
        json!({
            "query": query,
            "variables": {
                "first": 100,
                "after": cursor,
                "teamKey": team,
            }
        })
        .to_string()
    }
}

/// Fetches up to 200 recent issues (2 pages x 100) plus viewer identity and workspace members
/// from Linear's GraphQL API using typed GraphQL variables.
pub fn fetch_linear_sync_bundle(cfg: &LinearSyncConfig) -> Result<LinearSyncBundle> {
    let api_key = cfg.resolved_api_key().ok_or_else(|| {
        anyhow!("Linear API key not configured (set key in Sync Setup or LINEAR_API_KEY env var)")
    })?;

    let mut combined = LinearSyncBundle::default();
    let mut cursor: Option<String> = None;

    for page in 0..2 {
        let payload = build_linear_pull_payload(&cfg.team_key, cursor.as_deref(), page == 0);
        let resp = run_curl_json(
            "POST",
            "https://api.linear.app/graphql",
            &[("Authorization", api_key.clone())],
            None,
            Some(&payload),
        )?;
        let (page_bundle, next_cursor) = parse_linear_sync_bundle_response(&resp)?;
        if page == 0 {
            combined.viewer = page_bundle.viewer;
            combined.members = page_bundle.members;
        }
        combined.tasks.extend(page_bundle.tasks);
        match next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }

    Ok(combined)
}

/// Fetches recent issues from Linear's GraphQL API (backwards-compatible wrapper around `fetch_linear_sync_bundle`).
pub fn fetch_linear_issues(config: &LinearSyncConfig) -> Result<Vec<KanbanTask>> {
    fetch_linear_sync_bundle(config).map(|bundle| bundle.tasks)
}

/// Pushes a Kanban column change back to Linear by resolving the issue's team workflow state.
pub fn push_linear_issue_column(
    config: &LinearSyncConfig,
    issue_id: &str,
    target_column: TaskColumn,
) -> Result<String> {
    let api_key = config
        .resolved_api_key()
        .ok_or_else(|| anyhow!("Linear API key not configured"))?;

    let lookup_query = json!({
        "query": "query($id: String!) { issue(id: $id) { team { states { nodes { id name type } } } } }",
        "variables": { "id": issue_id }
    })
    .to_string();

    let resp = run_curl_json(
        "POST",
        "https://api.linear.app/graphql",
        &[("Authorization", api_key.clone())],
        None,
        Some(&lookup_query),
    )?;
    let parsed: Value = serde_json::from_str(&resp)?;
    check_linear_graphql_errors(&parsed)?;
    let states = parsed
        .pointer("/data/issue/team/states/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("could not read Linear team states for issue"))?;

    let Some((state_id, state_name)) = pick_linear_target_state_id(states, target_column) else {
        return Err(anyhow!(
            "no matching Linear workflow state for {}",
            target_column.label()
        ));
    };

    let mutation = json!({
        "query": "mutation($id: String!, $stateId: String!) { issueUpdate(id: $id, input: { stateId: $stateId }) { success } }",
        "variables": { "id": issue_id, "stateId": state_id }
    })
    .to_string();
    let update_resp = run_curl_json(
        "POST",
        "https://api.linear.app/graphql",
        &[("Authorization", api_key)],
        None,
        Some(&mutation),
    )?;
    verify_linear_issue_update_response(&update_resp)?;
    Ok(state_name)
}

/// Pushes field edits (title, description, priority, assignee) back to Linear via GraphQL `issueUpdate`.
pub fn push_linear_issue_update(
    cfg: &LinearSyncConfig,
    external_id: &str,
    title: Option<&str>,
    description: Option<&str>,
    priority: Option<TaskPriority>,
    assignee_id: Option<Option<&str>>,
) -> Result<()> {
    let api_key = cfg
        .resolved_api_key()
        .ok_or_else(|| anyhow!("Linear API key not configured"))?;

    let mut input = Map::new();
    if let Some(t) = title {
        input.insert("title".to_string(), json!(t));
    }
    if let Some(d) = description {
        input.insert("description".to_string(), json!(d));
    }
    if let Some(p) = priority {
        input.insert("priority".to_string(), json!(p.linear_value()));
    }
    if let Some(aid_opt) = assignee_id {
        match aid_opt {
            Some(aid) => {
                input.insert("assigneeId".to_string(), json!(aid));
            }
            None => {
                input.insert("assigneeId".to_string(), Value::Null);
            }
        }
    }
    if input.is_empty() {
        return Ok(());
    }

    let mutation = json!({
        "query": "mutation($id: String!, $input: IssueUpdateInput!) { issueUpdate(id: $id, input: $input) { success } }",
        "variables": { "id": external_id, "input": Value::Object(input) }
    })
    .to_string();

    let resp = run_curl_json(
        "POST",
        "https://api.linear.app/graphql",
        &[("Authorization", api_key)],
        None,
        Some(&mutation),
    )?;
    verify_linear_issue_update_response(&resp)
}

/// Fetches up to 50 recent issues from Jira REST API v3 (`/rest/api/3/search/jql`).
pub fn fetch_jira_issues(config: &JiraSyncConfig) -> Result<Vec<KanbanTask>> {
    let base_url = config.resolved_base_url().ok_or_else(|| {
        anyhow!("Jira base URL not configured (set URL in Sync Setup or JIRA_BASE_URL env var)")
    })?;
    let email = config
        .resolved_email()
        .ok_or_else(|| anyhow!("Jira email not configured (set in Sync Setup or JIRA_EMAIL)"))?;
    let token = config.resolved_api_token().ok_or_else(|| {
        anyhow!("Jira API token not configured (set in Sync Setup or JIRA_API_TOKEN)")
    })?;

    let jql = build_jira_jql(&config.project_key);

    let payload = json!({
        "jql": jql,
        "maxResults": 50,
        "fields": [
            "summary",
            "description",
            "status",
            "priority",
            "assignee",
            "reporter",
            "project",
            "issuetype",
            "labels",
            "duedate",
            "created",
            "updated",
            "comment"
        ]
    })
    .to_string();

    let url = format!("{base_url}/rest/api/3/search/jql");
    let resp = run_curl_json("POST", &url, &[], Some((&email, &token)), Some(&payload))?;
    parse_jira_issues_response(&base_url, &resp)
}

/// Selects the best Jira transition ID for a target Kanban column.
///
/// Guarantees:
/// - For `TaskColumn::Done`, explicitly excludes cancellation/rejection transitions (`cancel`,
///   `won't`, `wont`, `reject`, `duplicate`) and prefers names containing `done`, `complete`,
///   or `resolve` before falling back to any other non-excluded `Done`-category transition.
pub fn pick_jira_target_transition_id(
    transitions: &[Value],
    target: TaskColumn,
) -> Option<String> {
    fn extract(tr: &Value) -> Option<(&str, &str, &str)> {
        let id = tr
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())?;
        let to_name = tr.pointer("/to/name").and_then(Value::as_str).unwrap_or("");
        let to_cat = tr
            .pointer("/to/statusCategory/key")
            .and_then(Value::as_str)
            .unwrap_or("");
        Some((id, to_name, to_cat))
    }

    if target == TaskColumn::Done {
        let candidates: Vec<(&str, String)> = transitions
            .iter()
            .filter_map(extract)
            .filter(|(_, to_name, to_cat)| map_jira_status_to_column(to_cat, to_name) == TaskColumn::Done)
            .filter_map(|(id, to_name, _)| {
                let lower = to_name.trim().to_ascii_lowercase();
                let excluded = lower.contains("cancel")
                    || lower.contains("won't")
                    || lower.contains("wont")
                    || lower.contains("reject")
                    || lower.contains("duplicate");
                (!excluded).then_some((id, lower))
            })
            .collect();

        return candidates
            .iter()
            .find(|(_, lower)| {
                lower.contains("done") || lower.contains("complete") || lower.contains("resolve")
            })
            .or_else(|| candidates.first())
            .map(|(id, _)| (*id).to_string());
    }

    transitions
        .iter()
        .filter_map(extract)
        .find(|(_, to_name, to_cat)| map_jira_status_to_column(to_cat, to_name) == target)
        .map(|(id, _, _)| id.to_string())
}

/// Pushes a Kanban column change back to Jira using `/rest/api/3/issue/{key}/transitions`.
pub fn push_jira_issue_column(
    config: &JiraSyncConfig,
    issue_key: &str,
    target_column: TaskColumn,
) -> Result<String> {
    let trimmed_key = issue_key.trim();
    if !is_valid_jira_issue_key(trimmed_key) {
        return Err(anyhow!(
            "Invalid Jira issue key '{trimmed_key}': only ASCII alphanumeric characters and '-' are allowed"
        ));
    }
    let base_url = config
        .resolved_base_url()
        .ok_or_else(|| anyhow!("Jira base URL not configured"))?;
    let email = config
        .resolved_email()
        .ok_or_else(|| anyhow!("Jira email not configured"))?;
    let token = config
        .resolved_api_token()
        .ok_or_else(|| anyhow!("Jira API token not configured"))?;

    let url = format!("{base_url}/rest/api/3/issue/{trimmed_key}/transitions");
    let resp = run_curl_json("GET", &url, &[], Some((&email, &token)), None)?;
    let parsed: Value = serde_json::from_str(&resp)?;
    let transitions = parsed
        .get("transitions")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing transitions list from Jira"))?;

    let Some(tr_id) = pick_jira_target_transition_id(transitions, target_column) else {
        return Err(anyhow!(
            "no Jira transition available for {}",
            target_column.label()
        ));
    };
    let tr_name = transitions
        .iter()
        .find(|tr| tr.get("id").and_then(Value::as_str) == Some(tr_id.as_str()))
        .and_then(|tr| tr.pointer("/to/name").and_then(Value::as_str))
        .unwrap_or(target_column.label())
        .to_string();

    let payload = json!({ "transition": { "id": tr_id } }).to_string();
    let _ = run_curl_json("POST", &url, &[], Some((&email, &token)), Some(&payload))?;
    Ok(tr_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kanban::KanbanSubtask;
    use crate::split_tree::PaneId;

    #[test]
    fn parse_iso8601_to_unix_ms_handles_z_offsets_fractional_and_invalid() {
        assert_eq!(parse_iso8601_to_unix_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso8601_to_unix_ms("1970-01-01T00:00:00.345Z"),
            Some(345)
        );
        let z_ts = parse_iso8601_to_unix_ms("2026-12-08T14:30:12.345Z").expect("Z");
        let plus_zero = parse_iso8601_to_unix_ms("2026-12-08T14:30:12.345+00:00").expect("+00:00");
        let jira_compact =
            parse_iso8601_to_unix_ms("2026-12-08T14:30:12.345+0000").expect("+0000");
        let minus_five =
            parse_iso8601_to_unix_ms("2026-12-08T09:30:12.345-05:00").expect("-05:00");
        assert_eq!(z_ts, plus_zero);
        assert_eq!(z_ts, jira_compact);
        assert_eq!(z_ts, minus_five);

        assert_eq!(parse_iso8601_to_unix_ms("2026-02-29T00:00:00Z"), None); // 2026 not leap
        assert!(parse_iso8601_to_unix_ms("2024-02-29T00:00:00Z").is_some()); // 2024 leap
        assert_eq!(parse_iso8601_to_unix_ms("not-a-timestamp"), None);
        assert_eq!(parse_iso8601_to_unix_ms("2026-12-08T14:30:12"), None); // missing tz
        assert_eq!(parse_iso8601_to_unix_ms("1969-12-31T23:59:59Z"), None);
    }

    #[test]
    fn map_linear_state_and_priority_handle_edge_cases() {
        // state_type takes precedence so "Review Done" with completed => Done
        assert_eq!(
            map_linear_state_to_column("completed", "Review Done"),
            TaskColumn::Done
        );
        assert_eq!(
            map_linear_state_to_column("canceled", "In Review"),
            TaskColumn::Done
        );
        assert_eq!(
            map_linear_state_to_column("unstarted", "Ready for QA"),
            TaskColumn::Todo
        );
        // Word-boundary matching: "QA" matches Review, "Aquarium" stays InProgress
        assert_eq!(
            map_linear_state_to_column("started", "In Review"),
            TaskColumn::Review
        );
        assert_eq!(map_linear_state_to_column("started", "QA"), TaskColumn::Review);
        assert_eq!(
            map_linear_state_to_column("started", "Aquarium"),
            TaskColumn::InProgress
        );
        // Empty state_type fallback checks done before review
        assert_eq!(map_linear_state_to_column("", "Review Done"), TaskColumn::Done);

        // 5-tier Linear priority mapping
        assert_eq!(map_linear_priority(0), TaskPriority::None);
        assert_eq!(map_linear_priority(1), TaskPriority::Urgent);
        assert_eq!(map_linear_priority(2), TaskPriority::High);
        assert_eq!(map_linear_priority(3), TaskPriority::Medium);
        assert_eq!(map_linear_priority(4), TaskPriority::Low);
    }

    #[test]
    fn pick_linear_target_state_never_selects_canceled_for_done_and_prefers_unstarted_for_todo() {
        let states = vec![
            json!({"id": "st-triage", "name": "Triage", "type": "triage"}),
            json!({"id": "st-backlog", "name": "Backlog", "type": "backlog"}),
            json!({"id": "st-todo", "name": "Todo", "type": "unstarted"}),
            json!({"id": "st-prog", "name": "In Progress", "type": "started"}),
            json!({"id": "st-rev", "name": "In Review", "type": "started"}),
            json!({"id": "st-cancel", "name": "Canceled", "type": "canceled"}),
            json!({"id": "st-done", "name": "Done", "type": "completed"}),
        ];

        assert_eq!(
            pick_linear_target_state_id(&states, TaskColumn::Done),
            Some(("st-done", "Done".to_string()))
        );
        assert_eq!(
            pick_linear_target_state_id(&states, TaskColumn::Todo),
            Some(("st-todo", "Todo".to_string()))
        );
        assert_eq!(
            pick_linear_target_state_id(&states, TaskColumn::Review),
            Some(("st-rev", "In Review".to_string()))
        );
        assert_eq!(
            pick_linear_target_state_id(&states, TaskColumn::InProgress),
            Some(("st-prog", "In Progress".to_string()))
        );

        // If only canceled exists (no completed state), Done must return None!
        let only_canceled = vec![json!({"id": "st-cancel", "name": "Canceled", "type": "canceled"})];
        assert_eq!(pick_linear_target_state_id(&only_canceled, TaskColumn::Done), None);
    }

    #[test]
    fn parse_linear_sync_bundle_extracts_all_rich_fields_viewer_members_and_cursor() {
        let raw = r##"{
            "data": {
                "viewer": {
                    "id": "u-1",
                    "name": "Justin Smith",
                    "displayName": "justin",
                    "email": "justin@acme.com"
                },
                "users": {
                    "nodes": [
                        { "id": "u-1", "name": "Justin Smith", "displayName": "justin", "email": "justin@acme.com", "active": true },
                        { "id": "u-2", "name": "Alex Chen", "displayName": "alex", "email": "alex@acme.com", "active": true },
                        { "id": "u-old", "name": "Departed", "displayName": "old", "active": false }
                    ]
                },
                "issues": {
                    "pageInfo": { "hasNextPage": true, "endCursor": "cursor-page-2" },
                    "nodes": [
                        {
                            "id": "lin-42",
                            "identifier": "ENG-42",
                            "title": "Redesign Kanban Board",
                            "description": "Add list view and filters",
                            "url": "https://linear.app/acme/issue/ENG-42",
                            "priority": 1,
                            "branchName": "justin/eng-42-redesign-kanban",
                            "estimate": 3.5,
                            "dueDate": "2026-12-20",
                            "createdAt": "2026-12-01T10:00:00.000Z",
                            "updatedAt": "2026-12-08T14:30:12.345Z",
                            "state": { "id": "st-rev", "name": "In Review", "type": "started", "color": "#F59E0B" },
                            "assignee": {
                                "id": "u-1",
                                "name": "Justin Smith",
                                "displayName": "justin",
                                "email": "justin@acme.com",
                                "avatarUrl": "https://cdn.linear.app/u-1.png"
                            },
                            "creator": { "name": "Alex Chen", "displayName": "alex" },
                            "team": { "id": "t-eng", "key": "ENG", "name": "Engineering" },
                            "project": { "id": "p-1", "name": "Kanban v2", "color": "#5E6AD2" },
                            "cycle": { "name": "Sprint 12", "number": 12 },
                            "parent": { "identifier": "ENG-10" },
                            "children": {
                                "nodes": [
                                    { "state": { "type": "completed" } },
                                    { "state": { "type": "started" } },
                                    { "state": { "type": "canceled" } }
                                ]
                            },
                            "comments": { "nodes": [{ "id": "c-1" }] },
                            "labels": {
                                "nodes": [
                                    { "name": "ux", "color": "#5E6AD2" },
                                    { "name": "priority", "color": "#EF4444" }
                                ]
                            }
                        }
                    ]
                }
            }
        }"##;

        let (bundle, cursor) = parse_linear_sync_bundle_response(raw).expect("parse bundle");
        assert_eq!(cursor.as_deref(), Some("cursor-page-2"));
        let viewer = bundle.viewer.expect("viewer");
        assert_eq!(viewer.id, "u-1");
        assert_eq!(viewer.display_name, "justin");
        assert_eq!(bundle.members.len(), 2); // inactive user filtered out
        assert_eq!(bundle.tasks.len(), 1);

        let task = &bundle.tasks[0];
        assert_eq!(task.priority, TaskPriority::Urgent);
        assert_eq!(task.column, TaskColumn::Review);
        assert_eq!(task.effective_assignee(), Some("Justin Smith"));
        assert_eq!(task.effective_estimate(), Some(3.5));
        assert_eq!(task.effective_due_date(), Some("2026-12-20"));
        assert_eq!(
            task.effective_branch_name(),
            Some("justin/eng-42-redesign-kanban")
        );
        assert_eq!(task.label_color("ux"), Some("#5E6AD2"));
        assert!(task.matches_viewer(&viewer));

        let ext = task.external.as_ref().expect("external ref");
        assert_eq!(ext.creator.as_deref(), Some("Alex Chen"));
        assert_eq!(ext.team_key.as_deref(), Some("ENG"));
        assert_eq!(ext.team_name.as_deref(), Some("Engineering"));
        assert_eq!(ext.project_name.as_deref(), Some("Kanban v2"));
        assert_eq!(ext.project_color.as_deref(), Some("#5E6AD2"));
        assert_eq!(ext.cycle_name.as_deref(), Some("Sprint 12"));
        assert_eq!(ext.cycle_number, Some(12));
        assert_eq!(ext.remote_state_id.as_deref(), Some("st-rev"));
        assert_eq!(ext.remote_state_color.as_deref(), Some("#F59E0B"));
        assert_eq!(ext.parent_key.as_deref(), Some("ENG-10"));
        assert_eq!(ext.sub_issue_count, 3);
        assert_eq!(ext.sub_issue_done_count, 2);
        assert_eq!(ext.comment_count, 1);
        assert_eq!(
            ext.remote_updated_ms,
            parse_iso8601_to_unix_ms("2026-12-08T14:30:12.345Z")
        );
        assert_eq!(task.effective_updated_ms(), ext.remote_updated_ms.unwrap());
    }

    #[test]
    fn linear_graphql_errors_and_failed_mutations_return_errors() {
        let err_json = r#"{"errors":[{"message":"Authentication required"}]}"#;
        assert!(parse_linear_sync_bundle_response(err_json).is_err());
        assert!(verify_linear_issue_update_response(err_json).is_err());

        let rejected = r#"{"data":{"issueUpdate":{"success":false}}}"#;
        assert!(verify_linear_issue_update_response(rejected).is_err());

        let ok = r#"{"data":{"issueUpdate":{"success":true}}}"#;
        assert!(verify_linear_issue_update_response(ok).is_ok());
    }

    #[test]
    fn jira_adf_inline_joining_bounded_jql_and_issue_key_validation() {
        assert_eq!(build_jira_jql(""), "updated >= -90d ORDER BY updated DESC");
        assert_eq!(
            build_jira_jql("CORE"),
            "project = \"CORE\" ORDER BY updated DESC"
        );
        assert!(is_valid_jira_issue_key("CORE-123"));
        assert!(!is_valid_jira_issue_key("../admin"));
        assert!(!is_valid_jira_issue_key("CORE-1?expand=all"));
        assert!(!is_valid_jira_issue_key(""));

        let adf = json!({
            "type": "doc",
            "content": [
                {
                    "type": "paragraph",
                    "content": [
                        { "type": "text", "text": "Fix " },
                        { "type": "text", "text": "inline bold", "marks": [{"type": "strong"}] },
                        { "type": "text", "text": " formatting." }
                    ]
                },
                {
                    "type": "paragraph",
                    "content": [
                        { "type": "text", "text": "Ping " },
                        { "type": "mention", "attrs": { "text": "@Justin" } }
                    ]
                }
            ]
        });
        assert_eq!(
            extract_jira_description(Some(&adf)),
            "Fix inline bold formatting.\nPing @Justin"
        );
    }

    #[test]
    fn merge_synced_tasks_skips_unchanged_and_preserves_local_state_on_update() {
        let pane_id = PaneId::new();
        let mut local = KanbanTask::new("Original title", "Desc");
        local.column = TaskColumn::InProgress;
        local.priority = TaskPriority::High;
        local.labels = vec!["local-tag".into()];
        local.subtasks = vec![KanbanSubtask::new("Verify locally")];
        local.linked_pane_id = Some(pane_id);
        local.updated_ms = 1_700_000_000_000;
        local.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-1".into(),
            key: "ENG-1".into(),
            remote_status: "In Progress".into(),
            remote_updated_ms: Some(1_700_000_000_000),
            ..Default::default()
        });

        // Identical incoming task should NOT count as updated or bump updated_ms
        let incoming_same = vec![local.clone()];
        let (merged_same, stats_same) = merge_synced_tasks(&[local.clone()], incoming_same);
        assert_eq!(stats_same.added, 0);
        assert_eq!(stats_same.updated, 0);
        assert_eq!(merged_same[0].updated_ms, 1_700_000_000_000);

        // Changed incoming task updates fields while keeping local labels, subtasks, and pane link
        let mut remote_changed = KanbanTask::new("Updated title", "New desc");
        remote_changed.column = TaskColumn::Review;
        remote_changed.priority = TaskPriority::Urgent;
        remote_changed.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-1".into(),
            key: "ENG-1".into(),
            remote_status: "In Review".into(),
            remote_updated_ms: Some(1_700_000_050_000),
            ..Default::default()
        });

        let (merged_changed, stats_changed) =
            merge_synced_tasks(&[local], vec![remote_changed]);
        assert_eq!(stats_changed.added, 0);
        assert_eq!(stats_changed.updated, 1);
        assert_eq!(merged_changed[0].title, "Updated title");
        assert_eq!(merged_changed[0].column, TaskColumn::Review);
        assert_eq!(merged_changed[0].priority, TaskPriority::Urgent);
        assert_eq!(merged_changed[0].updated_ms, 1_700_000_050_000);
        assert_eq!(merged_changed[0].labels, vec!["local-tag".to_string()]);
        assert_eq!(merged_changed[0].subtasks.len(), 1);
        assert_eq!(merged_changed[0].linked_pane_id, Some(pane_id));
    }

    #[test]
    fn curl_stdin_config_escapes_quotes_and_rejects_newlines() {
        let cfg = build_curl_stdin_config(
            &[("Authorization", "lin_api_\"secret\"\\1".to_string())],
            Some(("user@acme.com", "tok")),
        )
        .expect("build config");
        assert!(cfg.contains("header = \"Authorization: lin_api_\\\"secret\\\"\\\\1\""));
        assert!(cfg.contains("user = \"user@acme.com:tok\""));

        assert!(
            build_curl_stdin_config(&[("Authorization", "bad\nheader".to_string())], None).is_err()
        );
    }

    #[test]
    fn merge_synced_tasks_clears_local_assignee_so_remote_reassignment_surfaces() {
        let mut local = KanbanTask::new("Ticket", "Body");
        local.assignee = Some("Stale Local".to_string());
        local.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-99".into(),
            key: "ENG-99".into(),
            remote_status: "Todo".into(),
            assignee: Some("Alice".into()),
            ..Default::default()
        });

        let mut remote = KanbanTask::new("Ticket", "Body");
        remote.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-99".into(),
            key: "ENG-99".into(),
            remote_status: "Todo".into(),
            assignee: Some("Bob".into()),
            ..Default::default()
        });

        let (merged, stats) = merge_synced_tasks(&[local], vec![remote]);
        assert_eq!(stats.updated, 1);
        assert_eq!(merged[0].assignee, None);
        assert_eq!(merged[0].effective_assignee(), Some("Bob"));

        // Even if remote unassigns the ticket, clearing local.assignee exposes None
        let mut remote_unassigned = KanbanTask::new("Ticket", "Body");
        remote_unassigned.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-99".into(),
            key: "ENG-99".into(),
            remote_status: "Todo".into(),
            assignee: None,
            ..Default::default()
        });
        let mut shadowed = merged[0].clone();
        shadowed.assignee = Some("Shadow".to_string());
        let (merged2, stats2) = merge_synced_tasks(&[shadowed], vec![remote_unassigned]);
        assert_eq!(stats2.updated, 1);
        assert_eq!(merged2[0].assignee, None);
        assert_eq!(merged2[0].effective_assignee(), None);
    }

    #[test]
    fn parse_linear_sync_bundle_tolerates_partial_permission_errors_when_issues_present() {
        let partial_err_json = r#"{
            "errors": [
                {"message": "Forbidden: users query not permitted", "path": ["users"]},
                {"message": "Forbidden: viewer query not permitted", "path": ["viewer"]}
            ],
            "data": {
                "viewer": null,
                "users": null,
                "issues": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": [
                        {
                            "id": "lin-7",
                            "identifier": "ENG-7",
                            "title": "Still syncs despite partial errors",
                            "description": "",
                            "url": "https://linear.app/acme/issue/ENG-7",
                            "priority": 2,
                            "state": { "id": "st-1", "name": "Todo", "type": "unstarted" }
                        }
                    ]
                }
            }
        }"#;

        let (bundle, cursor) =
            parse_linear_sync_bundle_response(partial_err_json).expect("partial errors succeed");
        assert!(cursor.is_none());
        assert!(bundle.viewer.is_none());
        assert!(bundle.members.is_empty());
        assert_eq!(bundle.tasks.len(), 1);
        assert_eq!(bundle.tasks[0].title, "Still syncs despite partial errors");
    }

    #[test]
    fn pick_jira_target_transition_never_selects_cancelled_or_wont_do_for_done() {
        let transitions = vec![
            json!({"id": "10", "to": {"name": "Cancelled", "statusCategory": {"key": "done"}}}),
            json!({"id": "11", "to": {"name": "Won't Do", "statusCategory": {"key": "done"}}}),
            json!({"id": "12", "to": {"name": "Rejected", "statusCategory": {"key": "done"}}}),
            json!({"id": "13", "to": {"name": "Duplicate", "statusCategory": {"key": "done"}}}),
            json!({"id": "14", "to": {"name": "Archived", "statusCategory": {"key": "done"}}}),
            json!({"id": "15", "to": {"name": "Done", "statusCategory": {"key": "done"}}}),
        ];
        assert_eq!(
            pick_jira_target_transition_id(&transitions, TaskColumn::Done),
            Some("15".to_string())
        );

        let only_cancelled = vec![
            json!({"id": "10", "to": {"name": "Cancelled", "statusCategory": {"key": "done"}}}),
            json!({"id": "11", "to": {"name": "Won't Do", "statusCategory": {"key": "done"}}}),
            json!({"id": "12", "to": {"name": "Wont Fix", "statusCategory": {"key": "done"}}}),
        ];
        assert_eq!(
            pick_jira_target_transition_id(&only_cancelled, TaskColumn::Done),
            None
        );

        let resolved_only = vec![
            json!({"id": "20", "to": {"name": "Cancelled", "statusCategory": {"key": "done"}}}),
            json!({"id": "21", "to": {"name": "Resolved", "statusCategory": {"key": "done"}}}),
        ];
        assert_eq!(
            pick_jira_target_transition_id(&resolved_only, TaskColumn::Done),
            Some("21".to_string())
        );
    }
}

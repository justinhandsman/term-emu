use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessResourceSample {
    pub pid: u32,
    pub rss_mb: f32,
    pub cpu_pct: f32,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct WorkspaceDiagnostics {
    pub self_pid: u32,
    pub self_rss_mb: f32,
    pub self_cpu_pct: f32,
    pub total_rss_mb: f32,
    pub child_processes: Vec<ProcessResourceSample>,
}

/// Parses `ps -eo pid=,ppid=,rss=,%cpu=,comm=` stdout for `self_pid` and all of
/// its recursive descendants via breadth-first traversal over `ppid -> children`.
pub fn parse_ps_output(stdout: &str, self_pid: u32) -> WorkspaceDiagnostics {
    let mut by_pid: HashMap<u32, ProcessResourceSample> = HashMap::new();
    let mut children_by_ppid: HashMap<u32, Vec<u32>> = HashMap::new();

    for line in stdout.lines() {
        let Some((pid, ppid, sample)) = parse_ps_line(line) else {
            continue;
        };
        if pid != ppid {
            children_by_ppid.entry(ppid).or_default().push(pid);
        }
        by_pid.insert(pid, sample);
    }

    let (self_rss_mb, self_cpu_pct) = by_pid
        .get(&self_pid)
        .map(|s| (s.rss_mb, s.cpu_pct))
        .unwrap_or((0.0, 0.0));

    let mut visited: HashSet<u32> = HashSet::new();
    visited.insert(self_pid);
    let mut queue: VecDeque<u32> = VecDeque::new();
    queue.push_back(self_pid);

    let mut child_processes: Vec<ProcessResourceSample> = Vec::new();
    while let Some(current_pid) = queue.pop_front() {
        if let Some(children) = children_by_ppid.get(&current_pid) {
            for &child_pid in children {
                if visited.insert(child_pid) {
                    queue.push_back(child_pid);
                    if let Some(sample) = by_pid.get(&child_pid) {
                        child_processes.push(sample.clone());
                    }
                }
            }
        }
    }

    child_processes.sort_by(|a, b| b.rss_mb.total_cmp(&a.rss_mb).then_with(|| a.pid.cmp(&b.pid)));

    let children_rss_mb: f32 = child_processes.iter().map(|p| p.rss_mb).sum();
    let total_rss_mb = self_rss_mb + children_rss_mb;

    WorkspaceDiagnostics {
        self_pid,
        self_rss_mb,
        self_cpu_pct,
        total_rss_mb,
        child_processes,
    }
}

fn parse_ps_line(line: &str) -> Option<(u32, u32, ProcessResourceSample)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (pid_str, rest) = split_next_token(trimmed)?;
    let (ppid_str, rest) = split_next_token(rest)?;
    let (rss_str, rest) = split_next_token(rest)?;
    let (cpu_str, cmd_rest) = split_next_token(rest)?;

    let pid: u32 = pid_str.parse().ok()?;
    let ppid: u32 = ppid_str.parse().ok()?;
    let rss_kb: u64 = rss_str.parse().ok()?;
    let raw_cpu: f32 = cpu_str.parse().ok()?;
    let cpu_pct = if raw_cpu.is_finite() { raw_cpu } else { 0.0 };
    let rss_mb = rss_kb as f32 / 1024.0;
    let command = cmd_rest.trim().to_string();

    Some((
        pid,
        ppid,
        ProcessResourceSample {
            pid,
            rss_mb,
            cpu_pct,
            command,
        },
    ))
}

fn split_next_token(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.split_once(char::is_whitespace) {
        Some((tok, rest)) => Some((tok, rest.trim_start())),
        None => Some((trimmed, "")),
    }
}

/// Collects live process diagnostics for the current process and all recursive child processes.
pub fn collect_workspace_diagnostics() -> WorkspaceDiagnostics {
    let self_pid = std::process::id();
    let Ok(output) = Command::new("ps")
        .env("LC_ALL", "C")
        .args(["-eo", "pid=,ppid=,rss=,%cpu=,comm="])
        .output()
    else {
        return WorkspaceDiagnostics {
            self_pid,
            ..WorkspaceDiagnostics::default()
        };
    };

    if !output.status.success() {
        return WorkspaceDiagnostics {
            self_pid,
            ..WorkspaceDiagnostics::default()
        };
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ps_output(&stdout, self_pid)
}

fn is_unsafe_ssh_host_char(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '`' | '$' | ';' | '|' | '&' | '\'' | '"' | '\\' | '(' | ')' | '<' | '>' | '*' | '?'
        )
}

/// Builds a hardened SSH argv vector for connecting to a remote workspace host.
///
/// Rejects empty hosts, option-like hostnames starting with `-` (including after `@`),
/// shell metacharacters, and control characters in `host` or `remote_dir`.
pub fn build_ssh_remote_command(host: &str, remote_dir: &str) -> Result<Vec<String>> {
    let host = host.trim();
    if host.is_empty() {
        bail!("SSH host cannot be empty");
    }
    if host.starts_with('-') {
        bail!("SSH host cannot start with '-'");
    }
    if host.chars().any(is_unsafe_ssh_host_char) {
        bail!("SSH host contains disallowed characters");
    }
    if let Some((user, hostname)) = host.split_once('@') {
        if user.is_empty() || hostname.is_empty() {
            bail!("SSH host must have non-empty user and hostname around '@'");
        }
        if hostname.starts_with('-') || hostname.contains('@') {
            bail!("SSH hostname part is invalid");
        }
    }

    let mut args = vec![
        "ssh".to_string(),
        "-tt".to_string(),
        "--".to_string(),
        host.to_string(),
    ];

    let dir = remote_dir.trim();
    if !dir.is_empty() {
        if dir.chars().any(char::is_control) {
            bail!("Remote directory cannot contain control characters");
        }
        let escaped = dir.replace('\'', "'\\''");
        args.push(format!("cd -- '{escaped}' && exec ${{SHELL:-/bin/sh}} -l"));
    }

    Ok(args)
}

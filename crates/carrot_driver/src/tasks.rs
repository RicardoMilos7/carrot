//! Inspectable named workspace commands in `carrot.toml` (issue #1918).
//!
//! Tasks are declared under `[tasks.<name>]` in `carrot.toml` with explicit `argv` arrays (no implicit shell
//! interpolation), optional relative `cwd`, optional `depends`, and optional `description`.
//! Tasks NEVER execute implicitly on load, build, or install — only on explicit `carrot task <name>`.
//! Supports `--list`, `--dry-run`, and `--json`, with topological dependency ordering and cycle diagnostics.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use carrot_diag::Json;

/// One named task defined under `[tasks.<name>]` in `carrot.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskSpec {
    pub(crate) name: String,
    pub(crate) argv: Vec<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) depends: Vec<String>,
    pub(crate) description: Option<String>,
}

/// A planned step in the resolved execution graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlannedStep {
    pub(crate) name: String,
    pub(crate) argv: Vec<String>,
    pub(crate) cwd: PathBuf,
    pub(crate) depends: Vec<String>,
}

fn parse_string_array(raw: &str) -> Result<Vec<String>, String> {
    let s = raw.trim();
    if !s.starts_with('[') || !s.ends_with(']') {
        return Err(format!("expected TOML array `[...]`, got `{s}`"));
    }
    let inner = &s[1..s.len() - 1];
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    let mut escape = false;
    let mut saw_token = false;
    for ch in inner.chars() {
        if escape {
            match ch {
                'n' => cur.push('\n'),
                't' => cur.push('\t'),
                '\\' => cur.push('\\'),
                '"' => cur.push('"'),
                other => cur.push(other),
            }
            escape = false;
            continue;
        }
        if in_str {
            if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
                out.push(std::mem::take(&mut cur));
                saw_token = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            in_str = true;
            saw_token = true;
        } else if ch == ',' || ch.is_whitespace() {
            continue;
        } else {
            return Err(format!("expected quoted string in array, found `{ch}`"));
        }
    }
    if in_str || saw_token {
        return Err("unterminated string in TOML array".to_string());
    }
    Ok(out)
}

fn unquote_toml(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let mut out = String::new();
        let mut esc = false;
        for ch in s[1..s.len() - 1].chars() {
            if esc {
                match ch {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    other => out.push(other),
                }
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else {
                out.push(ch);
            }
        }
        Ok(out)
    } else {
        Err(format!("expected quoted string, got `{s}`"))
    }
}

/// Parses `[tasks.<name>]` sections from a `carrot.toml` manifest text.
pub(crate) fn parse_tasks(toml_text: &str) -> Result<BTreeMap<String, TaskSpec>, String> {
    let mut tasks: BTreeMap<String, TaskSpec> = BTreeMap::new();
    let mut current: Option<String> = None;
    for (idx, raw_line) in toml_text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let header = line[1..line.len() - 1].trim();
            if let Some(name) = header.strip_prefix("tasks.") {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(format!("line {line_no}: empty task name in `[{header}]`"));
                }
                tasks.entry(name.clone()).or_insert_with(|| TaskSpec {
                    name: name.clone(),
                    argv: Vec::new(),
                    cwd: None,
                    depends: Vec::new(),
                    description: None,
                });
                current = Some(name);
            } else {
                current = None;
            }
            continue;
        }
        let Some(ref task_name) = current else { continue };
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("line {line_no}: expected `key = value` in `[tasks.{task_name}]`"));
        };
        let key = k.trim();
        let val = v.trim();
        let spec = tasks.get_mut(task_name).expect("task exists");
        match key {
            "argv" => spec.argv = parse_string_array(val).map_err(|e| format!("line {line_no}: {e}"))?,
            "depends" => spec.depends = parse_string_array(val).map_err(|e| format!("line {line_no}: {e}"))?,
            "cwd" => spec.cwd = Some(unquote_toml(val).map_err(|e| format!("line {line_no}: {e}"))?),
            "description" => spec.description = Some(unquote_toml(val).map_err(|e| format!("line {line_no}: {e}"))?),
            other => return Err(format!("line {line_no}: unknown key `{other}` in `[tasks.{task_name}]`")),
        }
    }
    Ok(tasks)
}

/// Resolves the topological execution graph for `root_task`, detecting cycles and missing tasks.
pub(crate) fn plan_task(
    tasks: &BTreeMap<String, TaskSpec>,
    root_task: &str,
    workspace_root: &Path,
) -> Result<Vec<PlannedStep>, String> {
    let mut visited = BTreeSet::new();
    let mut stack = Vec::new();
    let mut order = Vec::new();

    fn dfs(
        name: &str,
        tasks: &BTreeMap<String, TaskSpec>,
        workspace_root: &Path,
        visited: &mut BTreeSet<String>,
        stack: &mut Vec<String>,
        order: &mut Vec<PlannedStep>,
    ) -> Result<(), String> {
        if let Some(pos) = stack.iter().position(|s| s == name) {
            let mut cycle: Vec<String> = stack[pos..].to_vec();
            cycle.push(name.to_string());
            return Err(format!("task dependency cycle detected: {}", cycle.join(" -> ")));
        }
        if visited.contains(name) {
            return Ok(());
        }
        let spec = tasks.get(name).ok_or_else(|| format!("unknown task `{name}`"))?;
        stack.push(name.to_string());
        for dep in &spec.depends {
            dfs(dep, tasks, workspace_root, visited, stack, order)?;
        }
        stack.pop();
        visited.insert(name.to_string());
        let cwd = match &spec.cwd {
            Some(rel) => workspace_root.join(rel),
            None => workspace_root.to_path_buf(),
        };
        order.push(PlannedStep {
            name: spec.name.clone(),
            argv: spec.argv.clone(),
            cwd,
            depends: spec.depends.clone(),
        });
        Ok(())
    }

    dfs(root_task, tasks, workspace_root, &mut visited, &mut stack, &mut order)?;
    Ok(order)
}

/// Renders a dry-run execution graph as deterministic JSON.
pub(crate) fn plan_to_json(steps: &[PlannedStep]) -> Json {
    Json::obj([
        ("schema_version", Json::Num(1)),
        ("dry_run", Json::Bool(true)),
        (
            "steps",
            Json::Arr(
                steps
                    .iter()
                    .map(|s| {
                        Json::obj([
                            ("name", Json::str(s.name.as_str())),
                            ("argv", Json::Arr(s.argv.iter().map(|a| Json::str(a.as_str())).collect())),
                            ("cwd", Json::str(s.cwd.to_string_lossy().replace('\\', "/"))),
                            ("depends", Json::Arr(s.depends.iter().map(|d| Json::str(d.as_str())).collect())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// CLI entrypoint for `carrot task [--list] [--dry-run] [--json] [--manifest <path>] [name]`.
pub(crate) fn run(argv: &[String]) -> ExitCode {
    let mut list_only = false;
    let mut dry_run = false;
    let mut json = false;
    let mut manifest_dir = PathBuf::from(".");
    let mut task_name: Option<String> = None;

    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--list" => list_only = true,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "--manifest" | "--dir" => {
                let Some(v) = it.next() else {
                    eprintln!("error: `{arg}` needs a directory path");
                    return ExitCode::from(2);
                };
                manifest_dir = PathBuf::from(v);
            }
            other if other.starts_with('-') => {
                eprintln!("error: unknown option `{other}` for `carrot task`");
                return ExitCode::from(2);
            }
            other => task_name = Some(other.to_string()),
        }
    }

    let manifest_path = if manifest_dir.is_file() { manifest_dir.clone() } else { manifest_dir.join("carrot.toml") };
    let root = manifest_path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let text = match std::fs::read_to_string(&manifest_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: cannot read `{}`: {e}", manifest_path.display());
            return ExitCode::from(1);
        }
    };
    let tasks = match parse_tasks(&text) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };

    if list_only || task_name.is_none() {
        for spec in tasks.values() {
            let desc = spec.description.as_deref().unwrap_or("");
            println!("{:<18} {}  argv={:?}", spec.name, desc, spec.argv);
        }
        return ExitCode::SUCCESS;
    }

    let name = task_name.expect("checked");
    let steps = match plan_task(&tasks, &name, &root) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };

    if dry_run {
        if json {
            println!("{}", plan_to_json(&steps));
        } else {
            for (i, step) in steps.iter().enumerate() {
                println!("{}. {} (cwd={}) argv={:?}", i + 1, step.name, step.cwd.display(), step.argv);
            }
        }
        return ExitCode::SUCCESS;
    }

    for step in &steps {
        let Some((prog, args)) = step.argv.split_first() else { continue };
        let status = match Command::new(prog).args(args).current_dir(&step.cwd).status() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: task `{}` failed to spawn `{prog}`: {e}", step.name);
                return ExitCode::from(1);
            }
        };
        if !status.success() {
            return ExitCode::from(status.code().unwrap_or(1) as u8);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_graph_handles_spaces_in_paths_dependencies_and_cycle_diagnostics() {
        let toml = r#"
[package]
name = "demo"
version = "0.1.0"

[tasks.prepare]
argv = ["echo", "prep step"]
cwd = "sub dir with spaces"
description = "Prepare fixtures"

[tasks.verify]
argv = ["echo", "verify step"]
cwd = "sub dir with spaces"
depends = ["prepare"]
"#;
        let tasks = parse_tasks(toml).unwrap();
        let root = Path::new("workspace root");
        let plan = plan_task(&tasks, "verify", root).unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].name, "prepare");
        assert_eq!(plan[1].name, "verify");
        assert_eq!(plan[0].cwd, root.join("sub dir with spaces"));
        assert_eq!(plan[0].argv, vec!["echo", "prep step"]);

        let json = plan_to_json(&plan).to_string();
        assert!(json.contains("\"dry_run\":true"));
        assert!(json.contains("sub dir with spaces"));

        let cyclic = r#"
[tasks.a]
argv = ["echo", "a"]
depends = ["b"]

[tasks.b]
argv = ["echo", "b"]
depends = ["a"]
"#;
        let cyc_tasks = parse_tasks(cyclic).unwrap();
        let err = plan_task(&cyc_tasks, "a", root).unwrap_err();
        assert!(err.contains("cycle detected: a -> b -> a"));
    }
}

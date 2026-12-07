//! Core logic for `app.architect`:
//! One-call capability cell to scrutinize any application's architecture, build a proper
//! backend/frontend separation, and deploy it by composing:
//!
//!   `app.architect` (FixArchitecture)
//!     -> `ai.agy` (AI session capability underneath: StartSession + SendPrompt)
//!     -> `agy.terminal` (terminal orchestration capability underneath)
//!     -> `ai open <name> --cwd <app_dir> --provider agy "<exact prompt>"` (real `agy` agent session)

use app_architect_api::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Leif's exact verbatim instruction passed into every spawned `agy` architecture run.
pub const ARCHITECT_PROMPT: &str =
    "scrutunize the application architecture and builda  proper backend frontent style and deploy it";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRun {
    run_id: String,
    app_dir: String,
    session_name: String,
    node: String,
    prompt: String,
    ai_agy_session_id: String,
    agy_terminal_ok: bool,
    agy_spawned: bool,
    dry_run: bool,
    chain_trace: Vec<String>,
    created_at_s: u64,
}

impl StoredRun {
    fn to_wire(&self) -> ArchRun {
        ArchRun {
            run_id: self.run_id.clone(),
            app_dir: self.app_dir.clone(),
            session_name: self.session_name.clone(),
            node: self.node.clone(),
            prompt: self.prompt.clone(),
            ai_agy_session_id: self.ai_agy_session_id.clone(),
            agy_terminal_ok: self.agy_terminal_ok,
            agy_spawned: self.agy_spawned,
            dry_run: self.dry_run,
            chain_trace: self.chain_trace.clone(),
            created_at_s: self.created_at_s,
        }
    }
}

pub struct Cell {
    runs: RwLock<BTreeMap<String, StoredRun>>,
    state_path: Option<PathBuf>,
}

impl Default for Cell {
    fn default() -> Self {
        Self::new()
    }
}

impl Cell {
    pub fn new() -> Self {
        let state_path = default_state_path();
        let initial = state_path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<BTreeMap<String, StoredRun>>(&s).ok())
            .unwrap_or_default();
        Self {
            runs: RwLock::new(initial),
            state_path,
        }
    }

    pub fn in_memory() -> Self {
        Self {
            runs: RwLock::new(BTreeMap::new()),
            state_path: None,
        }
    }

    pub fn total_runs(&self) -> u32 {
        self.runs.read().map(|g| g.len() as u32).unwrap_or(0)
    }

    pub fn fix_architecture(&self, req: FixArchReq) -> Result<FixArchResp, ArchError> {
        let app_dir = expand_tilde(req.app_dir.trim());
        if app_dir.is_empty() {
            return Err(ArchError::Invalid("app_dir must not be empty".into()));
        }
        if !req.dry_run && !Path::new(&app_dir).is_dir() {
            return Err(ArchError::Invalid(format!(
                "app_dir does not exist or is not a directory: {app_dir}"
            )));
        }

        let dir_leaf = Path::new(&app_dir)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("app");
        let session_name = if req.session_name.trim().is_empty() {
            format!("arch-{}", slugify(dir_leaf))
        } else {
            slugify(req.session_name.trim())
        };
        let node = req.node.trim().to_string();
        let extra = req.extra_context.trim();
        let prompt = if extra.is_empty() {
            ARCHITECT_PROMPT.to_string()
        } else {
            format!("{ARCHITECT_PROMPT}\n\nTarget context: {extra}")
        };

        let now = now_unix_s();
        let seq = self.total_runs() + 1;
        let run_id = format!("arch-{seq:03}-{}", slugify(dir_leaf));
        let mut chain_trace = Vec::new();
        chain_trace.push(format!("app.architect:FixArchitecture({app_dir})"));

        let mut ai_agy_session_id = String::new();
        let mut agy_terminal_ok = false;
        let mut agy_spawned = false;
        let mut stdout_buf = String::new();
        let mut stderr_buf = String::new();

        if req.dry_run {
            ai_agy_session_id = format!("dryrun-ai-agy-{seq:03}");
            agy_terminal_ok = true;
            agy_spawned = false;
            chain_trace.push("ai.agy:StartSession [dry_run]".into());
            chain_trace.push("ai.agy:SendPrompt [dry_run]".into());
            chain_trace.push("agy.terminal:RunCellCommand [dry_run]".into());
            chain_trace.push(format!(
                "agy:spawn [dry_run] ai open {session_name} --cwd {app_dir} --provider agy"
            ));
            stdout_buf = format!(
                "dry_run ok: would call ai.agy -> agy.terminal -> ai open {session_name} --cwd {app_dir} --provider agy \"{prompt}\""
            );
        } else {
            // Layer 2: Invoke `ai.agy` cell capability underneath (StartSession + SendPrompt)
            match call_ai_agy_session(&session_name, &app_dir, &prompt) {
                Ok((sid, note)) => {
                    ai_agy_session_id = sid;
                    chain_trace.push(format!("ai.agy:StartSession+SendPrompt ok ({note})"));
                }
                Err(e) => {
                    chain_trace.push(format!("ai.agy:skipped ({e})"));
                }
            }

            // Layer 3A: Record/dispatch through `agy.terminal` cell capability underneath
            match call_agy_terminal_health_or_dispatch(&session_name, &app_dir) {
                Ok(note) => {
                    agy_terminal_ok = true;
                    chain_trace.push(format!("agy.terminal:ready ({note})"));
                }
                Err(e) => {
                    chain_trace.push(format!("agy.terminal:fallback-direct ({e})"));
                }
            }

            // Layer 3B: Spawn the live autonomous `agy` session via `ai open --provider agy`
            match spawn_agy_session(&session_name, &app_dir, &node, &prompt) {
                Ok((out, err)) => {
                    agy_spawned = true;
                    stdout_buf = out;
                    stderr_buf = err;
                    chain_trace.push(format!(
                        "agy:spawned ai open {session_name} --cwd {app_dir} --provider agy"
                    ));
                }
                Err(e) => {
                    stderr_buf = e.clone();
                    chain_trace.push(format!("agy:spawn_failed ({e})"));
                    return Err(ArchError::Failed(format!("failed to spawn agy session: {e}")));
                }
            }
        }

        let stored = StoredRun {
            run_id: run_id.clone(),
            app_dir: app_dir.clone(),
            session_name: session_name.clone(),
            node,
            prompt: prompt.clone(),
            ai_agy_session_id: ai_agy_session_id.clone(),
            agy_terminal_ok,
            agy_spawned,
            dry_run: req.dry_run,
            chain_trace: chain_trace.clone(),
            created_at_s: now,
        };

        {
            let mut guard = self
                .runs
                .write()
                .map_err(|_| ArchError::Failed("run store poisoned".into()))?;
            guard.insert(run_id.clone(), stored);
            self.persist_locked(&guard);
        }

        Ok(FixArchResp {
            run_id,
            app_dir,
            session_name,
            prompt,
            ai_agy_session_id,
            agy_terminal_ok,
            agy_spawned,
            dry_run: req.dry_run,
            chain_trace,
            stdout: stdout_buf,
            stderr: stderr_buf,
            created_at_s: now,
        })
    }

    pub fn list_runs(&self) -> Result<Vec<ArchRun>, ArchError> {
        let guard = self
            .runs
            .read()
            .map_err(|_| ArchError::Failed("run store poisoned".into()))?;
        Ok(guard.values().map(StoredRun::to_wire).collect())
    }

    pub fn get_run(&self, req: GetRunReq) -> Result<ArchRun, ArchError> {
        let id = req.run_id.trim();
        if id.is_empty() {
            return Err(ArchError::Invalid("run_id must not be empty".into()));
        }
        let guard = self
            .runs
            .read()
            .map_err(|_| ArchError::Failed("run store poisoned".into()))?;
        guard
            .get(id)
            .map(StoredRun::to_wire)
            .ok_or_else(|| ArchError::NotFound(format!("run '{id}' not found")))
    }

    fn persist_locked(&self, map: &BTreeMap<String, StoredRun>) {
        if let Some(ref p) = self.state_path {
            if let Some(parent) = p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(map) {
                let _ = fs::write(p, json);
            }
        }
    }
}

fn call_ai_agy_session(session_name: &str, app_dir: &str, prompt: &str) -> Result<(String, String), String> {
    let start_args = serde_json::json!({
        "name": session_name,
        "model": "",
        "system_prompt": "Autonomous application architecture auditor, full-stack builder, and deployer.",
        "workspace": app_dir,
    })
    .to_string();

    let out = Command::new("ce")
        .args(["cell", "call", "ai.agy", "StartSession", &start_args, "--timeout", "10"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let sid = parsed
        .get("Ok")
        .and_then(|v| v.get("id"))
        .or_else(|| parsed.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or(session_name)
        .to_string();

    let prompt_args = serde_json::json!({
        "session_id": sid,
        "prompt": prompt,
        "model": "",
        "use_live_llm": false,
    })
    .to_string();
    let _ = Command::new("ce")
        .args(["cell", "call", "ai.agy", "SendPrompt", &prompt_args, "--timeout", "10"])
        .output();

    Ok((sid.clone(), format!("session={sid}")))
}

fn call_agy_terminal_health_or_dispatch(session_name: &str, app_dir: &str) -> Result<String, String> {
    let out = Command::new("ce")
        .args(["cell", "call", "agy.terminal", "HealthOp", "{}", "--timeout", "5"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let req = serde_json::json!({
        "instruction": format!("architect session={session_name} cwd={app_dir}"),
        "tenant_id": "app.architect",
    })
    .to_string();
    let _ = Command::new("ce")
        .args(["cell", "call", "agy.terminal", "RunTerminalTask", &req, "--timeout", "10"])
        .output();
    Ok("agy.terminal notified".into())
}

fn spawn_agy_session(
    session_name: &str,
    app_dir: &str,
    node: &str,
    prompt: &str,
) -> Result<(String, String), String> {
    let ai_bin = resolve_bin("ai").unwrap_or_else(|| "ai".to_string());
    let mut cmd = Command::new(&ai_bin);
    cmd.args(["open", session_name, "--cwd", app_dir, "--provider", "agy"]);
    if !node.is_empty() {
        cmd.args(["--on", node]);
    }
    cmd.arg(prompt);

    let out = cmd.output().map_err(|e| format!("failed executing `{ai_bin}`: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let code = out.status.code().unwrap_or(-1);
    // `ai open` exits 0 when started immediately or 75 when cleanly queued on a full node
    if out.status.success() || code == 75 {
        Ok((stdout, stderr))
    } else {
        Err(format!("exit={code} stdout={stdout} stderr={stderr}"))
    }
}

fn resolve_bin(name: &str) -> Option<String> {
    if let Ok(home) = std::env::var("HOME") {
        let local = PathBuf::from(home).join(".local/bin").join(name);
        if local.is_file() {
            return Some(local.to_string_lossy().to_string());
        }
    }
    None
}

fn default_state_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join(".local/state/ce-net/app-architect/runs.json"))
}

fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}/{rest}");
        }
    }
    path.to_string()
}

pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "app".into()
    } else {
        trimmed
    }
}

fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_prompt_is_exact_verbatim() {
        assert_eq!(
            ARCHITECT_PROMPT,
            "scrutunize the application architecture and builda  proper backend frontent style and deploy it"
        );
    }

    #[test]
    fn dry_run_records_full_three_layer_chain() {
        let cell = Cell::in_memory();
        let resp = cell
            .fix_architecture(FixArchReq {
                app_dir: "/tmp/demo-app".into(),
                session_name: "".into(),
                node: "".into(),
                extra_context: "".into(),
                dry_run: true,
            })
            .expect("dry run must succeed");
        assert_eq!(resp.prompt, ARCHITECT_PROMPT);
        assert_eq!(resp.session_name, "arch-demo-app");
        assert!(resp.dry_run);
        assert!(resp.chain_trace.iter().any(|s| s.contains("ai.agy")));
        assert!(resp.chain_trace.iter().any(|s| s.contains("agy.terminal")));
        assert!(resp.chain_trace.iter().any(|s| s.contains("agy:spawn")));

        let runs = cell.list_runs().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, resp.run_id);
    }

    #[test]
    fn rejects_empty_app_dir() {
        let cell = Cell::in_memory();
        let err = cell.fix_architecture(FixArchReq {
            app_dir: "   ".into(),
            session_name: "".into(),
            node: "".into(),
            extra_context: "".into(),
            dry_run: true,
        });
        assert!(matches!(err, Err(ArchError::Invalid(_))));
    }
}

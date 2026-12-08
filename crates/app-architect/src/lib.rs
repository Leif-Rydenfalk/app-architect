//! Core logic for `app.architect`:
//! One-call capability cell that understands the `ce-net` `.cell` architecture
//! (`cell.toml`, `ceapp.toml`, `ce_wire::api!`, `ce-gate`/`ce-cap`, `ce-cap-web`,
//! `state.store`, `deploy.ship`, `cells.index`), audits any target app or `.cell` repo,
//! and spawns `agy` via the 3-layer capability chain:
//!
//!   `app.architect` (AuditCell + FixArchitecture)
//!     -> `ai.agy` (AI session capability underneath: StartSession + SendPrompt)
//!     -> `agy.terminal` (terminal orchestration capability underneath)
//!     -> `ai open <name> --cwd <app_dir> --provider agy "<exact verbatim prompt + .cell context>"`

use app_architect_api::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Leif's exact verbatim instruction preserved at the top of every spawned `agy` run.
pub const ARCHITECT_PROMPT: &str =
    "scrutunize the application architecture and builda  proper backend frontent style and deploy it";

/// Core `ce-net` `.cell` architectural knowledge injected into every `app.architect` session.
pub const CE_NET_CELL_SPEC: &str = r#"ce-net .cell Architecture Reference (MUST RESPECT & APPLY):
1. A repo reproduces a living `.cell` on `ce-net` (`a-repo-reproduces-a-cell.md`):
   - `cell.toml`: `[cell] api = "<area>.<fn>"`, `crate`, `args = ["serve"]`, `depends_on` / `needs = [...]`, `build`, `spawn`.
   - `ceapp.toml`: `[app] name`, `version`, `summary`, `runtime = "native"`, `provides = ["<api>"]`, `[native] bin = "<bin>"`.
   - `crates/<cell>-api/src/lib.rs`: typed `ce_wire::api!` schema where EVERY op declares its capability right `needs "<api>:<verb>"` and standard `900..904` CellOps (`CellSpawn`, `CellInstances`, `CellStop`, `CellDeploy`, `CellBench`).
   - `crates/<cell>/src/main.rs`: `ce_wire::blocking::Server` wrapped in `ce_gate::Gate` behind `ce-door` (`serve_door()`). Auth/caps live in `ce-gate` / capability chain, NEVER ad-hoc inside business logic.
   - `~/dev/rust-stack/cells.index`: `<api> <git_url> <dir>` so any `ce-door` on the mesh can reproduce/place the cell.
   - Durable state lives in `state.store` (or `~/.local/state/ce-net/<cell>/`) so cells can move across nodes.
2. Proper Backend + Frontend Separation:
   - Backend binds immediately (<50 ms) with `/api/health` readiness probes, never blocking startup on heavy init; multi-threaded / async handlers with strict socket timeouts; SSE streaming where interactive.
   - Frontend (`ui/` or `apps/web/`) uses modular HTML/CSS/JS or typed `ce-cap-web` SDK (`ce-wire-gen --lang ts-types|ts-web|json crates/<cell>-api/src/lib.rs -o ui/sdk` + `cap-client.js`), never hardcoded fetch boilerplate when calling `.cell` ops.
   - Keep external user storefronts clean HTTP/Web (invisible `ce-net`); use `.cell` + `ce-cap` on the backend for secure agent/company/hardware capability delegation.
3. Verification & Deployment:
   - Run `cargo test`, `cargo build --release`, `ce app install <dir>`, deploy cleanly via `deploy.ship` / `systemd` + `nginx` (or `ce-serve`), verify live `ce cell call <api> HealthOp '{}'`, and visually check rendered UI via `ceshot` at desktop (1440x900) and mobile (390x844)."#;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRun {
    run_id: String,
    app_dir: String,
    session_name: String,
    node: String,
    prompt: String,
    #[serde(default)]
    audit_score_pct: u8,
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
            audit_score_pct: self.audit_score_pct,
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

    /// Inspect any repo directory against the `ce-net` `.cell` + backend/frontend deployment invariants.
    pub fn audit_cell(&self, req: AuditCellReq) -> Result<CellAudit, ArchError> {
        let app_dir = expand_tilde(req.app_dir.trim());
        if app_dir.is_empty() {
            return Err(ArchError::Invalid("app_dir must not be empty".into()));
        }
        let root = Path::new(&app_dir);
        if !root.is_dir() {
            return Err(ArchError::Invalid(format!(
                "app_dir does not exist or is not a directory: {app_dir}"
            )));
        }
        Ok(inspect_repo_architecture(root))
    }

    pub fn fix_architecture(&self, req: FixArchReq) -> Result<FixArchResp, ArchError> {
        let app_dir = expand_tilde(req.app_dir.trim());
        if app_dir.is_empty() {
            return Err(ArchError::Invalid("app_dir must not be empty".into()));
        }
        let dir_exists = Path::new(&app_dir).is_dir();
        if !req.dry_run && !dir_exists {
            return Err(ArchError::Invalid(format!(
                "app_dir does not exist or is not a directory: {app_dir}"
            )));
        }

        let audit = if dir_exists {
            inspect_repo_architecture(Path::new(&app_dir))
        } else {
            CellAudit {
                app_dir: app_dir.clone(),
                repo_name: Path::new(&app_dir)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("app")
                    .to_string(),
                cell_api: String::new(),
                has_cell_toml: false,
                has_ceapp_toml: false,
                has_api_crate: false,
                has_ce_wire_api: false,
                has_ce_gate: false,
                has_cell_ops: false,
                has_frontend: false,
                has_typed_web_sdk: false,
                has_deploy_config: false,
                in_cells_index: false,
                score_pct: 0,
                findings: vec!["dry-run target directory does not exist locally".into()],
            }
        };

        let session_name = if req.session_name.trim().is_empty() {
            format!("arch-{}", slugify(&audit.repo_name))
        } else {
            slugify(req.session_name.trim())
        };
        let node = req.node.trim().to_string();
        let prompt = build_architect_prompt(&audit, req.extra_context.trim());

        let now = now_unix_s();
        let seq = self.total_runs() + 1;
        let run_id = format!("arch-{seq:03}-{}", slugify(&audit.repo_name));
        let mut chain_trace = Vec::new();
        chain_trace.push(format!(
            "app.architect:AuditCell({} -> score={}% findings={})",
            audit.repo_name,
            audit.score_pct,
            audit.findings.len()
        ));
        chain_trace.push(format!("app.architect:FixArchitecture({app_dir})"));

        let mut ai_agy_session_id = String::new();
        let mut agy_terminal_ok = false;
        let mut agy_spawned = false;
        let mut stdout_buf = String::new();
        let mut stderr_buf = String::new();

        if req.dry_run {
            ai_agy_session_id = format!("dryrun-ai-agy-{seq:03}");
            agy_terminal_ok = true;
            chain_trace.push("ai.agy:StartSession [dry_run]".into());
            chain_trace.push("ai.agy:SendPrompt [dry_run]".into());
            chain_trace.push("agy.terminal:RunTerminalTask [dry_run]".into());
            chain_trace.push(format!(
                "agy:spawn [dry_run] ai open {session_name} --cwd {app_dir} --provider agy"
            ));
            stdout_buf = format!(
                "dry_run ok: score={}% ({} findings) | ai.agy -> agy.terminal -> ai open {session_name} --cwd {app_dir} --provider agy",
                audit.score_pct,
                audit.findings.len()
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

            // Layer 3A: Invoke `agy.terminal` cell capability underneath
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
                    return Err(ArchError::Failed(format!(
                        "failed to spawn agy session: {e}"
                    )));
                }
            }
        }

        let stored = StoredRun {
            run_id: run_id.clone(),
            app_dir: app_dir.clone(),
            session_name: session_name.clone(),
            node,
            prompt: prompt.clone(),
            audit_score_pct: audit.score_pct,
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
            audit_score_pct: audit.score_pct,
            audit_findings: audit.findings,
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

pub fn build_architect_prompt(audit: &CellAudit, extra_context: &str) -> String {
    let mut out = String::new();
    out.push_str(ARCHITECT_PROMPT);
    out.push_str("\n\n");
    out.push_str(CE_NET_CELL_SPEC);
    out.push_str(&format!(
        "\n\nTarget Repo Audit ({} | cell_api={} | score={}%):\n",
        audit.app_dir,
        if audit.cell_api.is_empty() { "none" } else { &audit.cell_api },
        audit.score_pct
    ));
    if audit.findings.is_empty() {
        out.push_str("- All baseline .cell invariants passed; focus on deep architecture review, UI/UX polish, and production deployment.\n");
    } else {
        for f in &audit.findings {
            out.push_str(&format!("- {f}\n"));
        }
    }
    if !extra_context.is_empty() {
        out.push_str(&format!("\nAdditional caller context: {extra_context}\n"));
    }
    out
}

pub fn inspect_repo_architecture(root: &Path) -> CellAudit {
    let repo_name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("app")
        .to_string();
    let cell_toml_path = root.join("cell.toml");
    let ceapp_toml_path = root.join("ceapp.toml");
    let has_cell_toml = cell_toml_path.is_file();
    let has_ceapp_toml = ceapp_toml_path.is_file();

    let cell_toml_text = fs::read_to_string(&cell_toml_path).unwrap_or_default();
    let ceapp_toml_text = fs::read_to_string(&ceapp_toml_path).unwrap_or_default();
    let cell_api = extract_toml_field(&cell_toml_text, "api")
        .or_else(|| extract_toml_field(&cell_toml_text, "name"))
        .or_else(|| extract_toml_field(&ceapp_toml_text, "name"))
        .unwrap_or_default();

    let mut has_api_crate = false;
    let mut has_ce_wire_api = false;
    let mut has_ce_gate = false;
    let mut has_cell_ops = false;

    let crates_dir = root.join("crates");
    if let Ok(entries) = fs::read_dir(&crates_dir) {
        for ent in entries.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            let lib_rs = ent.path().join("src/lib.rs");
            let main_rs = ent.path().join("src/main.rs");
            if name.ends_with("-api") && lib_rs.is_file() {
                has_api_crate = true;
            }
            if let Ok(txt) = fs::read_to_string(&lib_rs) {
                if txt.contains("ce_wire::api!") {
                    has_ce_wire_api = true;
                }
                if txt.contains("CellSpawn") && txt.contains("CellBench") {
                    has_cell_ops = true;
                }
            }
            if let Ok(txt) = fs::read_to_string(&main_rs) {
                if txt.contains("ce_gate::Gate") || txt.contains("serve_door") {
                    has_ce_gate = true;
                }
            }
        }
    }

    let ui_dir = root.join("ui");
    let apps_web = root.join("apps/web");
    let has_frontend = ui_dir.join("index.html").is_file() || apps_web.join("index.html").is_file();
    let has_typed_web_sdk = ui_dir.join("sdk/cap-client.js").is_file()
        || apps_web.join("sdk/cap-client.js").is_file()
        || apps_web.join("api.js").is_file();
    let has_deploy_config = root.join("deploy").is_dir()
        || root.join("bin/build").is_file()
        || (has_ceapp_toml && ceapp_toml_text.contains("runtime ="));

    let in_cells_index = check_in_cells_index(&cell_api, &repo_name);

    let mut findings = Vec::new();
    if !has_cell_toml {
        findings.push("Missing cell.toml ([cell] api, crate, args, depends_on)".into());
    }
    if !has_ceapp_toml {
        findings.push("Missing ceapp.toml (needed for `ce app install`)".into());
    } else if !ceapp_toml_text.contains("runtime =") {
        findings.push("ceapp.toml is missing `runtime = \"native\"` (ce app install rejects it)".into());
    }
    if !has_api_crate || !has_ce_wire_api {
        findings.push("Missing typed `crates/<cell>-api` crate with `ce_wire::api!` schema".into());
    }
    if !has_ce_gate {
        findings.push("Backend does not serve behind `ce_gate::Gate` / `serve_door()`".into());
    }
    if !has_cell_ops {
        findings.push("Missing standard 900..904 CellOps (CellSpawn/Instances/Stop/Deploy/Bench)".into());
    }
    if !has_frontend {
        findings.push("No separate frontend directory (`ui/index.html` or `apps/web/index.html`)".into());
    } else if !has_typed_web_sdk {
        findings.push("Frontend lacks typed API client (`ui/sdk/cap-client.js` via ce-wire-gen or `apps/web/api.js`)".into());
    }
    if !has_deploy_config {
        findings.push("Missing deployment manifest (`deploy/` systemd+nginx or `bin/build` + deploy.ship target)".into());
    }
    if !in_cells_index && !cell_api.is_empty() {
        findings.push(format!(
            "Cell `{cell_api}` not registered in ~/dev/rust-stack/cells.index for mesh reproduction"
        ));
    }

    let checks = [
        has_cell_toml,
        has_ceapp_toml,
        has_api_crate,
        has_ce_wire_api,
        has_ce_gate,
        has_cell_ops,
        has_frontend,
        has_typed_web_sdk,
        has_deploy_config,
        in_cells_index,
    ];
    let passed = checks.iter().filter(|&&b| b).count();
    let score_pct = ((passed * 100) / checks.len()) as u8;

    CellAudit {
        app_dir: root.to_string_lossy().to_string(),
        repo_name,
        cell_api,
        has_cell_toml,
        has_ceapp_toml,
        has_api_crate,
        has_ce_wire_api,
        has_ce_gate,
        has_cell_ops,
        has_frontend,
        has_typed_web_sdk,
        has_deploy_config,
        in_cells_index,
        score_pct,
        findings,
    }
}

fn extract_toml_field(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let val = val.trim().trim_matches('"').trim_matches('\'');
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn check_in_cells_index(cell_api: &str, repo_name: &str) -> bool {
    let Ok(home) = std::env::var("HOME") else {
        return false;
    };
    let idx = PathBuf::from(home).join("dev/rust-stack/cells.index");
    let Ok(text) = fs::read_to_string(idx) else {
        return false;
    };
    text.lines().any(|l| {
        let mut parts = l.split_whitespace();
        let api = parts.next().unwrap_or("");
        let _url = parts.next().unwrap_or("");
        let dir = parts.next().unwrap_or("");
        (!cell_api.is_empty() && api == cell_api) || dir == repo_name
    })
}

fn call_ai_agy_session(session_name: &str, app_dir: &str, prompt: &str) -> Result<(String, String), String> {
    let start_args = serde_json::json!({
        "name": session_name,
        "model": "",
        "system_prompt": "Autonomous ce-net .cell architecture auditor, backend/frontend builder, and deployer.",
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
    fn dry_run_includes_verbatim_prompt_and_dotcell_spec() {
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
        assert!(resp.prompt.starts_with(ARCHITECT_PROMPT));
        assert!(resp.prompt.contains("ce-net .cell Architecture Reference"));
        assert!(resp.prompt.contains("ce_wire::api!"));
        assert!(resp.prompt.contains("ce-cap-web"));
        assert_eq!(resp.session_name, "arch-demo-app");
        assert!(resp.chain_trace.iter().any(|s| s.contains("AuditCell")));
        assert!(resp.chain_trace.iter().any(|s| s.contains("ai.agy")));
        assert!(resp.chain_trace.iter().any(|s| s.contains("agy.terminal")));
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

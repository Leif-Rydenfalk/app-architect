//! `app-architect`: Native `ce-net` cell (`serve`) and ergonomic CLI (`audit`, `fix`, `list`).
use app_architect_api::*;
use ce_wire::blocking::Server;
use std::sync::Arc;
use std::time::Instant;

fn serve() -> Result<(), String> {
    let me = ce_gate::node_identity().map_err(|e| e.to_string())?;
    let started = Instant::now();
    let gate = ce_gate::Gate::<AppArchitect>::new(me.node_id(), ce_gate::mesh_roots()).into_fn();
    let cell = Arc::new(app_architect::Cell::new());

    let c_health = Arc::clone(&cell);
    let c_fix = Arc::clone(&cell);
    let c_list = Arc::clone(&cell);
    let c_get = Arc::clone(&cell);
    let c_audit = Arc::clone(&cell);

    Server::<AppArchitect>::new(gate)
        .on::<HealthOp, _>(move |_: (), _| {
            Ok(Health {
                ok: true,
                version: env!("CARGO_PKG_VERSION").into(),
                uptime_s: started.elapsed().as_secs(),
                canonical_prompt: app_architect::ARCHITECT_PROMPT.into(),
                total_runs: c_health.total_runs(),
            })
        })
        .on::<FixArchitecture, _>(move |r: FixArchReq, _| Ok(c_fix.fix_architecture(r)))
        .on::<ListRuns, _>(move |_: (), _| Ok(c_list.list_runs()))
        .on::<GetRun, _>(move |r: GetRunReq, _| Ok(c_get.get_run(r)))
        .on::<AuditCell, _>(move |r: AuditCellReq, _| Ok(c_audit.audit_cell(r)))
        .on::<CellSpawn, _>(|r: SpawnReq, _| {
            Ok(ce_wire::cellops::spawn(&r.node, r.n)
                .map(|ids| SpawnResp { ids })
                .map_err(CellOpsError::Failed))
        })
        .on::<CellInstances, _>(|r: InstancesReq, _| {
            Ok(ce_wire::cellops::instances(&r.node)
                .map(|ids| InstancesResp { ids })
                .map_err(CellOpsError::Failed))
        })
        .on::<CellStop, _>(|r: StopIdReq, _| {
            Ok(ce_wire::cellops::stop(&r.id)
                .map(|stopped| StopIdResp { stopped })
                .map_err(CellOpsError::Failed))
        })
        .on::<CellDeploy, _>(|r: DeployReq, _| {
            Ok(ce_wire::cellops::deploy(&r.node, &r.version)
                .map(|version| DeployResp { ok: true, version })
                .map_err(CellOpsError::Failed))
        })
        .on::<CellBench, _>(|r: BenchReq, _| {
            Ok(ce_wire::cellops::bench(&r.op, r.n)
                .map(|(p50, p95, errors)| BenchResp {
                    p50_ms: p50,
                    p95_ms: p95,
                    errors,
                })
                .map_err(CellOpsError::Failed))
        })
        .serve_door()
        .map_err(|e| e.to_string())
}

fn flag_val(args: &[String], flag: &str) -> String {
    for i in 0..args.len() {
        if args[i] == flag {
            if let Some(v) = args.get(i + 1) {
                return v.clone();
            }
        }
    }
    String::new()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r: Result<(), String> = match args.first().map(String::as_str) {
        Some("serve") => serve(),
        Some("audit") => {
            let rest = &args[1..];
            let app_dir = rest
                .first()
                .filter(|s| !s.starts_with("--"))
                .cloned()
                .unwrap_or_else(|| flag_val(rest, "--dir"));
            let cell = app_architect::Cell::new();
            match cell.audit_cell(AuditCellReq { app_dir }) {
                Ok(a) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "app_dir": a.app_dir,
                            "repo_name": a.repo_name,
                            "cell_api": a.cell_api,
                            "score_pct": a.score_pct,
                            "has_cell_toml": a.has_cell_toml,
                            "has_ceapp_toml": a.has_ceapp_toml,
                            "has_api_crate": a.has_api_crate,
                            "has_ce_wire_api": a.has_ce_wire_api,
                            "has_ce_gate": a.has_ce_gate,
                            "has_cell_ops": a.has_cell_ops,
                            "has_frontend": a.has_frontend,
                            "has_typed_web_sdk": a.has_typed_web_sdk,
                            "has_deploy_config": a.has_deploy_config,
                            "in_cells_index": a.in_cells_index,
                            "findings": a.findings,
                        }))
                        .unwrap()
                    );
                    Ok(())
                }
                Err(e) => Err(format!("{e:?}")),
            }
        }
        Some("fix") => {
            let rest = &args[1..];
            let app_dir = rest
                .first()
                .filter(|s| !s.starts_with("--"))
                .cloned()
                .unwrap_or_else(|| flag_val(rest, "--dir"));
            let req = FixArchReq {
                app_dir,
                session_name: flag_val(rest, "--name"),
                node: flag_val(rest, "--on"),
                extra_context: flag_val(rest, "--extra"),
                dry_run: rest.iter().any(|a| a == "--dry-run"),
            };
            let cell = app_architect::Cell::new();
            match cell.fix_architecture(req) {
                Ok(resp) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "run_id": resp.run_id,
                            "app_dir": resp.app_dir,
                            "session_name": resp.session_name,
                            "audit_score_pct": resp.audit_score_pct,
                            "audit_findings": resp.audit_findings,
                            "ai_agy_session_id": resp.ai_agy_session_id,
                            "agy_terminal_ok": resp.agy_terminal_ok,
                            "agy_spawned": resp.agy_spawned,
                            "dry_run": resp.dry_run,
                            "chain_trace": resp.chain_trace,
                            "stdout": resp.stdout,
                            "stderr": resp.stderr,
                            "created_at_s": resp.created_at_s,
                        }))
                        .unwrap()
                    );
                    Ok(())
                }
                Err(e) => Err(format!("{e:?}")),
            }
        }
        Some("list") => {
            let cell = app_architect::Cell::new();
            match cell.list_runs() {
                Ok(runs) => {
                    for r in runs {
                        println!(
                            "{} | {} | score={}% | {} | spawned={} | dry_run={}",
                            r.run_id, r.session_name, r.audit_score_pct, r.app_dir, r.agy_spawned, r.dry_run
                        );
                    }
                    Ok(())
                }
                Err(e) => Err(format!("{e:?}")),
            }
        }
        _ => Err(
            "usage:\n  app-architect serve\n  app-architect audit <app_dir>\n  app-architect fix <app_dir> [--name <slug>] [--on <node>] [--extra <ctx>] [--dry-run]\n  app-architect list"
                .into(),
        ),
    };
    if let Err(e) = r {
        eprintln!("app-architect: {e}");
        std::process::exit(1);
    }
}

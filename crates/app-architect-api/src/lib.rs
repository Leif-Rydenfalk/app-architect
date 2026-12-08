//! `app.architect`: One-call `ce-net` capability cell to scrutinize any application or `.cell`
//! architecture, build a proper backend/frontend separation, and deploy it by composing
//! over `ai.agy` (AI cell capability) and `agy.terminal` + `agy` CLI underneath.

ce_wire::api! {
    api AppArchitect = "app.architect", version 1;
    types {
        pub struct Health {
            pub ok: bool,
            pub version: String,
            pub uptime_s: u64,
            pub canonical_prompt: String,
            pub total_runs: u32,
        }
        pub struct AuditCellReq {
            pub app_dir: String,
        }
        pub struct CellAudit {
            pub app_dir: String,
            pub repo_name: String,
            pub cell_api: String,
            pub has_cell_toml: bool,
            pub has_ceapp_toml: bool,
            pub has_api_crate: bool,
            pub has_ce_wire_api: bool,
            pub has_ce_gate: bool,
            pub has_cell_ops: bool,
            pub has_frontend: bool,
            pub has_typed_web_sdk: bool,
            pub has_deploy_config: bool,
            pub in_cells_index: bool,
            pub score_pct: u8,
            pub findings: Vec<String>,
        }
        pub struct FixArchReq {
            pub app_dir: String,
            pub session_name: String,
            pub node: String,
            pub extra_context: String,
            pub dry_run: bool,
        }
        pub struct FixArchResp {
            pub run_id: String,
            pub app_dir: String,
            pub session_name: String,
            pub prompt: String,
            pub audit_score_pct: u8,
            pub audit_findings: Vec<String>,
            pub ai_agy_session_id: String,
            pub agy_terminal_ok: bool,
            pub agy_spawned: bool,
            pub dry_run: bool,
            pub chain_trace: Vec<String>,
            pub stdout: String,
            pub stderr: String,
            pub created_at_s: u64,
        }
        pub struct GetRunReq {
            pub run_id: String,
        }
        pub struct ArchRun {
            pub run_id: String,
            pub app_dir: String,
            pub session_name: String,
            pub node: String,
            pub prompt: String,
            pub audit_score_pct: u8,
            pub ai_agy_session_id: String,
            pub agy_terminal_ok: bool,
            pub agy_spawned: bool,
            pub dry_run: bool,
            pub chain_trace: Vec<String>,
            pub created_at_s: u64,
        }
        pub enum ArchError {
            Invalid(String),
            NotFound(String),
            Failed(String),
        }
        pub struct SpawnReq { pub node: String, pub n: u32 }
        pub struct SpawnResp { pub ids: Vec<String> }
        pub struct InstancesReq { pub node: String }
        pub struct InstancesResp { pub ids: Vec<String> }
        pub struct StopIdReq { pub id: String }
        pub struct StopIdResp { pub stopped: bool }
        pub struct DeployReq { pub node: String, pub version: String }
        pub struct DeployResp { pub ok: bool, pub version: String }
        pub struct BenchReq { pub op: String, pub n: u32 }
        pub struct BenchResp { pub p50_ms: f64, pub p95_ms: f64, pub errors: u32 }
        pub enum CellOpsError { Invalid(String), Failed(String) }
    }
    ops {
        1 => HealthOp(()) -> Health, needs "app.architect:health";
        2 => FixArchitecture(FixArchReq) -> Result<FixArchResp, ArchError>, needs "app.architect:fix", deadline_ms 300000;
        3 => ListRuns(()) -> Result<Vec<ArchRun>, ArchError>, needs "app.architect:read";
        4 => GetRun(GetRunReq) -> Result<ArchRun, ArchError>, needs "app.architect:read";
        5 => AuditCell(AuditCellReq) -> Result<CellAudit, ArchError>, needs "app.architect:read";
        900 => CellSpawn(SpawnReq) -> Result<SpawnResp, CellOpsError>, needs "app.architect:spawn";
        901 => CellInstances(InstancesReq) -> Result<InstancesResp, CellOpsError>, needs "app.architect:instances";
        902 => CellStop(StopIdReq) -> Result<StopIdResp, CellOpsError>, needs "app.architect:stop";
        903 => CellDeploy(DeployReq) -> Result<DeployResp, CellOpsError>, needs "app.architect:deploy";
        904 => CellBench(BenchReq) -> Result<BenchResp, CellOpsError>, needs "app.architect:bench";
    }
}

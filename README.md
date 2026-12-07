# `app.architect`

One-call `ce-net` Rust capability cell that scrutinizes any application's architecture, builds a clean backend/frontend separation, and deploys it by composing over **`ai.agy`** and **`agy.terminal`** + **`agy`** underneath.

## Capability Stack

```text
app.architect (FixArchitecture)
  └─> ai.agy (StartSession + SendPrompt)
        └─> agy.terminal (HealthOp + RunTerminalTask)
              └─> ai open <session> --cwd <app_dir> --provider agy "<exact verbatim prompt>"
```

Canonical verbatim prompt:
```text
scrutunize the application architecture and builda  proper backend frontent style and deploy it
```

## Operations (`app.architect` v1)
- `1 => HealthOp(()) -> Health` (`app.architect:health`)
- `2 => FixArchitecture(FixArchReq) -> Result<FixArchResp, ArchError>` (`app.architect:fix`)
- `3 => ListRuns(()) -> Result<Vec<ArchRun>, ArchError>` (`app.architect:read`)
- `4 => GetRun(GetRunReq) -> Result<ArchRun, ArchError>` (`app.architect:read`)
- `900..904` standard CellOps (`CellSpawn`, `CellInstances`, `CellStop`, `CellDeploy`, `CellBench`).

## Usage

```bash
# Via ce-net cell call:
ce cell call app.architect FixArchitecture '{"app_dir":"/Users/leifrydenfalk/dev/my-app","session_name":"","node":"","extra_context":"","dry_run":false}' --on macbook

# Via direct CLI:
app-architect fix ~/dev/my-app
app-architect fix ~/dev/my-app --dry-run
app-architect list
```

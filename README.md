# localhouse-cli (`localhouse`)

<p align="center">
  <a href="https://github.com/david-engelmann/localhouse-cli/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/david-engelmann/localhouse-cli/ci.yml?branch=main&style=flat-square&label=CI" alt="CI" /></a>
  <a href="https://crates.io/crates/localhouse-cli"><img src="https://img.shields.io/crates/v/localhouse-cli?style=flat-square&color=ff5a36" alt="crates.io" /></a>
  <a href="https://docs.rs/localhouse-core"><img src="https://img.shields.io/docsrs/localhouse-core?style=flat-square&label=docs.rs" alt="docs.rs" /></a>
  <a href="https://github.com/david-engelmann/localhouse-cli/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-3b82f6?style=flat-square" alt="License: MIT" /></a>
  <a href="https://localhouse.dev/"><img src="https://img.shields.io/badge/suite-localhouse.dev-0f6b63?style=flat-square" alt="localhouse.dev" /></a>
</p>

**Single-command orchestrator for the [`localhouse.dev`](https://localhouse.dev) suite** — `localhouse init && localhouse up` boots shared Delta/Iceberg local storage, shared local synthetic OAuth 2.0 / Unity Catalog identity, health-checked child daemons (`zerobusd`, `opensharing`, `sqlhoused`, `vectorhoused`), and a crisp embedded status console with zero cloud credentials.

> Not affiliated with or endorsed by Databricks.

## Install

```bash
# Fast SHA-256 verified prebuilt binary (Linux x86_64, macOS arm64/x86_64)
curl -fsSL https://get.localhouse.dev/localhouse | sh

# Or prebuilt binary via cargo-binstall
cargo binstall localhouse-cli

# Or build from crates.io / source (requires Rust 1.95.0+)
cargo install localhouse-cli
```

## 60-Second Quickstart

```bash
# 1. Scaffold localhouse.toml and shared .localhouse/data/{delta,iceberg,vector,logs}
localhouse init --preset full

# 2. Check installed suite binaries, versions, and TCP port availability
localhouse doctor

# 3. Boot enabled daemons + local OAuth server + embedded console (http://127.0.0.1:8090)
localhouse up

# Or run detached in CI / background terminals
localhouse up --detach --only zerobus,sqlhouse

# 4. Run any tool with synthetic local env vars injected
localhouse exec -- env | grep -E 'LOCALHOUSE|DATABRICKS|ZEROBUS'

# 5. Inspect live status or tear down cleanly (SIGTERM -> bounded wait -> SIGKILL)
localhouse status --json
localhouse down
```

## Subcommands

| Command | Description |
|---|---|
| `localhouse init [--preset full\|ingest\|sql\|ci] [--out localhouse.toml] [--force]` | Scaffold `localhouse.toml` and `.localhouse/data/{delta,iceberg,vector,logs}`. |
| `localhouse up [--config localhouse.toml] [--detach] [--only ...] [--no-console] [--console-port N] [--ready-timeout N]` | Validate config, detect port conflicts, start local OAuth + enabled daemons, poll HTTP readiness, track PIDs/state, and serve the web console. |
| `localhouse down [--config localhouse.toml] [--timeout N]` | Gracefully stop supervisor and all managed child process groups (`SIGTERM` -> wait -> `SIGKILL`) and clean up `.localhouse/state.json`. |
| `localhouse status [--config localhouse.toml] [--json]` | Live PID liveness, HTTP health probes, port map, and shared data directory usage. |
| `localhouse doctor [--config localhouse.toml] [--json] [--strict]` | Check suite binaries (`zerobusd`, `opensharing`, `sqlhoused`, `vectorhoused`, `pipesql`, `icegauge`, `lakewatch-local`, `lakeflow-local`), versions, optional `docker`/`duckdb`, ports, and installer commands. |
| `localhouse install [tool\|all] [--manifest-url https://get.localhouse.dev/json] [--bin-dir DIR]` | Download and extract SHA-256-verified release binaries (rejects plaintext remote URLs, mismatched digests, traversal, and links). |
| `localhouse exec [--config localhouse.toml] -- <cmd...>` | Execute any command directly with `ZEROBUS_ENDPOINT`, `UNITY_CATALOG_URL`, `DATABRICKS_HOST`, `DATABRICKS_TOKEN` (dev-only synthetic), `OPENSHARING_PROFILE`, and suite URLs pre-injected. |
| `localhouse ci-action [--services zerobus,sqlhouse] [--out .github/workflows/localhouse-ci.yml]` | Emit a drop-in zero-credential GitHub Actions workflow. |

## Configuration (`localhouse.toml`)

```toml
[workspace]
data_dir = ".localhouse/data"
catalog = "main"
bind = "127.0.0.1"
env_file = ".localhouse/env"
state_file = ".localhouse/state.json"
console_port = 8090

[auth]
enabled = true
port = 8081
issuer = "http://127.0.0.1:8081/oidc/v1"

[[auth.principals]]
client_id = "sp-localhouse-dev"
client_secret = "localhouse-dev-only-not-a-secret"
role = "admin"
comment = "Synthetic dev-only local principal (not a cloud credential)"

[services.zerobus]
enabled = true
binary = "zerobusd"
port = 8080
grpc_port = 50051
health_url = "http://127.0.0.1:8080/readyz"
args = ["serve"]
readiness_timeout_secs = 30
shutdown_timeout_secs = 5
```

All exported tokens and seeded principals are clearly labeled synthetic dev-only placeholders and never resemble real cloud credentials.

## Embedded Local Console (`http://127.0.0.1:8090`)

Zero external CDN dependencies (Swiss-paper light mode default + obsidian dark toggle persisted in `localStorage`).

| Endpoint | Description |
|---|---|
| `GET /` | Embedded local status UI: services, port map, PIDs, discovered Delta/Iceberg tables, copyable CLI snippets, live SSE log viewer. |
| `GET /api/v1/status` | JSON orchestrator status, uptime, storage usage, service states, discovered tables, and command snippets. |
| `GET /api/v1/logs` | Secret-scrubbed bounded ring-buffer logs as JSON (`?limit=200&service=zerobus`) or SSE (`?stream=1` or `Accept: text/event-stream`). |
| `POST /api/v1/probe/{service}` | Run an on-demand HTTP health probe and return latency, status code, and secret-scrubbed response preview. |
| `POST /api/v1/auth/mint` | Mint a synthetic dev-only local OAuth token for a seeded principal (`sp-localhouse-dev`, `sp-localhouse-readonly`). |
| `GET /healthz` | Orchestrator liveness (`200 OK`). |
| `GET /readyz` | Orchestrator readiness (`200 OK` when ready, `503` while starting). |

## Exit Codes

| Code | Meaning |
|---:|---|
| `0` | Success |
| `1` | Runtime, config, port conflict, or service readiness failure |
| `2` | Invalid CLI syntax or missing required arguments |
| `3` | Doctor/health verification or secret-leak audit failure |

## Workspace Crates

- [`crates/localhouse-core`](crates/localhouse-core) — Config parser/validator, shared data layout, local synthetic OAuth server, port conflict checker, bounded secret-scrubbed log buffer, child process supervisor, SHA-256-verified manifest installer, doctor diagnostics, and CI workflow generator.
- [`crates/localhouse-console`](crates/localhouse-console) — Embedded offline-first Axum console and live SSE log stream.
- [`crates/localhouse-cli`](crates/localhouse-cli) — `localhouse` binary CLI and offline end-to-end integration tests.

## Drop-In GitHub Actions Workflow

```bash
localhouse ci-action --services zerobus,sqlhouse --out .github/workflows/localhouse-ci.yml
```

Generates a zero-credential workflow that installs SHA-256-verified binaries, boots `localhouse up --detach`, runs your tests via `localhouse exec -- ...`, and tears down cleanly with `if: always()`.

## Part of [localhouse.dev](https://localhouse.dev)

*LocalStack for the Modern Lakehouse* — offline-first Rust tools for testing Databricks, Delta Lake, and Iceberg workloads locally in CI with zero cloud credentials:

- [`zerobus-local`](https://zerobus.localhouse.dev) ([GitHub](https://github.com/david-engelmann/zerobus-local)) — MinIO-style local ingest daemon wire-compatible with Databricks Zerobus Ingest landing ACID Delta tables.
- [`pipesql-rs`](https://pipesql.localhouse.dev) ([GitHub](https://github.com/david-engelmann/pipesql-rs)) — Native Rust compiler, dialect validator, formatter, and DataFusion runner for Databricks SQL Pipe Syntax (`|>`).
- [`opensharing-rs`](https://opensharing.localhouse.dev) ([GitHub](https://github.com/david-engelmann/opensharing-rs)) — Native Rust server, async client, and CLI for OpenSharing v2 & Delta Sharing.
- [`icegauge`](https://icegauge.localhouse.dev) ([GitHub](https://github.com/david-engelmann/icegauge)) — Multi-engine Apache Iceberg REST conformance suite and token-scrubbing VCR replay proxy.
- [`lakewatch-local`](https://lakewatch.localhouse.dev) ([GitHub](https://github.com/david-engelmann/lakewatch-local)) — Offline Detection-as-Code runtime for Databricks Lakewatch.

See [COMPATIBILITY.md](COMPATIBILITY.md), [SECURITY.md](SECURITY.md), [CONTRIBUTING.md](CONTRIBUTING.md), and [CHANGELOG.md](CHANGELOG.md).

## License

MIT — see [LICENSE](LICENSE).

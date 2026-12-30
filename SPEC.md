# SPEC.md — localhouse-cli

## Goal
Provide a single, deterministic, offline-first CLI (`localhouse`) that unifies the `localhouse.dev` suite on laptops and in CI—comparable to how `localstack` orchestrates local cloud services.

## Configuration (`localhouse.toml`)
- `[workspace]`: `data_dir` (default `.localhouse/data`), `catalog` (default `main`), `bind` (default `127.0.0.1`), `env_file` output (`.localhouse/env`).
- `[auth]`: local OAuth 2.0 `/oidc/v1/token` port, issuer, seeded local service principals (clearly labeled synthetic dev-only IDs).
- `[services.<name>]`: `enabled`, `binary`, `port`, `grpc_port`, `health_url`, `args`, `env` for `zerobus`, `opensharing`, `sqlhouse`, `vectorhouse`, plus CLI tool verification for `pipesql`, `icegauge`, `lakewatch-local`, `lakeflow-local`.

## CLI Subcommands
- `localhouse init [--preset full|ingest|sql|ci] [--out localhouse.toml]` — scaffold config + sample directory layout.
- `localhouse up [--config localhouse.toml] [--detach] [--only zerobus,opensharing]` — boot enabled services with port conflict checks, readiness probes, PID/state tracking, and unified console.
- `localhouse down [--config localhouse.toml]` — graceful SIGTERM -> bounded wait -> SIGKILL shutdown & state cleanup.
- `localhouse status [--json]` — live health, PID, uptime, port map, and data dir usage.
- `localhouse doctor [--json]` — detect installed suite binaries, versions, port availability, optional Docker/DuckDB, and checksum installer commands.
- `localhouse install [tool|all]` — download checksum-verified release binaries using the `https://get.localhouse.dev/json` manifest contract (offline mockable in tests).
- `localhouse exec -- <cmd...>` — execute any command with `ZEROBUS_ENDPOINT`, `UNITY_CATALOG_URL`, `DATABRICKS_HOST`, `DATABRICKS_TOKEN` (local synthetic), `OPENSHARING_PROFILE`, etc. pre-injected.
- `localhouse ci-action [--services zerobus,sqlhouse] [--out .github/workflows/localhouse-ci.yml]` — emit drop-in zero-credential GitHub Actions workflow.

## Local Console Endpoints
- `GET /` — clean embedded local status & control console (light architectural paper + dark mode toggle, zero external CDN dependencies).
- `GET /api/v1/status` — JSON service health, ports, PIDs, data dir stats.
- `GET /api/v1/logs` — bounded ring-buffer multiplexed log stream (SSE/JSON).
- `GET /healthz`, `GET /readyz` — orchestrator liveness/readiness.

## Exit Codes
- `0`: Success
- `1`: Runtime, config, port conflict, or service readiness failure
- `2`: Invalid CLI syntax or missing required arguments
- `3`: Doctor/health verification or secret-leak audit failure

## Out of Scope (v0.1.0)
- Multi-host clustering, Kubernetes Helm charts, cloud deployment, or automatic live Databricks credential forwarding.

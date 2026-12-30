# AGENTS.md — localhouse-cli

`localhouse-cli` (`localhouse`) is the single-command orchestrator for the `localhouse.dev` suite: `localhouse up` boots shared Delta/Iceberg local storage, shared local OAuth/Unity Catalog identity, managed child daemons (`zerobusd`, `opensharing`, `vectorhoused`, `sqlhoused`), and a unified local web console.

## Workspace Layout
- `crates/localhouse-core`: `localhouse.toml` config loader/validator, shared Delta/Iceberg data directory layout, shared local OAuth 2.0 / UC token issuer & port registry, child process supervisor with health checks, readiness polling, log multiplexing, and graceful shutdown.
- `crates/localhouse-console`: Embedded Axum local web console serving live daemon health, port map, unified log stream (SSE), shared table catalog, and copyable SDK/CLI env snippets.
- `crates/localhouse-cli`: `localhouse` binary CLI (`up`, `down`, `status`, `doctor`, `init`, `install`, `exec`, `ci-action`) with clear `--help`, actionable errors, and documented exit codes (`0`/`1`/`2`/`3`).

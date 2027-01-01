# Changelog

All notable changes to `localhouse-cli` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.1] - 2027-01-01

### Added
- Redesigned embedded zero-CDN local console UI with fixed navigation sidebar, frosted glass topbar, Atelier Paper light & Obsidian Studio dark themes, 5 views (`Overview`, `Services`, `Catalog`, `Auth & Env`, `Live Logs`), keyboard shortcuts (`1–5`, `/`, `T`, `R`), DuckDB SQL (`delta_scan` / `iceberg_scan`) copy helpers, searchable environment inspector, and recessed dark terminal log explorer.
- Interactive console API endpoints: `POST /api/v1/probe/{service}` (live HTTP health check with latency & secret-scrubbed response preview) and `POST /api/v1/auth/mint` (synthetic local OAuth 2.0 token playground).
- Enriched `GET /api/v1/status` payload with `bind`, `console_port`, `env_vars`, `env_exports`, and non-secret `auth_principals`.

### Fixed
- Eliminated log-stream text clipping with wrap-on default, fixed Quick Commands ellipsis truncation, aligned single-line headers/principal IDs, and balanced Overview catalog/commands cards.

## [0.1.0] - 2026-12-29

### Added
- Cargo workspace (`localhouse-core`, `localhouse-console`, `localhouse-cli`) targeting MSRV `1.95.0` under MIT license.
- Typed `localhouse.toml` parser, validator, preset generator (`full`, `ingest`, `sql`, `ci`), and shared `.localhouse/data/{delta,iceberg,vector,logs}` directory layout.
- Shared local synthetic OAuth 2.0 server (`/oidc/v1/token`, `/.well-known/openid-configuration`, `/api/2.1/unity-catalog/catalogs`) using dev-only non-JWT placeholders.
- TCP port conflict detector reporting all conflicting bindings before spawn.
- Process-group child supervisor with HTTP readiness polling, fail-fast early-exit reporting, failure rollback, bounded secret-scrubbed ring-buffer logs, and graceful `SIGTERM` -> bounded wait -> `SIGKILL` shutdown.
- SHA-256-verified installer implementing the `https://get.localhouse.dev/json` manifest contract with HTTPS enforcement (loopback HTTP allowed for offline tests) and safe tar extraction rejecting traversal and links.
- Secret scrubber stripping Bearer/Basic auth headers, JWTs, `dapi`/`dose` tokens, AWS keys, signed URL query parameters, and Databricks workspace hosts from logs and diagnostics.
- Embedded zero-CDN Axum status console (`127.0.0.1:8090`) with Swiss-paper light / obsidian dark mode toggle, `/api/v1/status`, dual JSON/SSE `/api/v1/logs`, `/healthz`, `/readyz`, shared Delta/Iceberg catalog discovery, and copyable CLI snippets.
- `localhouse` CLI subcommands: `init`, `up` (foreground & `--detach`), `down`, `status`, `doctor`, `install`, `exec`, and `ci-action` with documented exit codes (`0`/`1`/`2`/`3`).
- Offline `proptest` fuzzing (config parser, shell quoting, log scrubber) and end-to-end integration tests verifying zero orphan processes after `down` and rollback on startup failure.
- GitHub Actions workflows: Linux CI (fmt, clippy, test, doc, package, MSRV `1.95.0`, `cargo-deny`, secret leak scan), advisory macOS CI, Linux release workflow, and manual advisory macOS release workflow.

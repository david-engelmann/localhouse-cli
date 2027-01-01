# Launch Report — `localhouse-cli` `0.1.0`

**Repository:** `https://github.com/david-engelmann/localhouse-cli`
**Release:** `https://github.com/david-engelmann/localhouse-cli/releases/tag/v0.1.0` (annotated tag `v0.1.0` at `b8027ae`)
**Version:** `0.1.0` (MIT, MSRV `1.95.0`, Edition `2021`)
**Status:** Published & live on `crates.io` and GitHub Releases (`100%` green CI & Release)

## Published Crates (`crates.io` + OIDC Trusted Publishing)

All 3 workspace crates are published at `0.1.0` (verified HTTP `200`) and configured for GitHub Actions OIDC Trusted Publishing (`david-engelmann/localhouse-cli`, workflow `release.yml`, environment `crates-io`):

- `https://crates.io/crates/localhouse-core/0.1.0` (`docs.rs/localhouse-core`)
- `https://crates.io/crates/localhouse-console/0.1.0` (`docs.rs/localhouse-console`)
- `https://crates.io/crates/localhouse-cli/0.1.0` (`docs.rs/localhouse-cli`, includes `[package.metadata.binstall]`)

## GitHub Release Assets (`v0.1.0`)

| Asset | Size (bytes) |
|---|---:|
| `localhouse-v0.1.0-x86_64-unknown-linux-gnu.tar.gz` | `4,103,269` |
| `localhouse-v0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256` | `121` |
| `localhouse-v0.1.0-aarch64-apple-darwin.tar.gz` | `3,713,198` |
| `localhouse-v0.1.0-aarch64-apple-darwin.tar.gz.sha256` | `117` |
| `localhouse-v0.1.0-x86_64-apple-darwin.tar.gz` | `3,870,338` |
| `localhouse-v0.1.0-x86_64-apple-darwin.tar.gz.sha256` | `116` |

## Delivered Surface & Polish

- `crates/localhouse-core` — Typed `localhouse.toml` loader/validator with presets (`full`, `ingest`, `sql`, `ci`), shared `.localhouse/data/{delta,iceberg,vector,logs}` layout, local synthetic OAuth 2.0 server, TCP port conflict detector, bounded secret-scrubbed ring-buffer logs, process-group child supervisor with HTTP readiness polling and rollback, bounded graceful shutdown, SHA-256-verified `get.localhouse.dev/json` installer, `doctor` diagnostics, Delta/Iceberg catalog discovery, and GitHub Actions workflow generator.
- `crates/localhouse-console` — Embedded zero-CDN Axum status console (`127.0.0.1:8090`) with Swiss-paper light / obsidian dark toggle, `/`, `/api/v1/status`, dual JSON/SSE `/api/v1/logs`, `/healthz`, `/readyz`, copyable CLI snippets, and bounded SSE/keep-alive shutdown.
- `crates/localhouse-cli` — `localhouse` binary implementing `init`, `up` (foreground & `--detach` via hidden `__supervise`), `down`, `status`, `doctor`, `install`, `exec`, and `ci-action` with documented exit codes (`0`/`1`/`2`/`3`).
- `examples/localhouse.toml` — Validated full-preset reference configuration.
- `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `SECURITY.md`, `COMPATIBILITY.md`, `deny.toml` (zero unused-license warnings), `crates.io`/`docs.rs` badges, `cargo-binstall` metadata, `"Not affiliated with or endorsed by Databricks."` disclaimer, and `localhouse.dev` cross-links.

## Live Browser Console Verification

- Verified `http://127.0.0.1:18090/` in headless browser automation against a live detached 2-service stack with a sample Delta table (`main.telemetry.events`):
  - Zero console errors, zero failed network requests, zero external CDN requests.
  - KPIs (`2/2` services, `1` catalog table, live uptime), Services & Port Map, Shared Local Catalog, SDK & CLI Snippets, live SSE log stream (`logs: live`), and Light/Dark theme toggle all passed.
  - Caught and fixed two visual polish issues in `console.html`: widened the log-stream origin column (`68px` -> `96px`) to eliminate `orchestrator` text overlap and fixed `1 file` singular/plural labeling.
  - Temporary stack torn down cleanly with zero orphan processes.

## Verification & Workflow Runs

- **Local (`b8027ae`):** `cargo fmt --all -- --check`, `cargo clippy --offline --workspace --all-targets -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --offline --workspace --no-deps`, `cargo test --offline --workspace` (`37` passed, `0` failed: `27` core, `3` console, `7` CLI integration), `cargo deny --offline check` (`advisories ok, bans ok, licenses ok, sources ok`, zero ignores, zero unused-license warnings), and `actionlint .github/workflows/*.yml` all passed.
- **GitHub Actions CI (`b8027ae`, run `53166226240`):** `success`
  - `Build, Lint, Test & Docs (ubuntu-latest)` (incl. `cargo package --workspace --allow-dirty`) — `success` (`42s`)
  - `MSRV Check (1.95.0)` — `success` (`27s`)
  - `Supply Chain (cargo-deny)` — `success` (`18s`)
  - `Secret Leak Scan` — `success` (`5s`)
- **Linux Release (`v0.1.0`, run `53167341640`):** `success`
  - `Build localhouse (x86_64-unknown-linux-gnu)` — `success` (`1m31s`)
  - `Publish Workspace Crates to crates.io` — `success` (`19s`, idempotently verified all 3 crates already published)
  - `Create GitHub Release (Linux)` — `success` (`10s`)
- **Advisory macOS Release (`v0.1.0`, run `53167433962`):** `success`
  - `Build & Attach (x86_64-apple-darwin)` — `success` (`2m24s`)
  - `Build & Attach (aarch64-apple-darwin)` — `success` (`2m3s`)

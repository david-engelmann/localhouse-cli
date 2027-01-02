# Launch Report — `localhouse-cli` `0.1.1`

**Repository:** `https://github.com/david-engelmann/localhouse-cli`
**Latest Release:** `https://github.com/david-engelmann/localhouse-cli/releases/tag/v0.1.1` (annotated tag `v0.1.1` at `f6119c3`)
**Prior Release:** `https://github.com/david-engelmann/localhouse-cli/releases/tag/v0.1.0` (at `b8027ae`)
**Version:** `0.1.1` (MIT, MSRV `1.95.0`, Edition `2021`)
**Status:** Published & live on `crates.io` (via OIDC Trusted Publishing) and GitHub Releases (`100%` green CI & Release)

## Published Crates (`crates.io` + OIDC Trusted Publishing)

All 3 workspace crates are published at `0.1.1` (verified HTTP `200`, published automatically via GitHub Actions OIDC Trusted Publishing — `david-engelmann/localhouse-cli`, workflow `release.yml`, environment `crates-io`):

- `https://crates.io/crates/localhouse-core/0.1.1` (`docs.rs/localhouse-core`)
- `https://crates.io/crates/localhouse-console/0.1.1` (`docs.rs/localhouse-console`)
- `https://crates.io/crates/localhouse-cli/0.1.1` (`docs.rs/localhouse-cli`, includes `[package.metadata.binstall]`)

## GitHub Release Assets (`v0.1.1`)

| Asset | Size (bytes) |
|---|---:|
| `localhouse-v0.1.1-x86_64-unknown-linux-gnu.tar.gz` | `4,181,664` |
| `localhouse-v0.1.1-x86_64-unknown-linux-gnu.tar.gz.sha256` | `121` |
| `localhouse-v0.1.1-aarch64-apple-darwin.tar.gz` | `3,788,624` |
| `localhouse-v0.1.1-aarch64-apple-darwin.tar.gz.sha256` | `117` |
| `localhouse-v0.1.1-x86_64-apple-darwin.tar.gz` | `3,946,696` |
| `localhouse-v0.1.1-x86_64-apple-darwin.tar.gz.sha256` | `116` |

## What Shipped in `0.1.1`

- **Redesigned Zero-CDN Web Console (`console.html`):** Fixed 244px sidebar, sticky frosted topbar, Atelier Paper light & Obsidian Studio dark themes, 5 interactive views (`Overview`, `Services`, `Catalog`, `Auth & Env`, `Live Logs`), keyboard shortcuts (`1–5`, `/`, `T`, `R`), toast notifications, live pulse status indicators, DuckDB `delta_scan` / `iceberg_scan` SQL copy actions, searchable environment inspector, and recessed dark terminal log explorer with wrap-on default, service filter pills, stream selector, pause, download, and clear.
- **Interactive Console Backend (`localhouse-console`):**
  - `POST /api/v1/probe/{service}` — live HTTP health check returning latency, status code, and secret-scrubbed response preview.
  - `POST /api/v1/auth/mint` — synthetic dev-only OAuth 2.0 token playground against local `/oidc/v1/token`.
  - Enriched `GET /api/v1/status` with `bind`, `console_port`, `env_vars`, `env_exports`, and non-secret `auth_principals`.

## Live Browser Verification (`1440x900`)

- Verified `http://127.0.0.1:18090/` against a live detached stack with `zerobus`, `sqlhouse`, local OAuth, Delta `main.telemetry.events`, and Iceberg `main.analytics.orders`:
  - `0` JavaScript console errors, `0` failed requests, `0` external CDN requests (`29` same-origin requests).
  - Live `Probe` (`zerobus`, `HTTP 200 · 1.5 ms`), live `Mint Synthetic Token` (`HTTP 200 · 1.3 ms`), Catalog Delta/Iceberg bars & DuckDB SQL copy, Live Logs SSE stream with `[REDACTED_DAPI_TOKEN]` scrubbing & search filter, and Light/Dark themes all passed.
  - Applied final visual micro-polish (Quick Commands ellipsis with hover tooltip, Catalog footer card balance, single-line headers/client IDs, wrap-on default for Live Logs).
  - Temporary stack torn down cleanly with zero orphan processes.

## Verification & Workflow Runs

- **Local (`f6119c3`):** `cargo fmt --all -- --check`, `cargo clippy --offline --workspace --all-targets -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --offline --workspace --no-deps`, `cargo test --offline --workspace` (`38` passed, `0` failed: `27` core, `4` console, `7` CLI integration), `cargo deny --offline check` (`advisories ok, bans ok, licenses ok, sources ok`, zero ignores, zero unused-license warnings), and `actionlint .github/workflows/*.yml` all passed.
- **GitHub Actions CI (`f6119c3`, run `53217652376`):** `success`
  - `Build, Lint, Test & Docs (ubuntu-latest)` (incl. `cargo package --workspace --allow-dirty`) — `success` (`42s`)
  - `MSRV Check (1.95.0)` — `success` (`24s`)
  - `Supply Chain (cargo-deny)` — `success` (`23s`)
  - `Secret Leak Scan` — `success` (`4s`)
- **Linux Release & OIDC crates.io Publish (`v0.1.1`, run `53233170036`):** `success`
  - `Build localhouse (x86_64-unknown-linux-gnu)` — `success` (`1m26s`)
  - `Publish Workspace Crates to crates.io` — `success` (`1m0s`, zero-token OIDC Trusted Publishing)
  - `Create GitHub Release (Linux)` — `success` (`14s`)
- **Advisory macOS Release (`v0.1.1`, run `53233254493`):** `success`
  - `Build & Attach (x86_64-apple-darwin)` — `success` (`1m20s`)
  - `Build & Attach (aarch64-apple-darwin)` — `success` (`2m43s`)

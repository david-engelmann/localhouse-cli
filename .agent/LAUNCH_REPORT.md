# Launch Report — `localhouse-cli` `0.1.0`

**Repository:** `https://github.com/david-engelmann/localhouse-cli`
**Version:** `0.1.0` (MIT, MSRV `1.95.0`, Edition `2021`)
**Status:** Launch-ready on `main` (not yet published to crates.io, no release tag pushed)

## Delivered Surface

- **Workspace crates:**
  - `crates/localhouse-core` — Typed `localhouse.toml` loader/validator with presets (`full`, `ingest`, `sql`, `ci`), shared `.localhouse/data/{delta,iceberg,vector,logs}` layout, local synthetic OAuth 2.0 server (`/oidc/v1/token`, OpenID discovery, UC catalogs stub), TCP port conflict detector, bounded secret-scrubbed ring-buffer logs, process-group child supervisor with HTTP readiness polling and rollback, graceful `SIGTERM` -> bounded wait -> `SIGKILL` shutdown, SHA-256-verified `get.localhouse.dev/json` installer (rejects plaintext remote URLs, mismatched digests, traversal, symlinks/hardlinks), `doctor` diagnostics, Delta/Iceberg catalog discovery, and GitHub Actions workflow generator.
  - `crates/localhouse-console` — Embedded zero-CDN Axum status console (`127.0.0.1:8090`) with Swiss-paper light / obsidian dark mode toggle, `/`, `/api/v1/status`, dual JSON/SSE `/api/v1/logs`, `/healthz`, `/readyz`, and copyable CLI snippets. Bounded server shutdown prevents lingering SSE/keep-alive connections from hanging `down` or `Ctrl+C`.
  - `crates/localhouse-cli` — `localhouse` binary implementing `init`, `up` (foreground & `--detach` via hidden `__supervise`), `down`, `status`, `doctor`, `install`, `exec`, and `ci-action` with documented exit codes (`0`/`1`/`2`/`3`).
- **Docs & metadata:** `README.md` (with `"Not affiliated with or endorsed by Databricks."` and `localhouse.dev` cross-links), `CHANGELOG.md`, `CONTRIBUTING.md`, `SECURITY.md`, `COMPATIBILITY.md`, `deny.toml`, and complete crates.io metadata across all 3 crates.
- **CI/CD workflows:** `ci.yml` (`ubuntu-latest`: fmt, clippy, test, doc, package, MSRV `1.95.0`, `cargo-deny`, secret leak scan), `macos-advisory.yml` (`schedule` + `workflow_dispatch`), `release.yml` (Linux + GH Release on `v*` tags), `release-macos.yml` (`workflow_dispatch`).

## Safety & Hygiene

- Zero `unwrap()` / `expect()` outside test modules in `localhouse-core` and `localhouse-console`.
- All exported tokens and seeded principals are clearly labeled synthetic dev-only placeholders (`localhouse-dev-only-*`).
- Log scrubber strips Bearer/Basic headers, JWTs, vendor token prefixes, cloud access/secret keys, signed URL query params, and workspace hosts before buffering or broadcasting; idempotence verified via `proptest`.
- `Secret Leak Scan` passed across all tracked files with zero findings.

## Local Verification (`cc5675b`)

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | Pass |
| `cargo clippy --offline --workspace --all-targets -- -D warnings` | Pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --offline --workspace --no-deps` | Pass |
| `cargo test --offline --workspace` | Pass (`36` passed, `0` failed: `27` core incl. `proptest`, `3` console incl. open-SSE shutdown, `6` CLI integration incl. `up`/`status`/`exec`/`down` zero-orphan check, failure rollback, `install` SHA-256 verification, `--only` subset, exit codes/`exec` propagation) |
| `cargo deny --offline check` | Pass (`advisories ok, bans ok, licenses ok, sources ok`, zero ignores) |
| `cargo package --offline --workspace --allow-dirty --no-verify` | Pass (all 3 crates packaged; full verify runs in CI) |
| `actionlint .github/workflows/*.yml` + generated `ci-action` output | Pass |

## GitHub Actions CI (`cc5675be248979284f85d17d8e523f6e46a917fa`)

- **Run ID:** `53164307385` — `success`
  - `Build, Lint, Test & Docs (ubuntu-latest)` — `success` (`34s`, incl. `cargo package --workspace --allow-dirty`)
  - `MSRV Check (1.95.0)` — `success` (`17s`)
  - `Supply Chain (cargo-deny)` — `success` (`24s`)
  - `Secret Leak Scan` — `success` (`5s`)

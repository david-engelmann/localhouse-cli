# PROMPT.md — localhouse-cli: launch-ready 0.1.0

You own `/Users/david/personal/databricks-explorer/localhouse-cli` (`https://github.com/david-engelmann/localhouse-cli`).

## Goal
Build and ship a clean, launch-ready **`0.1.0`** of `localhouse-cli` (`localhouse` binary) — the single-command orchestrator for the `localhouse.dev` suite. A developer should be able to run `localhouse init && localhouse up` and get a unified local lakehouse control plane, health/readiness supervision, shared `.localhouse/data` storage, shared local env exports (`localhouse exec -- ...`), and a crisp embedded status console — 100% offline.

## Environment
- macOS with Rustup: **always start cargo/rustc shell commands with `export PATH="$HOME/.cargo/bin:$PATH"`** (Homebrew rustc is broken).
- Prefix `gh` commands with `export PATH="/opt/homebrew/bin:$PATH"`.
- This repo is **100% offline** — do NOT touch live Databricks or spend any credits.
- Read `AGENTS.md`, `SPEC.md`, and `.agent/rules/00-architecture.md` first.
- Do NOT publish to crates.io yet (prepare complete crates.io metadata so `cargo package --workspace --allow-dirty` passes). Commit cleanly and push to `origin main` with green GitHub Actions CI.

## Milestones (execute autonomously in order)
1. **Scaffold Cargo workspace (`0.1.0`, MSRV `1.95.0`, MIT):**
   - `crates/localhouse-core`, `crates/localhouse-console`, `crates/localhouse-cli`.
   - Complete Cargo metadata (`description`, `readme`, `keywords`, `categories`, `rust-version`, `license`, `repository`, `homepage = "https://localhouse.dev/"`).
   - Add `deny.toml` covering licenses, advisories, bans, sources.
2. **Core Orchestrator (`localhouse-core`):**
   - Typed `localhouse.toml` parser/validator (`toml` + `serde` + `thiserror`), port conflict detector, state file (`.localhouse/state.json`), PID/process supervisor with bounded ring-buffer logs, HTTP readiness polling, graceful shutdown (SIGTERM -> timeout -> SIGKILL), synthetic local env exporter (clearly marked dev-only, never looks like a real cloud secret), and `get.localhouse.dev/json` manifest resolver (with offline test fixture).
   - Secret scrubber helper stripping Bearer tokens, JWTs, `dapi`/`dose` tokens, AWS keys, signed URLs, and workspace hosts from logs/diagnostics.
   - `proptest` fuzzing for `localhouse.toml` parser, CLI/env injection, and log scrubber.
3. **Embedded Console (`localhouse-console`):**
   - Axum server binding `127.0.0.1:8090` by default with `/`, `/api/v1/status`, `/api/v1/logs`, `/healthz`, `/readyz`.
   - Crisp Swiss-paper/obsidian architectural HTML/JS status UI (zero external CDN requests) showing live services, ports, PIDs, copyable `localhouse exec` snippets, and ring-buffer log viewer.
4. **CLI (`localhouse-cli`) & Integration Tests:**
   - Implement `init`, `up`, `down`, `status`, `doctor`, `install`, `exec`, `ci-action` with accurate `--help`, actionable errors, and documented exit codes (`0`/`1`/`2`/`3`).
   - End-to-end offline tests spawning mock HTTP child processes: verify `up` -> readiness -> `/api/v1/status` -> `exec` env injection -> `down` leaves zero orphan processes!
5. **Polish, CI & Verification:**
   - Add `.github/workflows/ci.yml` (`ubuntu-latest`: fmt, clippy, test, doc, MSRV, cargo-deny, secret leak test), `macos-advisory.yml` (`schedule` + `workflow_dispatch`), `release.yml` (Linux + GH Release), `release-macos.yml` (`workflow_dispatch`). Lint with `actionlint`.
   - Write `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `SECURITY.md`, `COMPATIBILITY.md` (document `"Not affiliated with or endorsed by Databricks."` and `Part of localhouse.dev` cross-links).
   - Prove clean `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo doc --workspace --no-deps`, `cargo deny check`, `cargo package --workspace --allow-dirty`.
   - Commit & push to `origin main`, wait for GitHub Actions CI to finish 100% green, and write a concise summary in `.agent/LAUNCH_REPORT.md`.

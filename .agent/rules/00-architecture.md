---
trigger: always_on
---
# Architecture Rules for localhouse-cli

- Build production-grade, single-binary Rust infrastructure (bounded channels, graceful shutdown with SIGINT/SIGTERM handling, structured `tracing` logs, zero shell-out fragility).
- Avoid `unwrap()` / `expect()` in library crates outside tests. Return typed errors via `thiserror`.
- Keep all default tests 100% offline with zero cloud credentials required.
- Secret safety: never print, write, or commit tokens, secrets, JWTs, signed URLs, or credentials in chat, files, logs, or fixtures. Enforce a scrubber/leak check in CI.
- CI hygiene: isolate `macos-latest` CI and release builds into `.github/workflows/macos-advisory.yml` and `.github/workflows/release-macos.yml` (`schedule` + `workflow_dispatch` only) so hosted macOS runner cancellations never turn `main` red or block Linux/crates.io releases.
- Never include Databricks logos. Always include `"Not affiliated with or endorsed by Databricks."` in `README.md`.

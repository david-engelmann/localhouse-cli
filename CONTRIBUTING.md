# Contributing to `localhouse-cli`

Thank you for contributing to `localhouse-cli`!

## Development Prerequisites
- Rust `1.95.0` or newer (stable via `rustup`).
- Optional: `cargo-deny` (`cargo install cargo-deny`) and `actionlint` for CI workflow checks.

## Offline Verification Checklist

All default tests run 100% offline with zero cloud credentials required:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
cargo deny check
cargo package --workspace --allow-dirty
```

## Architecture & Safety Conventions
- Avoid `unwrap()` / `expect()` in library crates outside `#[cfg(test)]`; return typed errors via `thiserror`.
- Use bounded channels/buffers and graceful `SIGTERM` -> bounded wait -> `SIGKILL` shutdown so child processes never leak as orphans.
- Never commit tokens, JWTs, `dapi`/`dose` strings, AWS keys, signed URLs, or live Databricks workspace hosts. Test fixtures must synthesize placeholder shapes at runtime or use clearly non-secret dev-only strings.
- Keep `macos-latest` workflows isolated in `.github/workflows/macos-advisory.yml` and `.github/workflows/release-macos.yml` (`schedule` + `workflow_dispatch` only).
- Do not include Databricks logos. Retain the disclaimer `"Not affiliated with or endorsed by Databricks."` in `README.md`.

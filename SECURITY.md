# Security Policy

## Reporting a Vulnerability

Please do not open a public GitHub issue for security vulnerabilities. Report suspected vulnerabilities privately via GitHub Security Advisories on [`david-engelmann/localhouse-cli`](https://github.com/david-engelmann/localhouse-cli/security/advisories).

## Built-In Security Boundaries

- **Offline-by-default loopback binding:** Orchestrator, local OAuth stub, and embedded console bind to `127.0.0.1` by default.
- **Synthetic local identity only:** `localhouse init` seeds clearly labeled dev-only local principals (`sp-localhouse-dev`, `localhouse-dev-only-not-a-secret`) and exports `localhouse-dev-only-synthetic-token`. These values are strictly local placeholders and must never be used in production or sent to cloud services.
- **Log and diagnostic scrubbing:** `localhouse_core::scrub::scrub_secrets` strips `Bearer`/`Basic` auth headers, JWTs, Databricks `dapi`/`dose` tokens, AWS access/secret keys, signed URL query parameters, and Databricks workspace hosts before entries enter the console ring buffer, SSE stream, or error output.
- **Artifact integrity:** `localhouse install` enforces HTTPS for remote URLs (loopback HTTP allowed only for offline tests), verifies SHA-256 digests before unpacking, caps artifact size at 256 MiB, and rejects tar entries containing path traversal (`..`), absolute paths, symlinks, or hardlinks.
- **Safe process control & shell exports:** `localhouse exec` executes commands directly without invoking a shell; `.localhouse/env` is written atomically with `0600` permissions on Unix and single-quote escaping; `down` refuses to signal PID `<= 1` or itself.
- **CI secret scanning:** `.github/workflows/ci.yml` scans tracked files for secret-shaped patterns on every push and pull request.

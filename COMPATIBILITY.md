# Compatibility Matrix — `localhouse-cli` `v0.1.0`

> Not affiliated with or endorsed by Databricks.

## Managed Daemons & Companion CLI Tools

| Tool | Role | Default Port(s) | Binary | Notes |
|---|---|---:|---|---|
| `zerobus` | Managed daemon | HTTP `8080`, gRPC `50051` | `zerobusd` | Passes `ZEROBUS_BIND_HTTP`, `ZEROBUS_BIND_GRPC`, `ZEROBUS_STORAGE_ROOT=<data_dir>/delta`. |
| `opensharing` | Managed daemon | HTTP `8082` | `opensharing` | Passes `OPENSHARING_BIND`, `OPENSHARING_STORAGE_ROOT=<data_dir>/iceberg`. |
| `sqlhouse` | Managed daemon | HTTP `8084` | `sqlhoused` | Passes `SQLHOUSE_BIND`, `SQLHOUSE_DATA_DIR=<data_dir>/delta`. |
| `vectorhouse` | Managed daemon | HTTP `8086` | `vectorhoused` | Passes `VECTORHOUSE_BIND`, `VECTORHOUSE_DATA_DIR=<data_dir>/vector`. |
| `pipesql` | Companion CLI | — | `pipesql` | Verified by `localhouse doctor`; installable via manifest. |
| `icegauge` | Companion CLI | — | `icegauge` | Verified by `localhouse doctor`; installable via manifest. |
| `lakewatch-local` | Companion CLI | — | `lakewatch-local` | Verified by `localhouse doctor`; installable via manifest. |
| `lakeflow-local` | Companion CLI | — | `lakeflow-local` | Verified by `localhouse doctor`; installable via manifest. |
| `auth` (built-in) | Local OAuth stub | HTTP `8081` | embedded | Synthetic dev-only `/oidc/v1/token`, OpenID discovery, and UC catalogs stub. |
| `console` (built-in) | Web console | HTTP `8090` | embedded | Zero-CDN UI, `/api/v1/status`, `/api/v1/logs` (JSON + SSE), `/healthz`, `/readyz`. |

## Platform Support

| Platform | Status | CI Coverage |
|---|---|---|
| Linux (`x86_64-unknown-linux-gnu`) | Primary / Verified | Required `ci.yml` + `release.yml` |
| macOS (`aarch64-apple-darwin`, `x86_64-apple-darwin`) | Supported | Advisory `macos-advisory.yml` + manual `release-macos.yml` |
| Windows | Experimental / Not primary in `v0.1.0` | Unix process-group `SIGTERM`/`SIGKILL` paths are `#[cfg(unix)]` |

## Rust Toolchain
- **MSRV:** `1.95.0` (verified in CI via `dtolnay/rust-toolchain@1.95.0`).
- **Edition:** `2021`.

## Out of Scope (`v0.1.0`)
- Multi-host clustering or high-availability failover.
- Kubernetes Helm charts or cloud deployment tooling.
- Automatic live Databricks credential forwarding.

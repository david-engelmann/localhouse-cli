//! Embedded offline-first Axum status console for `localhouse`.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use localhouse_core::auth::{build_local_env, format_env_exports};
use localhouse_core::catalog::{discover_catalog, CatalogEntry};
use localhouse_core::config::LocalhouseConfig;
use localhouse_core::error::{LocalhouseError, Result};
use localhouse_core::logs::{LogBuffer, LogEntry, LogStream};
use localhouse_core::ports::parse_bind_ip;
use localhouse_core::scrub::scrub_secrets;
use localhouse_core::state::{dir_usage, DirUsage, ServiceState};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

const CONSOLE_HTML: &str = include_str!("console.html");
const MAX_PROBE_PREVIEW_CHARS: usize = 300;

/// Shared runtime state backing the embedded console routes.
#[derive(Clone)]
pub struct ConsoleState {
    pub started_at: Instant,
    pub config: Arc<LocalhouseConfig>,
    pub workspace_dir: PathBuf,
    pub data_dir: PathBuf,
    pub services: Arc<RwLock<BTreeMap<String, ServiceState>>>,
    pub logs: LogBuffer,
    pub auth_url: Option<String>,
    pub ready: Arc<AtomicBool>,
}

/// Running embedded console HTTP server handle.
pub struct ConsoleHandle {
    pub url: String,
    pub addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl ConsoleHandle {
    /// Gracefully stops the embedded console server, aborting lingering SSE/keep-alive
    /// connections after a bounded wait so shutdown never hangs.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if tokio::time::timeout(Duration::from_millis(500), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = self.task.await;
        }
    }
}

/// Copyable shell command displayed in the console UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandSnippet {
    pub label: String,
    pub command: String,
}

/// Non-secret summary of a seeded local synthetic service principal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrincipalSummary {
    pub client_id: String,
    pub role: String,
    pub comment: String,
}

/// JSON payload returned by `GET /api/v1/status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusPayload {
    pub version: String,
    pub uptime_secs: u64,
    pub ready: bool,
    pub bind: String,
    pub console_port: u16,
    pub workspace_dir: String,
    pub data_dir: String,
    pub data_dir_usage: DirUsage,
    pub catalog: String,
    pub auth_url: Option<String>,
    pub auth_principals: Vec<PrincipalSummary>,
    pub services: BTreeMap<String, ServiceState>,
    pub tables: Vec<CatalogEntry>,
    pub snippets: Vec<CommandSnippet>,
    pub env_vars: BTreeMap<String, String>,
    pub env_exports: String,
}

/// JSON payload returned by `GET /api/v1/logs` (non-streaming mode).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogsPayload {
    pub count: usize,
    pub buffer_capacity: usize,
    pub entries: Vec<LogEntry>,
}

/// Result of an interactive live health probe via `POST /api/v1/probe/{service}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResponse {
    pub service: String,
    pub health_url: String,
    pub ok: bool,
    pub status_code: Option<u16>,
    pub latency_ms: f64,
    pub body_preview: String,
    pub error: Option<String>,
}

/// Request body for `POST /api/v1/auth/mint`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintAuthRequest {
    pub client_id: String,
}

/// Result of minting a synthetic dev-only token via `POST /api/v1/auth/mint`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MintAuthResponse {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub latency_ms: f64,
    pub endpoint: String,
    pub body: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct LogsQuery {
    limit: Option<usize>,
    service: Option<String>,
    stream: Option<u8>,
}

/// Builds the Axum router serving the console UI and JSON/SSE APIs.
pub fn build_router(state: ConsoleState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/v1/status", get(status))
        .route("/api/v1/logs", get(logs_endpoint))
        .route("/api/v1/probe/{service}", post(probe_service))
        .route("/api/v1/auth/mint", post(mint_auth_token))
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .with_state(state)
}

/// Binds and serves the embedded console on `config.workspace.bind:console_port`.
pub async fn start_console_server(state: ConsoleState) -> Result<ConsoleHandle> {
    let ip = parse_bind_ip(&state.config.workspace.bind)?;
    let addr = SocketAddr::new(ip, state.config.workspace.console_port);
    let listener = TcpListener::bind(addr)
        .await
        .map_err(LocalhouseError::IoGeneric)?;
    let bound_addr = listener.local_addr()?;
    let url = format!("http://{bound_addr}");
    let router = build_router(state);
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let task = tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        });
        if let Err(err) = server.await {
            tracing::warn!("localhouse console exited with error: {err}");
        }
    });

    Ok(ConsoleHandle {
        url,
        addr: bound_addr,
        shutdown_tx: Some(shutdown_tx),
        task,
    })
}

async fn index() -> Html<&'static str> {
    Html(CONSOLE_HTML)
}

async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" })))
}

async fn readyz(State(state): State<ConsoleState>) -> impl IntoResponse {
    if state.ready.load(Ordering::Acquire) {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "status": "ready" })),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "status": "starting" })),
        )
    }
}

async fn status(State(state): State<ConsoleState>) -> impl IntoResponse {
    let services = state
        .services
        .read()
        .map_or_else(|_| BTreeMap::new(), |guard| guard.clone());
    let tables = discover_catalog(&state.data_dir);
    let usage = dir_usage(&state.data_dir);
    let layout = state.config.resolve_layout(&state.workspace_dir);
    let env_vars = build_local_env(&state.config, &layout);
    let env_exports = format_env_exports(&env_vars);
    let auth_principals = state
        .config
        .auth
        .principals
        .iter()
        .map(|p| PrincipalSummary {
            client_id: p.client_id.clone(),
            role: p.role.clone(),
            comment: p.comment.clone(),
        })
        .collect();

    let mut snippets = vec![
        CommandSnippet {
            label: "Run command with local env".to_string(),
            command: "localhouse exec -- env | grep -E 'LOCALHOUSE|DATABRICKS|ZEROBUS'".to_string(),
        },
        CommandSnippet {
            label: "Source shell env file".to_string(),
            command: format!("set -a; source {}; set +a", state.config.workspace.env_file),
        },
        CommandSnippet {
            label: "Inspect live status JSON".to_string(),
            command: "localhouse status --json".to_string(),
        },
    ];
    if let Some(auth_url) = &state.auth_url {
        let client_id = state
            .config
            .auth
            .principals
            .first()
            .map_or("sp-localhouse-dev", |p| p.client_id.as_str());
        snippets.push(CommandSnippet {
            label: "Mint synthetic local OAuth token".to_string(),
            command: format!(
                "curl -sf {auth_url}/oidc/v1/token -d grant_type=client_credentials -d client_id={client_id} -d client_secret=localhouse-dev-only-not-a-secret"
            ),
        });
    }

    Json(StatusPayload {
        version: env!("CARGO_PKG_VERSION").to_string(),
        uptime_secs: state.started_at.elapsed().as_secs(),
        ready: state.ready.load(Ordering::Acquire),
        bind: state.config.workspace.bind.clone(),
        console_port: state.config.workspace.console_port,
        workspace_dir: state.workspace_dir.display().to_string(),
        data_dir: state.data_dir.display().to_string(),
        data_dir_usage: usage,
        catalog: state.config.workspace.catalog.clone(),
        auth_url: state.auth_url.clone(),
        auth_principals,
        services,
        tables,
        snippets,
        env_vars,
        env_exports,
    })
}

async fn probe_service(
    State(state): State<ConsoleState>,
    Path(service_name): Path<String>,
) -> Response {
    let health_url = {
        let guard = state.services.read();
        match guard {
            Ok(map) => map.get(&service_name).map(|s| s.health_url.clone()),
            Err(_) => None,
        }
    };

    let Some(health_url) = health_url else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": format!("unknown service '{service_name}'")
            })),
        )
            .into_response();
    };

    let client = reqwest::Client::new();
    let started = Instant::now();
    let result = client
        .get(&health_url)
        .timeout(Duration::from_secs(2))
        .send()
        .await;
    let latency_ms = (started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;

    let payload = match result {
        Ok(resp) => {
            let code = resp.status();
            let ok = code.is_success();
            let raw_body = resp.text().await.unwrap_or_default();
            let scrubbed = scrub_secrets(&raw_body);
            let preview = truncate_chars(&scrubbed, MAX_PROBE_PREVIEW_CHARS);
            state.logs.push(
                "orchestrator",
                LogStream::Orchestrator,
                &format!(
                    "manual probe '{service_name}' -> HTTP {} ({latency_ms:.1} ms)",
                    code.as_u16()
                ),
            );
            ProbeResponse {
                service: service_name,
                health_url,
                ok,
                status_code: Some(code.as_u16()),
                latency_ms,
                body_preview: preview,
                error: None,
            }
        }
        Err(err) => {
            let err_msg = scrub_secrets(&err.to_string());
            state.logs.push(
                "orchestrator",
                LogStream::Orchestrator,
                &format!("manual probe '{service_name}' failed ({latency_ms:.1} ms): {err_msg}"),
            );
            ProbeResponse {
                service: service_name,
                health_url,
                ok: false,
                status_code: None,
                latency_ms,
                body_preview: String::new(),
                error: Some(err_msg),
            }
        }
    };

    (StatusCode::OK, Json(payload)).into_response()
}

async fn mint_auth_token(
    State(state): State<ConsoleState>,
    Json(req): Json<MintAuthRequest>,
) -> Response {
    let Some(auth_url) = state.auth_url.clone() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "local auth server is disabled in this workspace"
            })),
        )
            .into_response();
    };

    let Some(principal) = state
        .config
        .auth
        .principals
        .iter()
        .find(|p| p.client_id == req.client_id)
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": format!("unknown local principal '{}'", req.client_id)
            })),
        )
            .into_response();
    };

    let endpoint = format!("{auth_url}/oidc/v1/token");
    let client = reqwest::Client::new();
    let started = Instant::now();
    let res = client
        .post(&endpoint)
        .timeout(Duration::from_secs(2))
        .form(&[
            ("grant_type", "client_credentials"),
            ("client_id", principal.client_id.as_str()),
            ("client_secret", principal.client_secret.as_str()),
        ])
        .send()
        .await;
    let latency_ms = (started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;

    let payload = match res {
        Ok(resp) => {
            let code = resp.status();
            let ok = code.is_success();
            let text = resp.text().await.unwrap_or_default();
            let body = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_else(|_| {
                serde_json::json!({
                    "raw": truncate_chars(&scrub_secrets(&text), MAX_PROBE_PREVIEW_CHARS)
                })
            });
            MintAuthResponse {
                ok,
                status_code: Some(code.as_u16()),
                latency_ms,
                endpoint,
                body,
            }
        }
        Err(err) => MintAuthResponse {
            ok: false,
            status_code: None,
            latency_ms,
            endpoint,
            body: serde_json::json!({
                "error": scrub_secrets(&err.to_string())
            }),
        },
    };

    (StatusCode::OK, Json(payload)).into_response()
}

async fn logs_endpoint(
    State(state): State<ConsoleState>,
    headers: HeaderMap,
    Query(query): Query<LogsQuery>,
) -> Response {
    let wants_sse = query.stream == Some(1)
        || headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|accept| accept.contains("text/event-stream"));

    let limit = query.limit.unwrap_or(200).min(state.logs.capacity());
    let service_filter = query.service.clone();

    if wants_sse {
        let backlog = state.logs.recent(limit, service_filter.as_deref());
        let backlog_stream = tokio_stream::iter(backlog.into_iter().filter_map(to_sse_event));
        let live_rx = state.logs.subscribe();
        let live_stream = BroadcastStream::new(live_rx).filter_map(move |msg| {
            let entry = msg.ok()?;
            if let Some(svc) = service_filter.as_deref() {
                if entry.service != svc {
                    return None;
                }
            }
            to_sse_event(entry)
        });
        let combined = backlog_stream.chain(live_stream);
        Sse::new(combined)
            .keep_alive(
                KeepAlive::new()
                    .interval(Duration::from_secs(15))
                    .text("keepalive"),
            )
            .into_response()
    } else {
        let entries = state.logs.recent(limit, service_filter.as_deref());
        let payload = LogsPayload {
            count: entries.len(),
            buffer_capacity: state.logs.capacity(),
            entries,
        };
        Json(payload).into_response()
    }
}

fn to_sse_event(entry: LogEntry) -> Option<std::result::Result<Event, Infallible>> {
    let json = serde_json::to_string(&entry).ok()?;
    Some(Ok(Event::default().data(json)))
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_string()
    } else {
        let mut out: String = value.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use localhouse_core::auth::start_local_auth_server;
    use localhouse_core::config::{Preset, DEV_PRINCIPAL_ID};
    use localhouse_core::logs::LogStream;
    use localhouse_core::ports::pick_free_port;
    use localhouse_core::state::ServiceStatus;

    #[test]
    fn console_html_has_zero_external_cdn_assets() {
        let lower = CONSOLE_HTML.to_ascii_lowercase();
        for forbidden in [
            "fonts.googleapis.com",
            "cdn.jsdelivr.net",
            "unpkg.com",
            "cdnjs.cloudflare.com",
            "<script src=",
            "<link rel=\"stylesheet\"",
        ] {
            assert!(
                !lower.contains(forbidden),
                "unexpected external asset: {forbidden}"
            );
        }
        assert!(CONSOLE_HTML.contains("Not affiliated with or endorsed by Databricks."));
    }

    #[tokio::test]
    async fn console_serves_status_health_and_scrubbed_logs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
        cfg.workspace.console_port = pick_free_port("127.0.0.1").expect("free port");

        let logs = LogBuffer::new(32);
        let secret = format!("dapi{}", "0123456789abcdef");
        logs.push(
            "zerobus",
            LogStream::Stdout,
            &format!("boot ok token={secret}"),
        );

        let ready = Arc::new(AtomicBool::new(false));
        let state = ConsoleState {
            started_at: Instant::now(),
            config: Arc::new(cfg),
            workspace_dir: tmp.path().to_path_buf(),
            data_dir: tmp.path().join(".localhouse/data"),
            services: Arc::new(RwLock::new(BTreeMap::new())),
            logs,
            auth_url: Some("http://127.0.0.1:8081".to_string()),
            ready: ready.clone(),
        };

        let handle = start_console_server(state).await.expect("start console");
        let client = reqwest::Client::new();

        let html = client
            .get(&handle.url)
            .send()
            .await
            .expect("get /")
            .text()
            .await
            .expect("html text");
        assert!(html.contains("localhouse"));

        assert_eq!(
            client
                .get(format!("{}/healthz", handle.url))
                .send()
                .await
                .expect("healthz")
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            client
                .get(format!("{}/readyz", handle.url))
                .send()
                .await
                .expect("readyz before")
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        ready.store(true, Ordering::Release);
        assert_eq!(
            client
                .get(format!("{}/readyz", handle.url))
                .send()
                .await
                .expect("readyz after")
                .status(),
            StatusCode::OK
        );

        let status_json: StatusPayload = client
            .get(format!("{}/api/v1/status", handle.url))
            .send()
            .await
            .expect("status")
            .json()
            .await
            .expect("status json");
        assert!(status_json.ready);
        assert!(!status_json.snippets.is_empty());
        assert!(!status_json.env_vars.is_empty());
        assert!(!status_json.auth_principals.is_empty());
        assert!(status_json.env_exports.contains("DATABRICKS_TOKEN="));

        let logs_json: LogsPayload = client
            .get(format!("{}/api/v1/logs", handle.url))
            .send()
            .await
            .expect("logs")
            .json()
            .await
            .expect("logs json");
        assert_eq!(logs_json.count, 1);
        assert!(!logs_json.entries[0].line.contains(&secret));
        assert!(logs_json.entries[0].line.contains("[REDACTED_DAPI_TOKEN]"));

        // Verify SSE streaming emits scrubbed JSON events.
        let mut sse_resp = client
            .get(format!("{}/api/v1/logs?stream=1", handle.url))
            .send()
            .await
            .expect("sse logs");
        assert_eq!(sse_resp.status(), StatusCode::OK);
        let ct = sse_resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            ct.contains("text/event-stream"),
            "unexpected content-type: {ct}"
        );
        let chunk = sse_resp.chunk().await.expect("sse chunk").expect("bytes");
        let chunk_str = String::from_utf8_lossy(&chunk);
        assert!(chunk_str.contains("data:"));
        assert!(chunk_str.contains("[REDACTED_DAPI_TOKEN]"));
        assert!(!chunk_str.contains(&secret));
        drop(sse_resp);

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn console_shutdown_completes_with_open_sse_client() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
        cfg.workspace.console_port = pick_free_port("127.0.0.1").expect("free port");

        let logs = LogBuffer::new(16);
        logs.push("zerobus", LogStream::Stdout, "sse open test line");

        let state = ConsoleState {
            started_at: Instant::now(),
            config: Arc::new(cfg),
            workspace_dir: tmp.path().to_path_buf(),
            data_dir: tmp.path().join(".localhouse/data"),
            services: Arc::new(RwLock::new(BTreeMap::new())),
            logs,
            auth_url: None,
            ready: Arc::new(AtomicBool::new(true)),
        };

        let handle = start_console_server(state).await.expect("start console");
        let client = reqwest::Client::new();

        // Keep `sse_resp` intentionally open across shutdown.
        let mut sse_resp = client
            .get(format!("{}/api/v1/logs?stream=1", handle.url))
            .send()
            .await
            .expect("open sse stream");
        assert_eq!(sse_resp.status(), StatusCode::OK);
        let chunk = sse_resp.chunk().await.expect("first chunk").expect("bytes");
        assert!(String::from_utf8_lossy(&chunk).contains("sse open test line"));

        let shutdown_result = tokio::time::timeout(Duration::from_secs(3), handle.shutdown()).await;
        assert!(
            shutdown_result.is_ok(),
            "console shutdown hung with an open SSE client"
        );
        drop(sse_resp);
    }

    #[tokio::test]
    async fn console_probe_and_auth_mint_endpoints_work() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
        cfg.workspace.console_port = pick_free_port("127.0.0.1").expect("console port");
        cfg.auth.port = pick_free_port("127.0.0.1").expect("auth port");
        cfg.auth.issuer = format!("http://127.0.0.1:{}/oidc/v1", cfg.auth.port);

        let logs = LogBuffer::new(32);
        let auth_handle = start_local_auth_server(&cfg, logs.clone())
            .await
            .expect("start auth");

        // Spin up a tiny loopback target service for probing.
        let probe_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
        let probe_addr = probe_listener.local_addr().expect("addr");
        let fake_secret = format!("dapi{}", "0123456789abcdef");
        let fake_secret_clone = fake_secret.clone();
        let target_router = Router::new().route(
            "/healthz",
            get(move || {
                let s = fake_secret_clone.clone();
                async move { format!(r#"{{"status":"ok","note":"{s}"}}"#) }
            }),
        );
        let target_task = tokio::spawn(async move {
            let _ = axum::serve(probe_listener, target_router).await;
        });

        let mut services = BTreeMap::new();
        services.insert(
            "zerobus".to_string(),
            ServiceState {
                name: "zerobus".to_string(),
                binary: "zerobusd".to_string(),
                pid: Some(std::process::id()),
                pgid: None,
                port: probe_addr.port(),
                grpc_port: Some(50051),
                health_url: format!("http://{probe_addr}/healthz"),
                status: ServiceStatus::Ready,
                started_at: "2027-01-01T00:00:00.000Z".to_string(),
                last_error: None,
            },
        );

        let state = ConsoleState {
            started_at: Instant::now(),
            config: Arc::new(cfg),
            workspace_dir: tmp.path().to_path_buf(),
            data_dir: tmp.path().join(".localhouse/data"),
            services: Arc::new(RwLock::new(services)),
            logs,
            auth_url: Some(auth_handle.url.clone()),
            ready: Arc::new(AtomicBool::new(true)),
        };

        let handle = start_console_server(state).await.expect("start console");
        let client = reqwest::Client::new();

        // Unknown service -> 404
        assert_eq!(
            client
                .post(format!("{}/api/v1/probe/does-not-exist", handle.url))
                .send()
                .await
                .expect("probe 404")
                .status(),
            StatusCode::NOT_FOUND
        );

        // Live service probe -> 200 OK with scrubbed body preview
        let probe: ProbeResponse = client
            .post(format!("{}/api/v1/probe/zerobus", handle.url))
            .send()
            .await
            .expect("probe zerobus")
            .json()
            .await
            .expect("probe json");
        assert!(probe.ok);
        assert_eq!(probe.status_code, Some(200));
        assert!(probe.body_preview.contains("[REDACTED_DAPI_TOKEN]"));
        assert!(!probe.body_preview.contains(&fake_secret));

        // Synthetic local token mint -> 200 OK
        let mint: MintAuthResponse = client
            .post(format!("{}/api/v1/auth/mint", handle.url))
            .json(&MintAuthRequest {
                client_id: DEV_PRINCIPAL_ID.to_string(),
            })
            .send()
            .await
            .expect("mint token")
            .json()
            .await
            .expect("mint json");
        assert!(mint.ok);
        assert_eq!(mint.status_code, Some(200));
        assert!(mint.body["access_token"]
            .as_str()
            .expect("access_token")
            .starts_with("localhouse-dev-only-token-"));

        // Unknown principal -> 404
        assert_eq!(
            client
                .post(format!("{}/api/v1/auth/mint", handle.url))
                .json(&MintAuthRequest {
                    client_id: "unknown-sp".to_string(),
                })
                .send()
                .await
                .expect("mint unknown")
                .status(),
            StatusCode::NOT_FOUND
        );

        handle.shutdown().await;
        auth_handle.shutdown().await;
        target_task.abort();
    }
}

//! Embedded offline-first Axum status console for `localhouse`.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use localhouse_core::catalog::{discover_catalog, CatalogEntry};
use localhouse_core::config::LocalhouseConfig;
use localhouse_core::error::{LocalhouseError, Result};
use localhouse_core::logs::{LogBuffer, LogEntry};
use localhouse_core::ports::parse_bind_ip;
use localhouse_core::state::{dir_usage, DirUsage, ServiceState};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

const CONSOLE_HTML: &str = include_str!("console.html");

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

/// JSON payload returned by `GET /api/v1/status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusPayload {
    pub version: String,
    pub uptime_secs: u64,
    pub ready: bool,
    pub workspace_dir: String,
    pub data_dir: String,
    pub data_dir_usage: DirUsage,
    pub catalog: String,
    pub auth_url: Option<String>,
    pub services: BTreeMap<String, ServiceState>,
    pub tables: Vec<CatalogEntry>,
    pub snippets: Vec<CommandSnippet>,
}

/// JSON payload returned by `GET /api/v1/logs` (non-streaming mode).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogsPayload {
    pub count: usize,
    pub buffer_capacity: usize,
    pub entries: Vec<LogEntry>,
}

#[derive(Debug, Deserialize)]
struct LogsQuery {
    limit: Option<usize>,
    service: Option<String>,
    stream: Option<u8>,
}

/// Builds the Axum router serving `/`, `/api/v1/status`, `/api/v1/logs`, `/healthz`, `/readyz`.
pub fn build_router(state: ConsoleState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/v1/status", get(status))
        .route("/api/v1/logs", get(logs_endpoint))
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
        workspace_dir: state.workspace_dir.display().to_string(),
        data_dir: state.data_dir.display().to_string(),
        data_dir_usage: usage,
        catalog: state.config.workspace.catalog.clone(),
        auth_url: state.auth_url.clone(),
        services,
        tables,
        snippets,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use localhouse_core::config::Preset;
    use localhouse_core::logs::LogStream;
    use localhouse_core::ports::pick_free_port;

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
        assert!(html.contains("localhouse console"));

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
}

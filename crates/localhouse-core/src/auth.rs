//! Shared local OAuth 2.0 dev-only server and environment export helpers.

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::config::{
    AuthConfig, DataLayout, LocalhouseConfig, DEV_PRINCIPAL_ID, DEV_PRINCIPAL_SECRET,
};
use crate::error::{LocalhouseError, Result};
use crate::logs::{LogBuffer, LogStream};
use crate::ports::parse_bind_ip;
use crate::time::now_unix_secs;

/// Clearly synthetic dev-only placeholder token exported to local tooling.
///
/// Intentionally does not resemble a real JWT, `dapi`/`dose` token, or cloud key.
pub const SYNTHETIC_LOCAL_TOKEN: &str = "localhouse-dev-only-synthetic-token";

/// Handle to a running shared local OAuth 2.0 / Unity Catalog identity server.
pub struct LocalAuthHandle {
    pub url: String,
    pub addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl LocalAuthHandle {
    /// Gracefully stops the local auth server, aborting lingering keep-alive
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

#[derive(Clone)]
struct AuthState {
    config: Arc<AuthConfig>,
    catalog: String,
    base_url: String,
    logs: LogBuffer,
}

#[derive(Debug, Deserialize)]
struct TokenRequest {
    grant_type: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    scope: Option<String>,
}

#[derive(Debug, Serialize)]
struct TokenResponse {
    access_token: String,
    token_type: &'static str,
    expires_in: u64,
    scope: String,
    localhouse_dev_only: bool,
}

/// Builds the Axum router for the shared local OAuth 2.0 / UC stub server.
pub fn build_auth_router(
    config: AuthConfig,
    catalog: String,
    base_url: String,
    logs: LogBuffer,
) -> Router {
    let state = AuthState {
        config: Arc::new(config),
        catalog,
        base_url,
        logs,
    };

    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/.well-known/openid-configuration", get(openid_config))
        .route("/oidc/v1/token", post(issue_token))
        .route("/api/2.1/unity-catalog/catalogs", get(list_catalogs))
        .with_state(state)
}

/// Starts the shared local OAuth 2.0 / Unity Catalog identity server.
pub async fn start_local_auth_server(
    config: &LocalhouseConfig,
    logs: LogBuffer,
) -> Result<LocalAuthHandle> {
    let ip = parse_bind_ip(&config.workspace.bind)?;
    let addr = SocketAddr::new(ip, config.auth.port);
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|err| LocalhouseError::Auth(format!("failed to bind {addr}: {err}")))?;
    let bound_addr = listener
        .local_addr()
        .map_err(|err| LocalhouseError::Auth(format!("failed to read local addr: {err}")))?;
    let base_url = format!("http://{bound_addr}");

    let router = build_auth_router(
        config.auth.clone(),
        config.workspace.catalog.clone(),
        base_url.clone(),
        logs.clone(),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    logs.push(
        "auth",
        LogStream::Orchestrator,
        &format!("shared local OAuth server listening on {base_url}"),
    );

    let task = tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        });
        if let Err(err) = server.await {
            tracing::warn!("local auth server exited with error: {err}");
        }
    });

    Ok(LocalAuthHandle {
        url: base_url,
        addr: bound_addr,
        shutdown_tx: Some(shutdown_tx),
        task,
    })
}

async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" })))
}

async fn readyz() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(serde_json::json!({ "status": "ready" })),
    )
}

async fn openid_config(State(state): State<AuthState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "issuer": state.config.issuer,
        "token_endpoint": format!("{}/oidc/v1/token", state.base_url),
        "grant_types_supported": ["client_credentials"],
        "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"],
        "localhouse_dev_only": true,
    }))
}

async fn list_catalogs(State(state): State<AuthState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "catalogs": [
            {
                "name": state.catalog,
                "catalog_type": "MANAGED_CATALOG",
                "comment": "Shared localhouse.dev local catalog (offline, dev-only)",
            }
        ]
    }))
}

async fn issue_token(State(state): State<AuthState>, headers: HeaderMap, body: Bytes) -> Response {
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let req = if content_type.contains("application/json") {
        match serde_json::from_slice::<TokenRequest>(&body) {
            Ok(parsed) => parsed,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "error": "invalid_request",
                        "error_description": "invalid JSON token request body",
                    })),
                )
                    .into_response();
            }
        }
    } else {
        parse_form_token_request(&body)
    };

    let grant_type = req.grant_type.as_deref().unwrap_or("");
    if grant_type != "client_credentials" {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "unsupported_grant_type",
                "error_description": "only client_credentials is supported locally",
            })),
        )
            .into_response();
    }

    let (client_id, client_secret) = (
        req.client_id.as_deref().unwrap_or(""),
        req.client_secret.as_deref().unwrap_or(""),
    );

    let Some(principal) = state
        .config
        .principals
        .iter()
        .find(|p| p.client_id == client_id && p.client_secret == client_secret)
    else {
        state.logs.push(
            "auth",
            LogStream::Orchestrator,
            &format!("rejected /oidc/v1/token request for unknown client_id '{client_id}'"),
        );
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "invalid_client",
                "error_description": "unknown local synthetic service principal",
            })),
        )
            .into_response();
    };

    let token = format!(
        "localhouse-dev-only-token-{}-{}",
        principal.client_id,
        now_unix_secs()
    );
    let scope = req.scope.unwrap_or_else(|| "all-apis".to_string());
    state.logs.push(
        "auth",
        LogStream::Orchestrator,
        &format!(
            "issued synthetic dev-only token for principal '{}' (role={})",
            principal.client_id, principal.role
        ),
    );

    (
        StatusCode::OK,
        Json(TokenResponse {
            access_token: token,
            token_type: "Bearer",
            expires_in: 3600,
            scope,
            localhouse_dev_only: true,
        }),
    )
        .into_response()
}

fn parse_form_token_request(body: &[u8]) -> TokenRequest {
    let mut grant_type = None;
    let mut client_id = None;
    let mut client_secret = None;
    let mut scope = None;

    for (k, v) in url::form_urlencoded::parse(body) {
        match k.as_ref() {
            "grant_type" => grant_type = Some(v.into_owned()),
            "client_id" => client_id = Some(v.into_owned()),
            "client_secret" => client_secret = Some(v.into_owned()),
            "scope" => scope = Some(v.into_owned()),
            _ => {}
        }
    }

    TokenRequest {
        grant_type,
        client_id,
        client_secret,
        scope,
    }
}

/// Builds the synthetic dev-only environment variables injected by `localhouse exec`
/// and written to `.localhouse/env`.
#[must_use]
pub fn build_local_env(config: &LocalhouseConfig, layout: &DataLayout) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let bind = &config.workspace.bind;

    env.insert(
        "LOCALHOUSE_WORKSPACE_DIR".to_string(),
        layout.workspace_dir.display().to_string(),
    );
    env.insert(
        "LOCALHOUSE_DATA_DIR".to_string(),
        layout.data_dir.display().to_string(),
    );
    env.insert(
        "LOCALHOUSE_DELTA_DIR".to_string(),
        layout.delta_dir.display().to_string(),
    );
    env.insert(
        "LOCALHOUSE_ICEBERG_DIR".to_string(),
        layout.iceberg_dir.display().to_string(),
    );
    env.insert(
        "LOCALHOUSE_VECTOR_DIR".to_string(),
        layout.vector_dir.display().to_string(),
    );
    env.insert(
        "LOCALHOUSE_CATALOG".to_string(),
        config.workspace.catalog.clone(),
    );
    env.insert("LOCALHOUSE_CONSOLE_URL".to_string(), config.console_url());
    env.insert(
        "DATABRICKS_TOKEN".to_string(),
        SYNTHETIC_LOCAL_TOKEN.to_string(),
    );

    if let Some(auth_url) = config.auth_url() {
        env.insert("LOCALHOUSE_AUTH_URL".to_string(), auth_url.clone());
        env.insert(
            "LOCALHOUSE_AUTH_ISSUER".to_string(),
            config.auth.issuer.clone(),
        );
        let (client_id, client_secret) = config
            .auth
            .principals
            .first()
            .map_or((DEV_PRINCIPAL_ID, DEV_PRINCIPAL_SECRET), |p| {
                (p.client_id.as_str(), p.client_secret.as_str())
            });
        env.insert("LOCALHOUSE_CLIENT_ID".to_string(), client_id.to_string());
        env.insert(
            "LOCALHOUSE_CLIENT_SECRET".to_string(),
            client_secret.to_string(),
        );
        env.insert("UNITY_CATALOG_URL".to_string(), auth_url.clone());
        env.insert("DATABRICKS_HOST".to_string(), auth_url);
    }

    if let Some(zb) = config.services.get("zerobus") {
        let http_url = format!("http://{bind}:{}", zb.port);
        let grpc_url = format!("http://{bind}:{}", zb.grpc_port.unwrap_or(50051));
        env.insert("ZEROBUS_HTTP_URL".to_string(), http_url.clone());
        env.insert("ZEROBUS_ENDPOINT".to_string(), grpc_url);
        if zb.enabled {
            env.insert("UNITY_CATALOG_URL".to_string(), http_url.clone());
            env.insert("DATABRICKS_HOST".to_string(), http_url);
        }
    }

    if let Some(os) = config.services.get("opensharing") {
        env.insert(
            "OPENSHARING_URL".to_string(),
            format!("http://{bind}:{}", os.port),
        );
        env.insert(
            "OPENSHARING_PROFILE".to_string(),
            layout
                .data_dir
                .join("opensharing.share")
                .display()
                .to_string(),
        );
    }

    if let Some(sql) = config.services.get("sqlhouse") {
        env.insert(
            "SQLHOUSE_URL".to_string(),
            format!("http://{bind}:{}", sql.port),
        );
    }

    if let Some(vec_svc) = config.services.get("vectorhouse") {
        env.insert(
            "VECTORHOUSE_URL".to_string(),
            format!("http://{bind}:{}", vec_svc.port),
        );
    }

    env
}

/// Formats environment variables as safely single-quoted POSIX `export` statements.
#[must_use]
pub fn format_env_exports(env: &BTreeMap<String, String>) -> String {
    let mut out = String::from(
        "# Generated by localhouse — SYNTHETIC DEV-ONLY VALUES (not cloud credentials)\n\
         # Source with: set -a; source .localhouse/env; set +a\n",
    );
    for (key, value) in env {
        let escaped = shell_single_quote(&value.replace('\0', ""));
        out.push_str(&format!("export {key}={escaped}\n"));
    }
    out
}

/// Wraps a value in POSIX single quotes, escaping embedded single quotes safely.
#[must_use]
pub fn shell_single_quote(value: &str) -> String {
    let escaped = value.replace('\'', "'\\''");
    format!("'{escaped}'")
}

/// Writes `.localhouse/env` atomically with `0600` permissions on Unix.
pub fn write_env_file(config: &LocalhouseConfig, layout: &DataLayout) -> Result<PathBuf> {
    if let Some(parent) = layout.env_file.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| LocalhouseError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    let env = build_local_env(config, layout);
    let content = format_env_exports(&env);
    let tmp = temporary_sibling(&layout.env_file);
    fs::write(&tmp, content.as_bytes()).map_err(|source| LocalhouseError::Io {
        path: tmp.clone(),
        source,
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        let _ = fs::set_permissions(&tmp, perms);
    }

    fs::rename(&tmp, &layout.env_file).map_err(|source| LocalhouseError::Io {
        path: layout.env_file.clone(),
        source,
    })?;
    Ok(layout.env_file.clone())
}

fn temporary_sibling(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| "env".to_string(), |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.tmp.{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Preset;
    use proptest::prelude::*;

    #[test]
    fn env_exports_use_synthetic_placeholders_only() {
        let cfg = LocalhouseConfig::for_preset(Preset::Full);
        let layout = cfg.resolve_layout(Path::new("/tmp/lh test's workspace"));
        let env = build_local_env(&cfg, &layout);
        let exported = format_env_exports(&env);

        assert!(exported.contains("localhouse-dev-only-synthetic-token"));
        assert!(crate::scrub::find_secret_leaks(&exported).is_empty());
        assert!(exported.contains("'\\''"));
    }

    #[tokio::test]
    async fn local_auth_server_issues_and_rejects_tokens() {
        let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
        cfg.auth.port = crate::ports::pick_free_port("127.0.0.1").expect("free port");
        cfg.auth.issuer = format!("http://127.0.0.1:{}/oidc/v1", cfg.auth.port);
        let handle = start_local_auth_server(&cfg, LogBuffer::new(32))
            .await
            .expect("start auth");

        let client = reqwest::Client::new();
        let ok = client
            .post(format!("{}/oidc/v1/token", handle.url))
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", DEV_PRINCIPAL_ID),
                ("client_secret", DEV_PRINCIPAL_SECRET),
            ])
            .send()
            .await
            .expect("token request");
        assert_eq!(ok.status(), StatusCode::OK);
        let body: serde_json::Value = ok.json().await.expect("json");
        assert!(body["access_token"]
            .as_str()
            .expect("token str")
            .starts_with("localhouse-dev-only-token-"));
        assert!(crate::scrub::find_secret_leaks(&body.to_string()).is_empty());

        let bad = client
            .post(format!("{}/oidc/v1/token", handle.url))
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", DEV_PRINCIPAL_ID),
                ("client_secret", "wrong"),
            ])
            .send()
            .await
            .expect("bad token request");
        assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

        handle.shutdown().await;
    }

    proptest! {
        #[test]
        fn shell_single_quote_never_leaves_unescaped_quote(value in "\\PC{0,128}") {
            let quoted = shell_single_quote(&value);
            prop_assert!(quoted.starts_with('\''));
            prop_assert!(quoted.ends_with('\''));
            let inner = &quoted[1..quoted.len() - 1];
            let stripped = inner.replace("'\\''", "");
            prop_assert!(!stripped.contains('\''));
        }
    }
}

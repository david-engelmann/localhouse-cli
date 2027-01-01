//! Typed configuration loader, validator, presets, and shared data layout for `localhouse.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{LocalhouseError, Result};
use crate::ports::parse_bind_ip;

/// Default config filename.
pub const DEFAULT_CONFIG_FILE: &str = "localhouse.toml";
/// Default local web console TCP port.
pub const DEFAULT_CONSOLE_PORT: u16 = 8090;
/// Default shared local OAuth/UC TCP port.
pub const DEFAULT_AUTH_PORT: u16 = 8081;
/// Default catalog name.
pub const DEFAULT_CATALOG: &str = "main";
/// Default loopback bind address.
pub const DEFAULT_BIND: &str = "127.0.0.1";
/// Default shared data directory relative to workspace root.
pub const DEFAULT_DATA_DIR: &str = ".localhouse/data";
/// Default generated shell env file relative to workspace root.
pub const DEFAULT_ENV_FILE: &str = ".localhouse/env";
/// Default runtime state file relative to workspace root.
pub const DEFAULT_STATE_FILE: &str = ".localhouse/state.json";

/// Managed daemon service names known to the `localhouse.dev` suite.
pub const KNOWN_SERVICES: &[&str] = &["zerobus", "opensharing", "sqlhouse", "vectorhouse"];

/// Companion CLI tools verified by `localhouse doctor`.
pub const KNOWN_CLI_TOOLS: &[&str] = &["pipesql", "icegauge", "lakewatch-local", "lakeflow-local"];

/// Synthetic dev-only principal ID used in scaffolded local configs.
pub const DEV_PRINCIPAL_ID: &str = "sp-localhouse-dev";
/// Synthetic dev-only placeholder secret (explicitly not a cloud credential).
pub const DEV_PRINCIPAL_SECRET: &str = "localhouse-dev-only-not-a-secret";
/// Synthetic dev-only readonly principal ID used in scaffolded local configs.
pub const DEV_READONLY_PRINCIPAL_ID: &str = "sp-localhouse-readonly";
/// Synthetic dev-only readonly placeholder secret (explicitly not a cloud credential).
pub const DEV_READONLY_PRINCIPAL_SECRET: &str = "localhouse-dev-only-readonly-not-a-secret";

/// Preset profiles supported by `localhouse init --preset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Preset {
    #[default]
    Full,
    Ingest,
    Sql,
    Ci,
}

impl Preset {
    /// Parses a preset name (`full`, `ingest`, `sql`, `ci`).
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "full" => Ok(Self::Full),
            "ingest" => Ok(Self::Ingest),
            "sql" => Ok(Self::Sql),
            "ci" => Ok(Self::Ci),
            other => Err(LocalhouseError::ConfigValidation(format!(
                "unknown preset '{other}' (expected one of: full, ingest, sql, ci)"
            ))),
        }
    }

    /// Returns the canonical lowercase preset name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Ingest => "ingest",
            Self::Sql => "sql",
            Self::Ci => "ci",
        }
    }
}

/// Top-level `localhouse.toml` configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalhouseConfig {
    #[serde(default)]
    pub workspace: WorkspaceConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub services: BTreeMap<String, ServiceConfig>,
    #[serde(default)]
    pub tools: BTreeMap<String, ToolConfig>,
}

/// `[workspace]` section defining shared storage and orchestrator bindings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    #[serde(default = "default_data_dir")]
    pub data_dir: String,
    #[serde(default = "default_catalog")]
    pub catalog: String,
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default = "default_env_file")]
    pub env_file: String,
    #[serde(default = "default_state_file")]
    pub state_file: String,
    #[serde(default = "default_console_port")]
    pub console_port: u16,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            catalog: default_catalog(),
            bind: default_bind(),
            env_file: default_env_file(),
            state_file: default_state_file(),
            console_port: default_console_port(),
        }
    }
}

/// `[auth]` section defining shared local OAuth 2.0 dev-only identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_auth_port")]
    pub port: u16,
    #[serde(default = "default_issuer")]
    pub issuer: String,
    #[serde(default = "default_principals")]
    pub principals: Vec<ServicePrincipalConfig>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: default_auth_port(),
            issuer: default_issuer(),
            principals: default_principals(),
        }
    }
}

/// Synthetic local-only service principal entry under `[[auth.principals]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServicePrincipalConfig {
    pub client_id: String,
    pub client_secret: String,
    #[serde(default = "default_role")]
    pub role: String,
    #[serde(default)]
    pub comment: String,
}

/// `[services.<name>]` configuration for a supervised child daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub binary: String,
    pub port: u16,
    #[serde(default)]
    pub grpc_port: Option<u16>,
    pub health_url: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_readiness_timeout")]
    pub readiness_timeout_secs: u64,
    #[serde(default = "default_shutdown_timeout")]
    pub shutdown_timeout_secs: u64,
}

/// `[tools.<name>]` configuration for companion CLI tools verified by `doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolConfig {
    #[serde(default = "default_true")]
    pub check: bool,
    pub binary: String,
    #[serde(default)]
    pub description: String,
}

/// Materialized shared storage directories created under `workspace.data_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataLayout {
    pub workspace_dir: PathBuf,
    pub data_dir: PathBuf,
    pub delta_dir: PathBuf,
    pub iceberg_dir: PathBuf,
    pub vector_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub env_file: PathBuf,
    pub state_file: PathBuf,
}

impl Default for LocalhouseConfig {
    fn default() -> Self {
        Self::for_preset(Preset::Full)
    }
}

impl LocalhouseConfig {
    /// Constructs a validated default configuration tailored to a [`Preset`].
    #[must_use]
    pub fn for_preset(preset: Preset) -> Self {
        let mut services = BTreeMap::new();
        let (enable_zerobus, enable_opensharing, enable_sqlhouse, enable_vectorhouse, timeout) =
            match preset {
                Preset::Full => (true, true, true, true, 30),
                Preset::Ingest => (true, true, false, false, 30),
                Preset::Sql => (false, true, true, false, 30),
                Preset::Ci => (true, false, true, false, 20),
            };

        services.insert(
            "zerobus".to_string(),
            ServiceConfig {
                enabled: enable_zerobus,
                binary: "zerobusd".to_string(),
                port: 8080,
                grpc_port: Some(50051),
                health_url: "http://127.0.0.1:8080/readyz".to_string(),
                args: vec!["serve".to_string()],
                env: BTreeMap::new(),
                readiness_timeout_secs: timeout,
                shutdown_timeout_secs: 5,
            },
        );
        services.insert(
            "opensharing".to_string(),
            ServiceConfig {
                enabled: enable_opensharing,
                binary: "opensharing".to_string(),
                port: 8082,
                grpc_port: None,
                health_url: "http://127.0.0.1:8082/healthz".to_string(),
                args: vec!["serve".to_string()],
                env: BTreeMap::new(),
                readiness_timeout_secs: timeout,
                shutdown_timeout_secs: 5,
            },
        );
        services.insert(
            "sqlhouse".to_string(),
            ServiceConfig {
                enabled: enable_sqlhouse,
                binary: "sqlhoused".to_string(),
                port: 8084,
                grpc_port: None,
                health_url: "http://127.0.0.1:8084/healthz".to_string(),
                args: vec!["serve".to_string()],
                env: BTreeMap::new(),
                readiness_timeout_secs: timeout,
                shutdown_timeout_secs: 5,
            },
        );
        services.insert(
            "vectorhouse".to_string(),
            ServiceConfig {
                enabled: enable_vectorhouse,
                binary: "vectorhoused".to_string(),
                port: 8086,
                grpc_port: None,
                health_url: "http://127.0.0.1:8086/healthz".to_string(),
                args: vec!["serve".to_string()],
                env: BTreeMap::new(),
                readiness_timeout_secs: timeout,
                shutdown_timeout_secs: 5,
            },
        );

        let mut tools = BTreeMap::new();
        tools.insert(
            "pipesql".to_string(),
            ToolConfig {
                check: true,
                binary: "pipesql".to_string(),
                description: "Databricks SQL Pipe Syntax compiler & DataFusion runner".to_string(),
            },
        );
        tools.insert(
            "icegauge".to_string(),
            ToolConfig {
                check: true,
                binary: "icegauge".to_string(),
                description: "Apache Iceberg REST conformance suite".to_string(),
            },
        );
        tools.insert(
            "lakewatch-local".to_string(),
            ToolConfig {
                check: true,
                binary: "lakewatch-local".to_string(),
                description: "Offline Detection-as-Code runtime for Databricks Lakewatch"
                    .to_string(),
            },
        );
        tools.insert(
            "lakeflow-local".to_string(),
            ToolConfig {
                check: true,
                binary: "lakeflow-local".to_string(),
                description: "Local declarative pipeline runner for Lakeflow workloads".to_string(),
            },
        );

        Self {
            workspace: WorkspaceConfig::default(),
            auth: AuthConfig::default(),
            services,
            tools,
        }
    }

    /// Parses and validates a `localhouse.toml` document from a string.
    pub fn parse_str(input: &str, source_path: &Path) -> Result<Self> {
        let cfg: Self = toml::from_str(input).map_err(|source| LocalhouseError::ConfigParse {
            path: source_path.to_path_buf(),
            source,
        })?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Loads and validates a `localhouse.toml` file from disk.
    pub fn load_file(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path).map_err(|source| LocalhouseError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse_str(&content, path)
    }

    /// Loads `path` if it exists, otherwise returns [`LocalhouseConfig::default`].
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if path.exists() {
            Self::load_file(path)
        } else {
            Ok(Self::default())
        }
    }

    /// Serializes this configuration to clean TOML.
    pub fn to_toml_string(&self) -> Result<String> {
        let mut header = String::from(
            "# localhouse.toml — offline-first local lakehouse orchestrator config\n\
             # All auth principals below are synthetic dev-only local placeholders.\n\n",
        );
        header.push_str(&toml::to_string_pretty(self)?);
        Ok(header)
    }

    /// Validates all configuration invariants before spawning processes.
    pub fn validate(&self) -> Result<()> {
        if self.workspace.catalog.trim().is_empty() {
            return Err(LocalhouseError::ConfigValidation(
                "workspace.catalog must not be empty".to_string(),
            ));
        }
        if self.workspace.data_dir.trim().is_empty() || self.workspace.data_dir.contains('\0') {
            return Err(LocalhouseError::ConfigValidation(
                "workspace.data_dir must be a non-empty valid path".to_string(),
            ));
        }
        if self.workspace.env_file.trim().is_empty() || self.workspace.env_file.contains('\0') {
            return Err(LocalhouseError::ConfigValidation(
                "workspace.env_file must be a non-empty valid path".to_string(),
            ));
        }
        if self.workspace.state_file.trim().is_empty() || self.workspace.state_file.contains('\0') {
            return Err(LocalhouseError::ConfigValidation(
                "workspace.state_file must be a non-empty valid path".to_string(),
            ));
        }

        parse_bind_ip(&self.workspace.bind)?;

        if self.workspace.console_port == 0 {
            return Err(LocalhouseError::ConfigValidation(
                "workspace.console_port must be in 1..=65535".to_string(),
            ));
        }

        let mut used_ports: BTreeMap<u16, String> = BTreeMap::new();
        used_ports.insert(
            self.workspace.console_port,
            "workspace.console_port".to_string(),
        );

        if self.auth.enabled {
            if self.auth.port == 0 {
                return Err(LocalhouseError::ConfigValidation(
                    "auth.port must be in 1..=65535".to_string(),
                ));
            }
            validate_http_url(&self.auth.issuer, "auth.issuer")?;
            if let Some(existing) = used_ports.insert(self.auth.port, "auth.port".to_string()) {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "duplicate port {} assigned to both {existing} and auth.port",
                    self.auth.port
                )));
            }
            let mut seen_ids = BTreeSet::new();
            for p in &self.auth.principals {
                if p.client_id.trim().is_empty() {
                    return Err(LocalhouseError::ConfigValidation(
                        "auth.principals[].client_id must not be empty".to_string(),
                    ));
                }
                if p.client_secret.trim().is_empty() {
                    return Err(LocalhouseError::ConfigValidation(format!(
                        "auth.principals['{}'].client_secret must not be empty",
                        p.client_id
                    )));
                }
                if !seen_ids.insert(p.client_id.as_str()) {
                    return Err(LocalhouseError::ConfigValidation(format!(
                        "duplicate auth.principals client_id '{}'",
                        p.client_id
                    )));
                }
            }
        }

        for (name, svc) in &self.services {
            if !is_safe_identifier(name) {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "invalid service name '{name}' (use lowercase ASCII letters, digits, '-' or '_')"
                )));
            }
            if !svc.enabled {
                continue;
            }
            if svc.binary.trim().is_empty() || svc.binary.contains('\0') {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "services.{name}.binary must not be empty"
                )));
            }
            if svc.port == 0 {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "services.{name}.port must be in 1..=65535"
                )));
            }
            validate_http_url(&svc.health_url, &format!("services.{name}.health_url"))?;
            if svc.readiness_timeout_secs == 0 {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "services.{name}.readiness_timeout_secs must be >= 1"
                )));
            }
            if svc.shutdown_timeout_secs == 0 {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "services.{name}.shutdown_timeout_secs must be >= 1"
                )));
            }
            if let Some(existing) = used_ports.insert(svc.port, format!("services.{name}.port")) {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "duplicate port {} assigned to both {existing} and services.{name}.port",
                    svc.port
                )));
            }
            if let Some(grpc_port) = svc.grpc_port {
                if grpc_port == 0 {
                    return Err(LocalhouseError::ConfigValidation(format!(
                        "services.{name}.grpc_port must be in 1..=65535"
                    )));
                }
                if let Some(existing) =
                    used_ports.insert(grpc_port, format!("services.{name}.grpc_port"))
                {
                    return Err(LocalhouseError::ConfigValidation(format!(
                        "duplicate port {grpc_port} assigned to both {existing} and services.{name}.grpc_port"
                    )));
                }
            }
            for (k, v) in &svc.env {
                if !is_valid_env_key(k) {
                    return Err(LocalhouseError::ConfigValidation(format!(
                        "invalid env key '{k}' in services.{name}.env"
                    )));
                }
                if v.contains('\0') {
                    return Err(LocalhouseError::ConfigValidation(format!(
                        "env value for '{k}' in services.{name}.env contains NUL byte"
                    )));
                }
            }
        }

        for (name, tool) in &self.tools {
            if !is_safe_identifier(name) {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "invalid tool name '{name}'"
                )));
            }
            if tool.binary.trim().is_empty() || tool.binary.contains('\0') {
                return Err(LocalhouseError::ConfigValidation(format!(
                    "tools.{name}.binary must not be empty"
                )));
            }
        }

        Ok(())
    }

    /// Enables only the services listed in `only`, disabling all others.
    pub fn apply_only_filter(&mut self, only: &[String]) -> Result<()> {
        if only.is_empty() {
            return Ok(());
        }
        let mut selected = BTreeSet::new();
        for raw in only {
            let name = raw.trim();
            if !self.services.contains_key(name) {
                let available: Vec<&str> = self.services.keys().map(String::as_str).collect();
                return Err(LocalhouseError::ConfigValidation(format!(
                    "unknown service '{name}' in --only (configured: {})",
                    available.join(", ")
                )));
            }
            selected.insert(name.to_string());
        }
        for (name, svc) in &mut self.services {
            svc.enabled = selected.contains(name);
        }
        self.validate()
    }

    /// Resolves workspace-relative paths without creating directories.
    #[must_use]
    pub fn resolve_layout(&self, workspace_dir: &Path) -> DataLayout {
        let data_dir = resolve_rel(workspace_dir, &self.workspace.data_dir);
        let env_file = resolve_rel(workspace_dir, &self.workspace.env_file);
        let state_file = resolve_rel(workspace_dir, &self.workspace.state_file);
        DataLayout {
            workspace_dir: workspace_dir.to_path_buf(),
            delta_dir: data_dir.join("delta"),
            iceberg_dir: data_dir.join("iceberg"),
            vector_dir: data_dir.join("vector"),
            logs_dir: data_dir.join("logs"),
            data_dir,
            env_file,
            state_file,
        }
    }

    /// Creates shared Delta/Iceberg/vector/logs directories and parent directories for state/env files.
    pub fn ensure_layout(&self, workspace_dir: &Path) -> Result<DataLayout> {
        let layout = self.resolve_layout(workspace_dir);
        for dir in [
            &layout.data_dir,
            &layout.delta_dir,
            &layout.iceberg_dir,
            &layout.vector_dir,
            &layout.logs_dir,
        ] {
            create_dir_all_with_ctx(dir)?;
        }
        if let Some(parent) = layout.env_file.parent() {
            if !parent.as_os_str().is_empty() {
                create_dir_all_with_ctx(parent)?;
            }
        }
        if let Some(parent) = layout.state_file.parent() {
            if !parent.as_os_str().is_empty() {
                create_dir_all_with_ctx(parent)?;
            }
        }
        Ok(layout)
    }

    /// Returns the console HTTP base URL.
    #[must_use]
    pub fn console_url(&self) -> String {
        format!(
            "http://{}:{}",
            self.workspace.bind, self.workspace.console_port
        )
    }

    /// Returns the local auth base URL when enabled.
    #[must_use]
    pub fn auth_url(&self) -> Option<String> {
        self.auth
            .enabled
            .then(|| format!("http://{}:{}", self.workspace.bind, self.auth.port))
    }
}

/// Returns the parent directory of `config_path`, falling back to `.`.
#[must_use]
pub fn workspace_dir_for_config(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new(""));
    if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent.to_path_buf()
    }
}

fn resolve_rel(base: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn create_dir_all_with_ctx(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).map_err(|source| LocalhouseError::Io {
        path: dir.to_path_buf(),
        source,
    })
}

fn validate_http_url(raw: &str, field: &str) -> Result<()> {
    let parsed = Url::parse(raw).map_err(|err| LocalhouseError::InvalidUrl {
        url: raw.to_string(),
        reason: format!("{field}: {err}"),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(LocalhouseError::ConfigValidation(format!(
            "{field} must use http:// or https:// scheme"
        )));
    }
    if parsed.host_str().is_none() {
        return Err(LocalhouseError::ConfigValidation(format!(
            "{field} must include a host"
        )));
    }
    Ok(())
}

fn is_safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Returns `true` if `key` is a valid POSIX environment variable identifier.
#[must_use]
pub fn is_valid_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn default_data_dir() -> String {
    DEFAULT_DATA_DIR.to_string()
}

fn default_catalog() -> String {
    DEFAULT_CATALOG.to_string()
}

fn default_bind() -> String {
    DEFAULT_BIND.to_string()
}

fn default_env_file() -> String {
    DEFAULT_ENV_FILE.to_string()
}

fn default_state_file() -> String {
    DEFAULT_STATE_FILE.to_string()
}

fn default_console_port() -> u16 {
    DEFAULT_CONSOLE_PORT
}

fn default_auth_port() -> u16 {
    DEFAULT_AUTH_PORT
}

fn default_issuer() -> String {
    format!("http://{DEFAULT_BIND}:{DEFAULT_AUTH_PORT}/oidc/v1")
}

fn default_role() -> String {
    "developer".to_string()
}

fn default_true() -> bool {
    true
}

fn default_readiness_timeout() -> u64 {
    30
}

fn default_shutdown_timeout() -> u64 {
    5
}

fn default_principals() -> Vec<ServicePrincipalConfig> {
    vec![
        ServicePrincipalConfig {
            client_id: DEV_PRINCIPAL_ID.to_string(),
            client_secret: DEV_PRINCIPAL_SECRET.to_string(),
            role: "admin".to_string(),
            comment: "Synthetic dev-only local principal (not a cloud credential)".to_string(),
        },
        ServicePrincipalConfig {
            client_id: DEV_READONLY_PRINCIPAL_ID.to_string(),
            client_secret: DEV_READONLY_PRINCIPAL_SECRET.to_string(),
            role: "reader".to_string(),
            comment: "Synthetic dev-only readonly local principal (not a cloud credential)"
                .to_string(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn all_presets_round_trip_and_validate() {
        for preset in [Preset::Full, Preset::Ingest, Preset::Sql, Preset::Ci] {
            let cfg = LocalhouseConfig::for_preset(preset);
            let toml_text = cfg.to_toml_string().expect("serialize");
            let parsed = LocalhouseConfig::parse_str(&toml_text, Path::new("localhouse.toml"))
                .expect("round-trip parse");
            assert_eq!(cfg, parsed);
        }
    }

    #[test]
    fn rejects_duplicate_ports() {
        let mut cfg = LocalhouseConfig::for_preset(Preset::Ingest);
        cfg.services
            .get_mut("opensharing")
            .expect("opensharing")
            .port = 8080;
        let err = cfg.validate().expect_err("duplicate port must fail");
        assert!(err.to_string().contains("duplicate port 8080"));
    }

    #[test]
    fn apply_only_filter_enables_selected_subset() {
        let mut cfg = LocalhouseConfig::for_preset(Preset::Full);
        cfg.apply_only_filter(&["zerobus".to_string(), "sqlhouse".to_string()])
            .expect("apply filter");
        assert!(cfg.services["zerobus"].enabled);
        assert!(cfg.services["sqlhouse"].enabled);
        assert!(!cfg.services["opensharing"].enabled);
        assert!(!cfg.services["vectorhouse"].enabled);
    }

    #[test]
    fn rejects_unsafe_service_name_and_env_key() {
        let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
        let svc = cfg.services["zerobus"].clone();
        cfg.services.insert("../evil".to_string(), svc);
        assert!(cfg.validate().is_err());

        let mut cfg2 = LocalhouseConfig::for_preset(Preset::Ci);
        cfg2.services
            .get_mut("zerobus")
            .expect("zerobus")
            .env
            .insert("BAD-KEY".to_string(), "1".to_string());
        assert!(cfg2.validate().is_err());
    }

    proptest! {
        #[test]
        fn parse_str_never_panics_on_arbitrary_input(raw in "\\PC{0,512}") {
            let _ = LocalhouseConfig::parse_str(&raw, Path::new("fuzz.toml"));
        }

        #[test]
        fn catalog_and_ports_round_trip(
            catalog in "[a-z][a-z0-9_]{0,20}",
            console_port in 10000u16..15000u16,
            auth_port in 15000u16..20000u16,
        ) {
            let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
            cfg.workspace.catalog = catalog;
            cfg.workspace.console_port = console_port;
            cfg.auth.port = auth_port;
            cfg.auth.issuer = format!("http://127.0.0.1:{auth_port}/oidc/v1");
            let text = cfg.to_toml_string().expect("serialize");
            let parsed = LocalhouseConfig::parse_str(&text, Path::new("rt.toml")).expect("parse");
            prop_assert_eq!(cfg, parsed);
        }
    }
}

//! End-to-end orchestrator coordinating storage layout, auth server, child daemons, and state.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::auth::{build_local_env, start_local_auth_server, write_env_file, LocalAuthHandle};
use crate::config::{DataLayout, LocalhouseConfig};
use crate::error::{LocalhouseError, Result};
use crate::logs::{LogBuffer, LogStream};
use crate::ports::{check_ports, collect_port_claims};
use crate::process::ManagedChild;
use crate::state::{remove_state, save_state, RuntimeState, ServiceState, ServiceStatus};
use crate::time::now_rfc3339;

/// Options controlling orchestrator startup.
#[derive(Debug, Clone)]
pub struct StartOptions {
    pub config_path: PathBuf,
    pub workspace_dir: PathBuf,
    pub include_console: bool,
    pub ready_timeout_override: Option<u64>,
}

/// Running localhouse orchestrator instance owning managed child processes and local auth.
pub struct Orchestrator {
    pub config: LocalhouseConfig,
    pub layout: DataLayout,
    pub logs: LogBuffer,
    pub services: Arc<RwLock<BTreeMap<String, ServiceState>>>,
    pub auth_url: Option<String>,
    pub started_at: String,
    config_path: PathBuf,
    auth: Option<LocalAuthHandle>,
    children: Vec<ManagedChild>,
}

impl Orchestrator {
    /// Validates config, checks port availability, prepares shared directories, starts local auth
    /// and all enabled daemons, waits for readiness, and persists `.localhouse/state.json`.
    ///
    /// If any service fails readiness, every already-started daemon and server is shut down cleanly
    /// so no orphan processes remain.
    pub async fn start(
        config: LocalhouseConfig,
        opts: StartOptions,
        logs: LogBuffer,
    ) -> Result<Self> {
        config.validate()?;
        let claims = collect_port_claims(&config, opts.include_console);
        check_ports(&claims)?;

        let layout = config.ensure_layout(&opts.workspace_dir)?;
        let env_path = write_env_file(&config, &layout)?;
        logs.push(
            "orchestrator",
            LogStream::Orchestrator,
            &format!(
                "wrote synthetic dev-only env exports to {}",
                env_path.display()
            ),
        );

        let started_at = now_rfc3339();
        let auth = if config.auth.enabled {
            Some(start_local_auth_server(&config, logs.clone()).await?)
        } else {
            None
        };
        let auth_url = auth.as_ref().map(|h| h.url.clone());

        let shared_env = build_local_env(&config, &layout);
        let client = reqwest::Client::new();
        let service_states: Arc<RwLock<BTreeMap<String, ServiceState>>> =
            Arc::new(RwLock::new(BTreeMap::new()));
        let mut children: Vec<ManagedChild> = Vec::new();

        for (name, svc_cfg) in &config.services {
            if !svc_cfg.enabled {
                continue;
            }
            let spawned = ManagedChild::spawn(
                name,
                svc_cfg,
                &config.workspace.bind,
                &layout.data_dir,
                &shared_env,
                logs.clone(),
            );
            let mut child = match spawned {
                Ok(c) => c,
                Err(err) => {
                    rollback_children(&mut children, auth, &logs).await;
                    let _ = remove_state(&layout.state_file);
                    return Err(err);
                }
            };

            let svc_started = now_rfc3339();
            if let Ok(mut guard) = service_states.write() {
                guard.insert(
                    name.clone(),
                    ServiceState {
                        name: name.clone(),
                        binary: svc_cfg.binary.clone(),
                        pid: Some(child.pid),
                        pgid: child.pgid,
                        port: svc_cfg.port,
                        grpc_port: svc_cfg.grpc_port,
                        health_url: svc_cfg.health_url.clone(),
                        status: ServiceStatus::Starting,
                        started_at: svc_started.clone(),
                        last_error: None,
                    },
                );
            }

            let timeout_secs = opts
                .ready_timeout_override
                .unwrap_or(svc_cfg.readiness_timeout_secs);
            let ready_res = child
                .wait_for_ready(
                    &client,
                    &svc_cfg.health_url,
                    Duration::from_secs(timeout_secs),
                    &logs,
                )
                .await;

            match ready_res {
                Ok(()) => {
                    if let Ok(mut guard) = service_states.write() {
                        if let Some(entry) = guard.get_mut(name) {
                            entry.status = ServiceStatus::Ready;
                        }
                    }
                    children.push(child);
                }
                Err(err) => {
                    logs.push(
                        name,
                        LogStream::Orchestrator,
                        &format!("readiness failed for '{name}': {err}"),
                    );
                    let _ = child.shutdown(&logs).await;
                    rollback_children(&mut children, auth, &logs).await;
                    let _ = remove_state(&layout.state_file);
                    return Err(err);
                }
            }
        }

        let orchestrator = Self {
            config,
            layout,
            logs,
            services: service_states,
            auth_url,
            started_at,
            config_path: opts.config_path,
            auth,
            children,
        };
        orchestrator.persist_state(opts.include_console, Some(std::process::id()))?;
        Ok(orchestrator)
    }

    /// Writes the current runtime snapshot to `.localhouse/state.json`.
    pub fn persist_state(&self, include_console: bool, console_pid: Option<u32>) -> Result<()> {
        let services = self
            .services
            .read()
            .map_err(|_| LocalhouseError::State("service state lock poisoned".to_string()))?
            .clone();
        let state = RuntimeState {
            version: env!("CARGO_PKG_VERSION").to_string(),
            config_path: self.config_path.display().to_string(),
            workspace_dir: self.layout.workspace_dir.display().to_string(),
            data_dir: self.layout.data_dir.display().to_string(),
            catalog: self.config.workspace.catalog.clone(),
            console_url: include_console.then(|| self.config.console_url()),
            console_pid,
            auth_url: self.auth_url.clone(),
            started_at: self.started_at.clone(),
            services,
        };
        save_state(&self.layout.state_file, &state)
    }

    /// Gracefully shuts down all managed daemons, local auth server, and removes state file.
    pub async fn shutdown(mut self) -> Result<()> {
        self.logs.push(
            "orchestrator",
            LogStream::Orchestrator,
            "shutting down managed localhouse services",
        );

        let mut first_err: Option<LocalhouseError> = None;
        for mut child in self.children.drain(..).rev() {
            let name = child.name.clone();
            if let Err(err) = child.shutdown(&self.logs).await {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
            if let Ok(mut guard) = self.services.write() {
                if let Some(entry) = guard.get_mut(&name) {
                    entry.status = ServiceStatus::Stopped;
                }
            }
        }

        if let Some(auth) = self.auth.take() {
            auth.shutdown().await;
        }

        let _ = remove_state(&self.layout.state_file);

        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Returns the resolved state file path.
    #[must_use]
    pub fn state_file(&self) -> &Path {
        &self.layout.state_file
    }
}

async fn rollback_children(
    children: &mut Vec<ManagedChild>,
    auth: Option<LocalAuthHandle>,
    logs: &LogBuffer,
) {
    for mut child in children.drain(..).rev() {
        let _ = child.shutdown(logs).await;
    }
    if let Some(auth_handle) = auth {
        auth_handle.shutdown().await;
    }
}

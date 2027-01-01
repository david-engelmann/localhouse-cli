//! Child process supervisor, HTTP readiness polling, and graceful Unix shutdown.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;

use crate::config::ServiceConfig;
use crate::error::{LocalhouseError, Result};
use crate::logs::{LogBuffer, LogStream};

/// A spawned daemon process with multiplexed scrubbed stdout/stderr log tasks.
pub struct ManagedChild {
    pub name: String,
    pub binary: String,
    pub pid: u32,
    pub pgid: Option<i32>,
    pub shutdown_timeout: Duration,
    child: Child,
    log_tasks: Vec<JoinHandle<()>>,
}

impl ManagedChild {
    /// Spawns a child daemon in its own process group (on Unix) with piped logs.
    pub fn spawn(
        name: &str,
        cfg: &ServiceConfig,
        bind: &str,
        data_dir: &std::path::Path,
        shared_env: &BTreeMap<String, String>,
        logs: LogBuffer,
    ) -> Result<Self> {
        let mut cmd = Command::new(&cfg.binary);
        cmd.args(&cfg.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);

        for (k, v) in shared_env {
            cmd.env(k, v);
        }

        // Inject suite-convention defaults when not explicitly overridden in service env.
        apply_default_service_env(name, cfg, bind, data_dir, &mut cmd);

        for (k, v) in &cfg.env {
            cmd.env(k, v);
        }

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let mut child = cmd
            .spawn()
            .map_err(|source| LocalhouseError::ServiceSpawn {
                service: name.to_string(),
                binary: cfg.binary.clone(),
                source,
            })?;

        let pid = child.id().unwrap_or(0);
        #[cfg(unix)]
        let pgid = (pid > 1).then_some(pid as i32);
        #[cfg(not(unix))]
        let pgid = None;

        let mut log_tasks = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            let svc = name.to_string();
            let buf = logs.clone();
            log_tasks.push(tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    buf.push(&svc, LogStream::Stdout, &line);
                }
            }));
        }
        if let Some(stderr) = child.stderr.take() {
            let svc = name.to_string();
            let buf = logs.clone();
            log_tasks.push(tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    buf.push(&svc, LogStream::Stderr, &line);
                }
            }));
        }

        logs.push(
            name,
            LogStream::Orchestrator,
            &format!("spawned '{name}' ({}) with pid {pid}", cfg.binary),
        );

        Ok(Self {
            name: name.to_string(),
            binary: cfg.binary.clone(),
            pid,
            pgid,
            shutdown_timeout: Duration::from_secs(cfg.shutdown_timeout_secs),
            child,
            log_tasks,
        })
    }

    /// Polls `health_url` until HTTP 2xx, failing fast if the child exits early.
    pub async fn wait_for_ready(
        &mut self,
        client: &reqwest::Client,
        health_url: &str,
        timeout: Duration,
        logs: &LogBuffer,
    ) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let mut last_err;

        loop {
            if let Some(status) =
                self.child
                    .try_wait()
                    .map_err(|err| LocalhouseError::ProcessControl {
                        service: self.name.clone(),
                        pid: self.pid,
                        reason: err.to_string(),
                    })?
            {
                let recent = logs
                    .recent(5, Some(&self.name))
                    .into_iter()
                    .map(|e| e.line)
                    .collect::<Vec<_>>()
                    .join(" | ");
                let detail = if recent.is_empty() {
                    format!("exited with {status}")
                } else {
                    format!("exited with {status}; recent output: {recent}")
                };
                return Err(LocalhouseError::ReadinessTimeout {
                    service: self.name.clone(),
                    reason: detail,
                });
            }

            match client
                .get(health_url)
                .timeout(Duration::from_secs(2))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    logs.push(
                        &self.name,
                        LogStream::Orchestrator,
                        &format!("ready at {health_url} (HTTP {})", resp.status().as_u16()),
                    );
                    return Ok(());
                }
                Ok(resp) => {
                    last_err = format!("HTTP {}", resp.status().as_u16());
                }
                Err(err) => {
                    last_err = err.to_string();
                }
            }

            if Instant::now() >= deadline {
                return Err(LocalhouseError::ReadinessTimeout {
                    service: self.name.clone(),
                    reason: format!(
                        "timed out after {}s waiting for {health_url} (last error: {last_err})",
                        timeout.as_secs()
                    ),
                });
            }

            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Gracefully stops the process (`SIGTERM` -> bounded wait -> `SIGKILL`).
    pub async fn shutdown(&mut self, logs: &LogBuffer) -> Result<()> {
        if self.child.try_wait().ok().flatten().is_some() {
            self.abort_log_tasks().await;
            return Ok(());
        }

        logs.push(
            &self.name,
            LogStream::Orchestrator,
            &format!("stopping '{}' (pid {}) via SIGTERM", self.name, self.pid),
        );

        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid {
                send_signal_group_or_pid(pgid, self.pid, libc::SIGTERM);
            } else if self.pid > 1 {
                send_signal_pid(self.pid, libc::SIGTERM);
            }

            let deadline = Instant::now() + self.shutdown_timeout;
            loop {
                if self.child.try_wait().ok().flatten().is_some() {
                    self.abort_log_tasks().await;
                    logs.push(
                        &self.name,
                        LogStream::Orchestrator,
                        &format!("stopped '{}' cleanly", self.name),
                    );
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            logs.push(
                &self.name,
                LogStream::Orchestrator,
                &format!(
                    "'{}' did not exit within {}s; escalating to SIGKILL",
                    self.name,
                    self.shutdown_timeout.as_secs()
                ),
            );
            if let Some(pgid) = self.pgid {
                send_signal_group_or_pid(pgid, self.pid, libc::SIGKILL);
            } else if self.pid > 1 {
                send_signal_pid(self.pid, libc::SIGKILL);
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        }

        #[cfg(not(unix))]
        {
            let _ = self.child.kill().await;
            let _ = tokio::time::timeout(self.shutdown_timeout, self.child.wait()).await;
        }

        self.abort_log_tasks().await;
        Ok(())
    }

    async fn abort_log_tasks(&mut self) {
        for task in self.log_tasks.drain(..) {
            let _ = tokio::time::timeout(Duration::from_millis(250), task).await;
        }
    }
}

fn apply_default_service_env(
    name: &str,
    cfg: &ServiceConfig,
    bind: &str,
    data_dir: &std::path::Path,
    cmd: &mut Command,
) {
    match name {
        "zerobus" => {
            if !cfg.env.contains_key("ZEROBUS_BIND_HTTP") {
                cmd.env("ZEROBUS_BIND_HTTP", format!("{bind}:{}", cfg.port));
            }
            if let Some(grpc_port) = cfg.grpc_port {
                if !cfg.env.contains_key("ZEROBUS_BIND_GRPC") {
                    cmd.env("ZEROBUS_BIND_GRPC", format!("{bind}:{grpc_port}"));
                }
            }
            if !cfg.env.contains_key("ZEROBUS_STORAGE_ROOT") {
                cmd.env("ZEROBUS_STORAGE_ROOT", data_dir.join("delta"));
            }
        }
        "opensharing" => {
            if !cfg.env.contains_key("OPENSHARING_BIND") {
                cmd.env("OPENSHARING_BIND", format!("{bind}:{}", cfg.port));
            }
            if !cfg.env.contains_key("OPENSHARING_STORAGE_ROOT") {
                cmd.env("OPENSHARING_STORAGE_ROOT", data_dir.join("iceberg"));
            }
        }
        "sqlhouse" => {
            if !cfg.env.contains_key("SQLHOUSE_BIND") {
                cmd.env("SQLHOUSE_BIND", format!("{bind}:{}", cfg.port));
            }
            if !cfg.env.contains_key("SQLHOUSE_DATA_DIR") {
                cmd.env("SQLHOUSE_DATA_DIR", data_dir.join("delta"));
            }
        }
        "vectorhouse" => {
            if !cfg.env.contains_key("VECTORHOUSE_BIND") {
                cmd.env("VECTORHOUSE_BIND", format!("{bind}:{}", cfg.port));
            }
            if !cfg.env.contains_key("VECTORHOUSE_DATA_DIR") {
                cmd.env("VECTORHOUSE_DATA_DIR", data_dir.join("vector"));
            }
        }
        _ => {}
    }
}

/// Checks whether a process ID currently exists on the host.
#[must_use]
pub fn is_pid_alive(pid: u32) -> bool {
    if pid <= 1 {
        return false;
    }
    #[cfg(unix)]
    {
        let Ok(raw_pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: kill(pid, 0) sends no signal and only checks existence/permissions.
        let rc = unsafe { libc::kill(raw_pid, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Terminates an external PID (and optional process group) via `SIGTERM` -> wait -> `SIGKILL`.
///
/// Returns `Ok(true)` if the process is confirmed stopped, `Ok(false)` if it was not running.
pub async fn terminate_pid(pid: u32, pgid: Option<i32>, timeout: Duration) -> Result<bool> {
    if pid <= 1 || pid == std::process::id() {
        return Ok(false);
    }
    if !is_pid_alive(pid) {
        return Ok(false);
    }

    #[cfg(unix)]
    {
        if let Some(group) = pgid {
            send_signal_group_or_pid(group, pid, libc::SIGTERM);
        } else {
            send_signal_pid(pid, libc::SIGTERM);
        }

        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !is_pid_alive(pid) {
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        if let Some(group) = pgid {
            send_signal_group_or_pid(group, pid, libc::SIGKILL);
        } else {
            send_signal_pid(pid, libc::SIGKILL);
        }

        let kill_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < kill_deadline {
            if !is_pid_alive(pid) {
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        Err(LocalhouseError::ProcessControl {
            service: "detached".to_string(),
            pid,
            reason: "process still alive after SIGKILL".to_string(),
        })
    }

    #[cfg(not(unix))]
    {
        let _ = (pgid, timeout);
        Err(LocalhouseError::ProcessControl {
            service: "detached".to_string(),
            pid,
            reason: "external PID termination is only supported on Unix".to_string(),
        })
    }
}

#[cfg(unix)]
fn send_signal_group_or_pid(pgid: i32, pid: u32, sig: i32) {
    let self_pid = std::process::id() as i32;
    if pgid > 1 && pgid != self_pid {
        // SAFETY: pgid is validated > 1 and not equal to our own PID.
        let rc = unsafe { libc::kill(-pgid, sig) };
        if rc == 0 {
            return;
        }
    }
    send_signal_pid(pid, sig);
}

#[cfg(unix)]
fn send_signal_pid(pid: u32, sig: i32) {
    if pid <= 1 || pid == std::process::id() {
        return;
    }
    if let Ok(raw_pid) = i32::try_from(pid) {
        // SAFETY: raw_pid is validated > 1 and not equal to our own PID.
        unsafe {
            let _ = libc::kill(raw_pid, sig);
        }
    }
}

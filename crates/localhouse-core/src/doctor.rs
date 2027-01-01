//! Environment, binary, version, and port diagnostics for `localhouse doctor`.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::config::LocalhouseConfig;
use crate::manifest::{current_target_triple, install_hint_command};
use crate::ports::{collect_port_claims, is_port_available};
use crate::scrub::scrub_secrets;
use crate::state::{dir_usage, DirUsage};

/// Kind of suite executable checked by `localhouse doctor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolKind {
    Daemon,
    Cli,
    Optional,
}

/// Diagnostic result for one binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolReport {
    pub name: String,
    pub binary: String,
    pub kind: ToolKind,
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub install_cmd: Option<String>,
}

/// Diagnostic result for one TCP port claimed by `localhouse.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortReport {
    pub owner: String,
    pub bind: String,
    pub port: u16,
    pub protocol: String,
    pub available: bool,
}

/// Full environment report produced by [`run_doctor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub os: String,
    pub arch: String,
    pub target: String,
    pub tools: Vec<ToolReport>,
    pub ports: Vec<PortReport>,
    pub data_dir: String,
    pub data_dir_usage: DirUsage,
    pub notes: Vec<String>,
}

/// Runs offline environment diagnostics against `config` and `workspace_dir`.
#[must_use]
pub fn run_doctor(config: &LocalhouseConfig, workspace_dir: &Path) -> DoctorReport {
    let layout = config.resolve_layout(workspace_dir);
    let mut tools = Vec::new();
    let mut notes = Vec::new();

    for (name, svc) in &config.services {
        tools.push(probe_tool(
            name,
            &svc.binary,
            ToolKind::Daemon,
            Some(install_hint_command(&svc.binary)),
        ));
    }

    for (name, tool) in &config.tools {
        if !tool.check {
            continue;
        }
        tools.push(probe_tool(
            name,
            &tool.binary,
            ToolKind::Cli,
            Some(install_hint_command(&tool.binary)),
        ));
    }

    tools.push(probe_tool("docker", "docker", ToolKind::Optional, None));
    tools.push(probe_tool("duckdb", "duckdb", ToolKind::Optional, None));

    let ports: Vec<PortReport> = collect_port_claims(config, true)
        .into_iter()
        .map(|claim| {
            let available = is_port_available(&claim.bind, claim.port);
            PortReport {
                owner: claim.owner,
                bind: claim.bind,
                port: claim.port,
                protocol: claim.protocol,
                available,
            }
        })
        .collect();

    let port_conflicts = ports.iter().filter(|p| !p.available).count();
    let missing_daemons = tools
        .iter()
        .filter(|t| t.kind == ToolKind::Daemon && !t.found)
        .count();

    if port_conflicts > 0 {
        notes.push(format!(
            "{port_conflicts} configured port(s) are already in use; stop conflicting processes or edit localhouse.toml"
        ));
    }
    if missing_daemons > 0 {
        notes.push(format!(
            "{missing_daemons} daemon binary(ies) not found on PATH; run `localhouse install <tool>` or use the install commands above"
        ));
    }

    let ok = port_conflicts == 0;
    DoctorReport {
        ok,
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        target: current_target_triple().to_string(),
        tools,
        ports,
        data_dir: layout.data_dir.display().to_string(),
        data_dir_usage: dir_usage(&layout.data_dir),
        notes,
    }
}

fn probe_tool(name: &str, binary: &str, kind: ToolKind, install_cmd: Option<String>) -> ToolReport {
    let found_path = find_executable(binary);
    let found = found_path.is_some();
    let version = found_path.as_deref().and_then(read_binary_version);
    ToolReport {
        name: name.to_string(),
        binary: binary.to_string(),
        kind,
        found,
        path: found_path.map(|p| p.display().to_string()),
        version,
        install_cmd: if found { None } else { install_cmd },
    }
}

/// Locates an executable by explicit path or by scanning `PATH`.
#[must_use]
pub fn find_executable(binary: &str) -> Option<PathBuf> {
    let candidate = Path::new(binary);
    if candidate.components().count() > 1 || candidate.is_absolute() {
        return is_executable_file(candidate).then(|| candidate.to_path_buf());
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(binary);
        if is_executable_file(&full) {
            return Some(full);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn read_binary_version(path: &Path) -> Option<String> {
    let output = Command::new(path).arg("--version").output().ok()?;
    let raw = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr)
    } else {
        String::from_utf8_lossy(&output.stdout)
    };
    let first_line = raw.lines().next()?.trim();
    if first_line.is_empty() {
        None
    } else {
        Some(scrub_secrets(first_line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Preset;

    #[test]
    fn doctor_report_includes_suite_tools_and_ports() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cfg = LocalhouseConfig::for_preset(Preset::Ci);
        let report = run_doctor(&cfg, tmp.path());
        assert!(report.tools.iter().any(|t| t.name == "zerobus"));
        assert!(report.tools.iter().any(|t| t.name == "pipesql"));
        assert!(report.tools.iter().any(|t| t.name == "docker"));
        assert!(report.ports.iter().any(|p| p.owner == "console"));
    }
}

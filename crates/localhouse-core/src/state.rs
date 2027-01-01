//! Persistent runtime state (`.localhouse/state.json`) and directory usage accounting.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{LocalhouseError, Result};

/// Current lifecycle state of a managed child service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceStatus {
    Starting,
    Ready,
    Unhealthy,
    Stopped,
    Failed,
}

/// Persisted metadata for a single supervised daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceState {
    pub name: String,
    pub binary: String,
    pub pid: Option<u32>,
    pub pgid: Option<i32>,
    pub port: u16,
    pub grpc_port: Option<u16>,
    pub health_url: String,
    pub status: ServiceStatus,
    pub started_at: String,
    pub last_error: Option<String>,
}

/// Persisted orchestrator runtime state stored in `.localhouse/state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeState {
    pub version: String,
    pub config_path: String,
    pub workspace_dir: String,
    pub data_dir: String,
    pub catalog: String,
    pub console_url: Option<String>,
    pub console_pid: Option<u32>,
    pub auth_url: Option<String>,
    pub started_at: String,
    pub services: BTreeMap<String, ServiceState>,
}

/// Recursive directory size summary (symlinks skipped to avoid cycles).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirUsage {
    pub bytes: u64,
    pub files: u64,
}

/// Atomically writes [`RuntimeState`] to disk using temp-file + `sync_all` + rename.
pub fn save_state(path: &Path, state: &RuntimeState) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| LocalhouseError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    let bytes = serde_json::to_vec_pretty(state)?;
    let name = path.file_name().map_or_else(
        || "state.json".to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let tmp = path.with_file_name(format!(".{name}.tmp.{}", std::process::id()));

    let mut file = fs::File::create(&tmp).map_err(|source| LocalhouseError::Io {
        path: tmp.clone(),
        source,
    })?;
    file.write_all(&bytes)
        .map_err(|source| LocalhouseError::Io {
            path: tmp.clone(),
            source,
        })?;
    file.sync_all().map_err(|source| LocalhouseError::Io {
        path: tmp.clone(),
        source,
    })?;
    drop(file);

    fs::rename(&tmp, path).map_err(|source| LocalhouseError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Loads [`RuntimeState`] if `path` exists, returning `Ok(None)` when absent.
pub fn load_state(path: &Path) -> Result<Option<RuntimeState>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path).map_err(|source| LocalhouseError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let state: RuntimeState = serde_json::from_str(&raw).map_err(|err| {
        LocalhouseError::State(format!("invalid state file {}: {err}", path.display()))
    })?;
    Ok(Some(state))
}

/// Removes the runtime state file if present.
pub fn remove_state(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(LocalhouseError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Calculates total file count and byte size under `root`, ignoring symlinks.
#[must_use]
pub fn dir_usage(root: &Path) -> DirUsage {
    let mut usage = DirUsage::default();
    walk_usage(root, &mut usage);
    usage
}

fn walk_usage(dir: &Path, usage: &mut DirUsage) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            walk_usage(&path, usage);
        } else if ft.is_file() {
            usage.files = usage.files.saturating_add(1);
            usage.bytes = usage.bytes.saturating_add(meta.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_loads_and_removes_state_atomically() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let state_path = tmp.path().join(".localhouse/state.json");
        let state = RuntimeState {
            version: "0.1.0".to_string(),
            config_path: "localhouse.toml".to_string(),
            workspace_dir: tmp.path().display().to_string(),
            data_dir: tmp.path().join(".localhouse/data").display().to_string(),
            catalog: "main".to_string(),
            console_url: Some("http://127.0.0.1:8090".to_string()),
            console_pid: Some(12345),
            auth_url: Some("http://127.0.0.1:8081".to_string()),
            started_at: "2026-12-29T00:00:00.000Z".to_string(),
            services: BTreeMap::new(),
        };

        save_state(&state_path, &state).expect("save");
        let loaded = load_state(&state_path).expect("load").expect("present");
        assert_eq!(loaded, state);

        let usage = dir_usage(tmp.path());
        assert_eq!(usage.files, 1);
        assert!(usage.bytes > 0);

        remove_state(&state_path).expect("remove");
        assert!(load_state(&state_path).expect("load absent").is_none());
    }
}

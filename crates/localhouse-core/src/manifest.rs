//! Resolver and SHA-256-verified installer for the `https://get.localhouse.dev/json` manifest.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::{Archive, EntryType};
use url::Url;

use crate::error::{LocalhouseError, Result};

/// Default release manifest URL.
pub const DEFAULT_MANIFEST_URL: &str = "https://get.localhouse.dev/json";

/// Maximum download/unpacked artifact size accepted (256 MiB).
pub const MAX_ARTIFACT_BYTES: usize = 256 * 1024 * 1024;

/// Top-level manifest served at `https://get.localhouse.dev/json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub tools: BTreeMap<String, ToolRelease>,
}

/// Release metadata for one suite tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolRelease {
    pub version: String,
    #[serde(default)]
    pub binary: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub artifacts: BTreeMap<String, ArtifactSpec>,
}

/// Platform-specific downloadable artifact and SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactSpec {
    pub url: String,
    pub sha256: String,
    #[serde(default = "default_format")]
    pub format: String,
}

/// Result of installing one verified binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledTool {
    pub tool: String,
    pub binary: String,
    pub version: String,
    pub path: PathBuf,
    pub sha256: String,
}

/// Returns the current platform's Rust target triple.
#[must_use]
pub const fn current_target_triple() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        "unknown-target"
    }
}

/// Returns the default install directory (`$LOCALHOUSE_BIN_DIR` or `$HOME/.local/bin`).
#[must_use]
pub fn default_install_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("LOCALHOUSE_BIN_DIR") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".local/bin");
        }
    }
    PathBuf::from(".localhouse/bin")
}

/// Returns a shell-friendly installer hint command for `localhouse doctor`.
#[must_use]
pub fn install_hint_command(tool: &str) -> String {
    format!("curl -fsSL https://get.localhouse.dev/{tool} | sh")
}

/// Parses and validates a release manifest JSON payload.
pub fn parse_manifest(json_str: &str) -> Result<ReleaseManifest> {
    let manifest: ReleaseManifest =
        serde_json::from_str(json_str).map_err(|err| LocalhouseError::Manifest(err.to_string()))?;

    for (name, release) in &manifest.tools {
        if release.version.trim().is_empty() {
            return Err(LocalhouseError::Manifest(format!(
                "tool '{name}' has an empty version"
            )));
        }
        for (triple, spec) in &release.artifacts {
            validate_download_url(&spec.url)?;
            if !is_valid_sha256(&spec.sha256) {
                return Err(LocalhouseError::Manifest(format!(
                    "tool '{name}' artifact '{triple}' has invalid sha256 digest"
                )));
            }
            if !matches!(spec.format.as_str(), "tar.gz" | "tgz" | "binary") {
                return Err(LocalhouseError::Manifest(format!(
                    "tool '{name}' artifact '{triple}' has unsupported format '{}'",
                    spec.format
                )));
            }
        }
    }

    Ok(manifest)
}

/// Fetches and validates a release manifest over HTTP(S).
pub async fn fetch_manifest(
    client: &reqwest::Client,
    manifest_url: &str,
) -> Result<ReleaseManifest> {
    validate_download_url(manifest_url)?;
    let resp = client.get(manifest_url).send().await?;
    if !resp.status().is_success() {
        return Err(LocalhouseError::Manifest(format!(
            "manifest endpoint {manifest_url} returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let text = resp.text().await?;
    parse_manifest(&text)
}

/// Computes the lowercase hex SHA-256 digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Verifies `bytes` against an expected 64-character hex SHA-256 digest.
pub fn verify_sha256(tool: &str, bytes: &[u8], expected_hex: &str) -> Result<()> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    let actual = sha256_hex(bytes);
    if actual != expected {
        return Err(LocalhouseError::ChecksumMismatch {
            tool: tool.to_string(),
            expected,
            actual,
        });
    }
    Ok(())
}

/// Downloads, checksum-verifies, and installs one tool for `target_triple`.
pub async fn install_tool(
    client: &reqwest::Client,
    manifest: &ReleaseManifest,
    tool_name: &str,
    target_triple: &str,
    install_dir: &Path,
) -> Result<InstalledTool> {
    let release = manifest
        .tools
        .get(tool_name)
        .ok_or_else(|| LocalhouseError::Install {
            tool: tool_name.to_string(),
            reason: format!(
                "tool not found in manifest (available: {})",
                list_tool_names(manifest)
            ),
        })?;

    let artifact =
        release
            .artifacts
            .get(target_triple)
            .ok_or_else(|| LocalhouseError::Install {
                tool: tool_name.to_string(),
                reason: format!("no artifact published for target '{target_triple}'"),
            })?;

    validate_download_url(&artifact.url)?;
    let resp = client.get(&artifact.url).send().await?;
    if !resp.status().is_success() {
        return Err(LocalhouseError::Install {
            tool: tool_name.to_string(),
            reason: format!("download returned HTTP {}", resp.status().as_u16()),
        });
    }
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_ARTIFACT_BYTES {
            return Err(LocalhouseError::Install {
                tool: tool_name.to_string(),
                reason: format!("artifact exceeds max allowed size ({len} bytes)"),
            });
        }
    }

    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(LocalhouseError::Install {
            tool: tool_name.to_string(),
            reason: "artifact exceeds max allowed size".to_string(),
        });
    }

    // Verify digest strictly before unpacking or writing to disk.
    verify_sha256(tool_name, &bytes, &artifact.sha256)?;

    let binary_name = release.binary.as_deref().unwrap_or(tool_name);
    let dest = match artifact.format.as_str() {
        "tar.gz" | "tgz" => extract_tar_gz_binary(tool_name, &bytes, binary_name, install_dir)?,
        "binary" => write_executable_atomic(install_dir, binary_name, &bytes)?,
        other => {
            return Err(LocalhouseError::Install {
                tool: tool_name.to_string(),
                reason: format!("unsupported artifact format '{other}'"),
            });
        }
    };

    Ok(InstalledTool {
        tool: tool_name.to_string(),
        binary: binary_name.to_string(),
        version: release.version.clone(),
        path: dest,
        sha256: artifact.sha256.to_ascii_lowercase(),
    })
}

/// Safely extracts `binary_name` from a `.tar.gz` archive, rejecting traversal and links.
pub fn extract_tar_gz_binary(
    tool_name: &str,
    archive_bytes: &[u8],
    binary_name: &str,
    dest_dir: &Path,
) -> Result<PathBuf> {
    let decoder = GzDecoder::new(archive_bytes);
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|err| LocalhouseError::ArchiveSafety {
            tool: tool_name.to_string(),
            reason: format!("failed to read tar stream: {err}"),
        })?;

    for item in entries {
        let entry = item.map_err(|err| LocalhouseError::ArchiveSafety {
            tool: tool_name.to_string(),
            reason: format!("corrupt tar entry: {err}"),
        })?;
        let entry_path = entry.path().map_err(|err| LocalhouseError::ArchiveSafety {
            tool: tool_name.to_string(),
            reason: format!("invalid tar entry path: {err}"),
        })?;

        for comp in entry_path.components() {
            if matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ) {
                return Err(LocalhouseError::ArchiveSafety {
                    tool: tool_name.to_string(),
                    reason: format!("unsafe path traversal in entry '{}'", entry_path.display()),
                });
            }
        }

        let entry_type = entry.header().entry_type();
        if matches!(entry_type, EntryType::Symlink | EntryType::Link) {
            return Err(LocalhouseError::ArchiveSafety {
                tool: tool_name.to_string(),
                reason: format!("refusing symlink/hardlink entry '{}'", entry_path.display()),
            });
        }

        if entry_type != EntryType::Regular {
            continue;
        }

        let file_name = entry_path.file_name().and_then(|n| n.to_str());
        if file_name == Some(binary_name) {
            let mut buf = Vec::new();
            entry
                .take((MAX_ARTIFACT_BYTES + 1) as u64)
                .read_to_end(&mut buf)
                .map_err(|err| LocalhouseError::ArchiveSafety {
                    tool: tool_name.to_string(),
                    reason: format!("failed extracting '{binary_name}': {err}"),
                })?;
            if buf.len() > MAX_ARTIFACT_BYTES {
                return Err(LocalhouseError::ArchiveSafety {
                    tool: tool_name.to_string(),
                    reason: format!("binary '{binary_name}' exceeds size limit"),
                });
            }
            return write_executable_atomic(dest_dir, binary_name, &buf);
        }
    }

    Err(LocalhouseError::ArchiveSafety {
        tool: tool_name.to_string(),
        reason: format!("binary '{binary_name}' not found inside archive"),
    })
}

fn write_executable_atomic(dest_dir: &Path, binary_name: &str, bytes: &[u8]) -> Result<PathBuf> {
    if binary_name.contains('/') || binary_name.contains('\\') || binary_name.contains("..") {
        return Err(LocalhouseError::ArchiveSafety {
            tool: binary_name.to_string(),
            reason: "invalid binary filename".to_string(),
        });
    }
    fs::create_dir_all(dest_dir).map_err(|source| LocalhouseError::Io {
        path: dest_dir.to_path_buf(),
        source,
    })?;
    let dest = dest_dir.join(binary_name);
    let tmp = dest_dir.join(format!(".{binary_name}.tmp.{}", std::process::id()));
    fs::write(&tmp, bytes).map_err(|source| LocalhouseError::Io {
        path: tmp.clone(),
        source,
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).map_err(|source| {
            LocalhouseError::Io {
                path: tmp.clone(),
                source,
            }
        })?;
    }

    fs::rename(&tmp, &dest).map_err(|source| LocalhouseError::Io {
        path: dest.clone(),
        source,
    })?;
    Ok(dest)
}

fn validate_download_url(raw: &str) -> Result<()> {
    let parsed = Url::parse(raw).map_err(|err| LocalhouseError::InvalidUrl {
        url: raw.to_string(),
        reason: err.to_string(),
    })?;
    match parsed.scheme() {
        "https" => Ok(()),
        "http" => {
            let host = parsed.host_str().unwrap_or("");
            if matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]") {
                Ok(())
            } else {
                Err(LocalhouseError::InvalidUrl {
                    url: raw.to_string(),
                    reason: "plaintext http:// is only allowed for loopback hosts".to_string(),
                })
            }
        }
        other => Err(LocalhouseError::InvalidUrl {
            url: raw.to_string(),
            reason: format!("unsupported URL scheme '{other}' (use https://)"),
        }),
    }
}

fn is_valid_sha256(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

fn list_tool_names(manifest: &ReleaseManifest) -> String {
    let names: Vec<&str> = manifest.tools.keys().map(String::as_str).collect();
    if names.is_empty() {
        "<none>".to_string()
    } else {
        names.join(", ")
    }
}

fn default_schema_version() -> u32 {
    1
}

fn default_format() -> String {
    "tar.gz".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use axum::Router;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tokio::net::TcpListener;

    fn build_tar_gz(name: &str, payload: &[u8]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gz);
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, name, payload)
                .expect("append entry");
            builder.finish().expect("finish tar");
        }
        gz.finish().expect("finish gz")
    }

    fn build_tar_gz_raw(name: &str, payload: &[u8]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gz);
            let mut header = tar::Header::new_gnu();
            let name_bytes = name.as_bytes();
            let raw = header.as_mut_bytes();
            raw[..100].fill(0);
            raw[..name_bytes.len()].copy_from_slice(name_bytes);
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_entry_type(EntryType::Regular);
            header.set_cksum();
            builder.append(&header, payload).expect("append raw entry");
            builder.finish().expect("finish tar");
        }
        gz.finish().expect("finish gz")
    }

    #[test]
    fn rejects_remote_plaintext_http_manifest_url() {
        let json = r#"{
            "schema_version": 1,
            "tools": {
                "zerobusd": {
                    "version": "0.2.1",
                    "artifacts": {
                        "aarch64-apple-darwin": {
                            "url": "http://example.com/zerobusd.tar.gz",
                            "sha256": "0000000000000000000000000000000000000000000000000000000000000000"
                        }
                    }
                }
            }
        }"#;
        assert!(parse_manifest(json).is_err());
    }

    #[test]
    fn rejects_path_traversal_in_archive() {
        let archive = build_tar_gz_raw("../evil/zerobusd", b"nope");
        let tmp = tempfile::tempdir().expect("tempdir");
        let err = extract_tar_gz_binary("zerobusd", &archive, "zerobusd", tmp.path())
            .expect_err("must reject traversal");
        assert!(err.to_string().contains("traversal"));
    }

    #[tokio::test]
    async fn installs_verified_tar_gz_and_rejects_bad_checksum() {
        let payload = b"#!/bin/sh\necho ok\n";
        let archive = build_tar_gz("fake-tool", payload);
        let good_sha = sha256_hex(&archive);
        let bad_sha = "0".repeat(64);

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let archive_clone = archive.clone();
        let manifest_json = format!(
            r#"{{
                "schema_version": 1,
                "tools": {{
                    "fake-tool": {{
                        "version": "0.1.0",
                        "binary": "fake-tool",
                        "artifacts": {{
                            "{triple}": {{
                                "url": "http://{addr}/fake-tool.tar.gz",
                                "sha256": "{good_sha}",
                                "format": "tar.gz"
                            }}
                        }}
                    }}
                }}
            }}"#,
            triple = current_target_triple(),
        );
        let manifest_clone = manifest_json.clone();

        let app = Router::new()
            .route("/json", get(move || async move { manifest_clone.clone() }))
            .route(
                "/fake-tool.tar.gz",
                get(move || async move { archive_clone.clone() }),
            );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let manifest = fetch_manifest(&client, &format!("http://{addr}/json"))
            .await
            .expect("fetch manifest");

        let dest = tempfile::tempdir().expect("dest");
        let installed = install_tool(
            &client,
            &manifest,
            "fake-tool",
            current_target_triple(),
            dest.path(),
        )
        .await
        .expect("install verified");
        assert_eq!(fs::read(&installed.path).expect("read bin"), payload);

        let mut bad_manifest = manifest;
        bad_manifest
            .tools
            .get_mut("fake-tool")
            .expect("tool")
            .artifacts
            .get_mut(current_target_triple())
            .expect("artifact")
            .sha256 = bad_sha;
        let err = install_tool(
            &client,
            &bad_manifest,
            "fake-tool",
            current_target_triple(),
            dest.path(),
        )
        .await
        .expect_err("checksum mismatch");
        assert!(matches!(err, LocalhouseError::ChecksumMismatch { .. }));

        server.abort();
    }
}

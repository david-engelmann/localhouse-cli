//! Offline end-to-end integration tests for the `localhouse` CLI binary.

use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

use localhouse_core::config::{LocalhouseConfig, Preset, ServiceConfig};
use localhouse_core::ports::pick_free_port;
use localhouse_core::process::is_pid_alive;
use localhouse_core::state::load_state;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_localhouse")
}

fn write_mock_server_script(dir: &Path) -> std::path::PathBuf {
    let script = dir.join("mock_svc.py");
    let fake_token = format!("dapi{}", "0123456789abcdef");
    let body = format!(
        r#"import http.server, os, signal, sys

port = int(sys.argv[1])
label = sys.argv[2]

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{{"status":"ok"}}')
    def log_message(self, format, *args):
        pass

server = http.server.HTTPServer(("127.0.0.1", port), Handler)

def handle_term(signum, frame):
    sys.stdout.write(f"{{label}} received SIGTERM\n")
    sys.stdout.flush()
    os._exit(0)

signal.signal(signal.SIGTERM, handle_term)
sys.stdout.write(f"{{label}} booting token={fake_token}\n")
sys.stdout.flush()
server.serve_forever()
"#
    );
    fs::write(&script, body).expect("write mock script");
    script
}

fn mock_service_config(script: &Path, port: u16, label: &str) -> ServiceConfig {
    ServiceConfig {
        enabled: true,
        binary: "python3".to_string(),
        port,
        grpc_port: None,
        health_url: format!("http://127.0.0.1:{port}/healthz"),
        args: vec![
            script.display().to_string(),
            port.to_string(),
            label.to_string(),
        ],
        env: BTreeMap::new(),
        readiness_timeout_secs: 10,
        shutdown_timeout_secs: 3,
    }
}

#[tokio::test]
async fn end_to_end_up_status_exec_scrub_and_down_leaves_zero_orphans() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cfg_path = tmp.path().join("localhouse.toml");
    let script = write_mock_server_script(tmp.path());

    // Verify `localhouse init` scaffolds config and directories cleanly.
    let init = Command::new(bin())
        .args(["init", "--preset", "ci", "--out"])
        .arg(&cfg_path)
        .output()
        .expect("run init");
    assert!(init.status.success(), "init failed: {:?}", init);
    assert!(tmp.path().join(".localhouse/data/delta").is_dir());
    assert!(tmp.path().join(".localhouse/data/iceberg").is_dir());

    let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
    cfg.workspace.console_port = pick_free_port("127.0.0.1").expect("console port");
    cfg.auth.port = pick_free_port("127.0.0.1").expect("auth port");
    cfg.auth.issuer = format!("http://127.0.0.1:{}/oidc/v1", cfg.auth.port);

    let zb_port = pick_free_port("127.0.0.1").expect("zb port");
    let sql_port = pick_free_port("127.0.0.1").expect("sql port");
    cfg.services.insert(
        "zerobus".to_string(),
        mock_service_config(&script, zb_port, "zerobus"),
    );
    cfg.services.insert(
        "sqlhouse".to_string(),
        mock_service_config(&script, sql_port, "sqlhouse"),
    );
    fs::write(&cfg_path, cfg.to_toml_string().expect("serialize")).expect("write cfg");

    // Start detached stack.
    let up = Command::new(bin())
        .args(["up", "--config"])
        .arg(&cfg_path)
        .arg("--detach")
        .output()
        .expect("run up");
    assert!(
        up.status.success(),
        "up failed: stdout={} stderr={}",
        String::from_utf8_lossy(&up.stdout),
        String::from_utf8_lossy(&up.stderr)
    );

    let state_path = tmp.path().join(".localhouse/state.json");
    let state = load_state(&state_path)
        .expect("load state")
        .expect("state exists");
    let supervisor_pid = state.console_pid.expect("supervisor pid");
    let zb_pid = state.services["zerobus"].pid.expect("zb pid");
    let sql_pid = state.services["sqlhouse"].pid.expect("sql pid");
    assert!(is_pid_alive(supervisor_pid));
    assert!(is_pid_alive(zb_pid));
    assert!(is_pid_alive(sql_pid));

    // Verify console /api/v1/status and scrubbed /api/v1/logs.
    let client = reqwest::Client::new();
    let status_resp: serde_json::Value = client
        .get(format!("{}/api/v1/status", cfg.console_url()))
        .send()
        .await
        .expect("console status")
        .json()
        .await
        .expect("status json");
    assert_eq!(status_resp["ready"], true);
    assert_eq!(status_resp["services"]["zerobus"]["status"], "ready");

    let fake_token = format!("dapi{}", "0123456789abcdef");
    let logs_text = client
        .get(format!("{}/api/v1/logs", cfg.console_url()))
        .send()
        .await
        .expect("console logs")
        .text()
        .await
        .expect("logs text");
    assert!(!logs_text.contains(&fake_token));
    assert!(logs_text.contains("[REDACTED_DAPI_TOKEN]"));

    // Verify `localhouse status --json` succeeds with exit 0.
    let st = Command::new(bin())
        .args(["status", "--config"])
        .arg(&cfg_path)
        .arg("--json")
        .output()
        .expect("run status");
    assert_eq!(st.status.code(), Some(0));
    let st_json: serde_json::Value = serde_json::from_slice(&st.stdout).expect("status json");
    assert_eq!(st_json["healthy"], true);

    // Verify `localhouse exec` injects synthetic local environment variables.
    let exec = Command::new(bin())
        .args(["exec", "--config"])
        .arg(&cfg_path)
        .args([
            "--",
            "python3",
            "-c",
            "import json,os; print(json.dumps({k:os.environ.get(k) for k in ['ZEROBUS_ENDPOINT','UNITY_CATALOG_URL','DATABRICKS_HOST','DATABRICKS_TOKEN','OPENSHARING_PROFILE','LOCALHOUSE_DATA_DIR','LOCALHOUSE_CONSOLE_URL']}))",
        ])
        .output()
        .expect("run exec");
    assert!(exec.status.success());
    let env_json: serde_json::Value = serde_json::from_slice(&exec.stdout).expect("env json");
    assert_eq!(
        env_json["DATABRICKS_TOKEN"],
        "localhouse-dev-only-synthetic-token"
    );
    assert_eq!(
        env_json["DATABRICKS_HOST"],
        format!("http://127.0.0.1:{zb_port}")
    );
    assert!(env_json["OPENSHARING_PROFILE"]
        .as_str()
        .expect("profile")
        .ends_with("opensharing.share"));

    // Stop cleanly and verify zero orphan processes remain.
    let down = Command::new(bin())
        .args(["down", "--config"])
        .arg(&cfg_path)
        .output()
        .expect("run down");
    assert!(
        down.status.success(),
        "down failed: stdout={} stderr={}",
        String::from_utf8_lossy(&down.stdout),
        String::from_utf8_lossy(&down.stderr)
    );
    assert!(!state_path.exists());
    assert!(!is_pid_alive(supervisor_pid));
    assert!(!is_pid_alive(zb_pid));
    assert!(!is_pid_alive(sql_pid));
}

#[test]
fn failing_service_rolls_back_and_cleans_up_state() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cfg_path = tmp.path().join("localhouse.toml");
    let script = write_mock_server_script(tmp.path());

    let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
    cfg.workspace.console_port = pick_free_port("127.0.0.1").expect("console port");
    cfg.auth.port = pick_free_port("127.0.0.1").expect("auth port");
    cfg.auth.issuer = format!("http://127.0.0.1:{}/oidc/v1", cfg.auth.port);
    let ok_port = pick_free_port("127.0.0.1").expect("ok port");
    let bad_port = pick_free_port("127.0.0.1").expect("bad port");

    // `sqlhouse` starts cleanly, then `zerobus` exits immediately with code 1.
    cfg.services.insert(
        "sqlhouse".to_string(),
        mock_service_config(&script, ok_port, "sqlhouse"),
    );
    cfg.services.insert(
        "zerobus".to_string(),
        ServiceConfig {
            enabled: true,
            binary: "python3".to_string(),
            port: bad_port,
            grpc_port: None,
            health_url: format!("http://127.0.0.1:{bad_port}/healthz"),
            args: vec!["-c".to_string(), "import sys; sys.exit(1)".to_string()],
            env: BTreeMap::new(),
            readiness_timeout_secs: 5,
            shutdown_timeout_secs: 2,
        },
    );
    fs::write(&cfg_path, cfg.to_toml_string().expect("serialize")).expect("write cfg");

    let up = Command::new(bin())
        .args(["up", "--config"])
        .arg(&cfg_path)
        .output()
        .expect("run up");
    assert_eq!(up.status.code(), Some(1));
    assert!(!tmp.path().join(".localhouse/state.json").exists());
    // Port used by sqlhouse must be free again (process rolled back cleanly).
    assert!(TcpListener::bind(("127.0.0.1", ok_port)).is_ok());
}

#[test]
fn doctor_reports_port_conflict_with_exit_code_3_and_ci_action_emits_workflow() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cfg_path = tmp.path().join("localhouse.toml");
    let held = TcpListener::bind("127.0.0.1:0").expect("hold port");
    let held_port = held.local_addr().expect("addr").port();

    let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
    cfg.workspace.console_port = held_port;
    fs::write(&cfg_path, cfg.to_toml_string().expect("serialize")).expect("write cfg");

    let doctor = Command::new(bin())
        .args(["doctor", "--config"])
        .arg(&cfg_path)
        .arg("--json")
        .output()
        .expect("run doctor");
    assert_eq!(doctor.status.code(), Some(3));
    let json: serde_json::Value = serde_json::from_slice(&doctor.stdout).expect("doctor json");
    assert_eq!(json["ok"], false);

    let wf = tmp.path().join(".github/workflows/localhouse-ci.yml");
    let ci = Command::new(bin())
        .args(["ci-action", "--services", "zerobus,sqlhouse", "--out"])
        .arg(&wf)
        .output()
        .expect("run ci-action");
    assert_eq!(ci.status.code(), Some(0));
    let yaml = fs::read_to_string(&wf).expect("read workflow");
    assert!(yaml.contains("--only zerobus,sqlhouse"));
    assert!(!yaml.contains("secrets."));
}

#[tokio::test]
async fn cli_install_verifies_sha256_and_rejects_mismatch() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin_dir = tmp.path().join("bin");
    let script = tmp.path().join("manifest_srv.py");
    let target = localhouse_core::manifest::current_target_triple();
    let srv_body = format!(
        r##"import hashlib, http.server, io, json, os, signal, sys, tarfile

payload = b"#!/bin/sh\necho mock-ok\n"
buf = io.BytesIO()
with tarfile.open(fileobj=buf, mode="w:gz") as tf:
    info = tarfile.TarInfo("mock-tool")
    info.size = len(payload)
    info.mode = 0o755
    tf.addfile(info, io.BytesIO(payload))
archive = buf.getvalue()
good_sha = hashlib.sha256(archive).hexdigest()
bad_sha = "0" * 64
target = "{target}"

server = http.server.HTTPServer(("127.0.0.1", 0), None)
port = server.server_address[1]

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/json":
            doc = {{
                "schema_version": 1,
                "tools": {{
                    "mock-tool": {{
                        "version": "0.1.0",
                        "binary": "mock-tool",
                        "artifacts": {{
                            target: {{
                                "url": f"http://127.0.0.1:{{port}}/mock-tool.tar.gz",
                                "sha256": good_sha,
                                "format": "tar.gz",
                            }}
                        }},
                    }}
                }},
            }}
            data = json.dumps(doc).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        elif self.path == "/bad/json":
            doc = {{
                "schema_version": 1,
                "tools": {{
                    "mock-tool": {{
                        "version": "0.1.0",
                        "binary": "mock-tool",
                        "artifacts": {{
                            target: {{
                                "url": f"http://127.0.0.1:{{port}}/mock-tool.tar.gz",
                                "sha256": bad_sha,
                                "format": "tar.gz",
                            }}
                        }},
                    }}
                }},
            }}
            data = json.dumps(doc).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        elif self.path == "/mock-tool.tar.gz":
            self.send_response(200)
            self.send_header("Content-Type", "application/gzip")
            self.send_header("Content-Length", str(len(archive)))
            self.end_headers()
            self.wfile.write(archive)
        else:
            self.send_response(404)
            self.end_headers()
    def log_message(self, format, *args):
        pass

server.RequestHandlerClass = Handler
signal.signal(signal.SIGTERM, lambda s, f: os._exit(0))
print(port, flush=True)
server.serve_forever()
"##
    );
    fs::write(&script, srv_body).expect("write manifest server");

    let mut srv = Command::new("python3")
        .arg(&script)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn manifest server");

    let port: u16 = {
        use std::io::BufRead;
        let stdout = srv.stdout.as_mut().expect("stdout");
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        reader.read_line(&mut line).expect("read port line");
        line.trim().parse().expect("parse port")
    };

    let good_install = Command::new(bin())
        .args([
            "install",
            "mock-tool",
            "--manifest-url",
            &format!("http://127.0.0.1:{port}/json"),
            "--bin-dir",
        ])
        .arg(&bin_dir)
        .output()
        .expect("run good install");
    assert_eq!(
        good_install.status.code(),
        Some(0),
        "install failed: stderr={}",
        String::from_utf8_lossy(&good_install.stderr)
    );
    let installed_path = bin_dir.join("mock-tool");
    assert!(installed_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&installed_path)
            .expect("metadata")
            .permissions()
            .mode();
        assert!(mode & 0o111 != 0, "installed binary must be executable");
    }

    let bad_bin_dir = tmp.path().join("bad-bin");
    let bad_install = Command::new(bin())
        .args([
            "install",
            "mock-tool",
            "--manifest-url",
            &format!("http://127.0.0.1:{port}/bad/json"),
            "--bin-dir",
        ])
        .arg(&bad_bin_dir)
        .output()
        .expect("run bad install");
    assert_eq!(bad_install.status.code(), Some(1));
    assert!(
        !bad_bin_dir.join("mock-tool").exists(),
        "mismatched SHA-256 binary must not be installed"
    );

    let _ = srv.kill();
    let _ = srv.wait();
}

#[test]
fn up_only_starts_selected_service_subset() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cfg_path = tmp.path().join("localhouse.toml");
    let script = write_mock_server_script(tmp.path());

    let mut cfg = LocalhouseConfig::for_preset(Preset::Ci);
    cfg.workspace.console_port = pick_free_port("127.0.0.1").expect("console port");
    cfg.auth.port = pick_free_port("127.0.0.1").expect("auth port");
    cfg.auth.issuer = format!("http://127.0.0.1:{}/oidc/v1", cfg.auth.port);

    let zb_port = pick_free_port("127.0.0.1").expect("zb port");
    let sql_port = pick_free_port("127.0.0.1").expect("sql port");
    cfg.services.insert(
        "zerobus".to_string(),
        mock_service_config(&script, zb_port, "zerobus"),
    );
    cfg.services.insert(
        "sqlhouse".to_string(),
        mock_service_config(&script, sql_port, "sqlhouse"),
    );
    fs::write(&cfg_path, cfg.to_toml_string().expect("serialize")).expect("write cfg");

    let up = Command::new(bin())
        .args(["up", "--config"])
        .arg(&cfg_path)
        .args(["--only", "zerobus", "--detach"])
        .output()
        .expect("run up --only");
    assert!(
        up.status.success(),
        "up --only failed: stderr={}",
        String::from_utf8_lossy(&up.stderr)
    );

    let state_path = tmp.path().join(".localhouse/state.json");
    let state = load_state(&state_path)
        .expect("load state")
        .expect("state exists");
    assert!(state.services.contains_key("zerobus"));
    assert!(!state.services.contains_key("sqlhouse"));
    let zb_pid = state.services["zerobus"].pid.expect("zb pid");
    let sup_pid = state.console_pid.expect("sup pid");

    // `sqlhouse` was excluded so its port must remain unbound.
    assert!(TcpListener::bind(("127.0.0.1", sql_port)).is_ok());

    let down = Command::new(bin())
        .args(["down", "--config"])
        .arg(&cfg_path)
        .output()
        .expect("run down");
    assert!(down.status.success());
    assert!(!state_path.exists());
    assert!(!is_pid_alive(sup_pid));
    assert!(!is_pid_alive(zb_pid));
}

#[test]
fn cli_help_exit_codes_and_exec_propagation() {
    let help = Command::new(bin())
        .arg("--help")
        .output()
        .expect("run --help");
    assert_eq!(help.status.code(), Some(0));
    let help_text = String::from_utf8_lossy(&help.stdout);
    for expected in [
        "EXIT CODES:",
        "0  Success",
        "1  Runtime",
        "2  Invalid CLI",
        "3  Doctor/health",
    ] {
        assert!(
            help_text.contains(expected),
            "missing '{expected}' in --help output"
        );
    }

    let bad_flag = Command::new(bin())
        .arg("--definitely-invalid-flag")
        .output()
        .expect("run invalid flag");
    assert_eq!(bad_flag.status.code(), Some(2));

    let exec_code = Command::new(bin())
        .args(["exec", "--", "sh", "-c", "exit 42"])
        .output()
        .expect("run exec exit 42");
    assert_eq!(exec_code.status.code(), Some(42));
}

#[test]
fn example_localhouse_toml_parses_and_validates() {
    let example =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/localhouse.toml");
    let cfg = LocalhouseConfig::load_file(&example).expect("load examples/localhouse.toml");
    assert_eq!(cfg.workspace.catalog, "main");
    assert!(cfg.services.contains_key("zerobus"));
    assert!(cfg.services.contains_key("opensharing"));
    assert!(cfg.services.contains_key("sqlhouse"));
    assert!(cfg.services.contains_key("vectorhouse"));
}

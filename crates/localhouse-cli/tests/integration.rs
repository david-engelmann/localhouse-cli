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

//! `localhouse` CLI entrypoint — single-command orchestrator for the `localhouse.dev` suite.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use localhouse_console::{start_console_server, ConsoleState};
use localhouse_core::auth::build_local_env;
use localhouse_core::ci_action::render_ci_action;
use localhouse_core::config::{
    workspace_dir_for_config, LocalhouseConfig, Preset, DEFAULT_CONFIG_FILE,
};
use localhouse_core::doctor::{run_doctor, ToolKind};
use localhouse_core::error::{ExitStatusCode, LocalhouseError, Result};
use localhouse_core::logs::{LogBuffer, LogStream};
use localhouse_core::manifest::{
    current_target_triple, default_install_dir, fetch_manifest, install_tool, DEFAULT_MANIFEST_URL,
};
use localhouse_core::orchestrator::{Orchestrator, StartOptions};
use localhouse_core::ports::{check_ports, collect_port_claims};
use localhouse_core::process::{is_pid_alive, terminate_pid};
use localhouse_core::scrub::scrub_secrets;
use localhouse_core::state::{dir_usage, load_state, remove_state, DirUsage, ServiceStatus};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "localhouse",
    version,
    about = "Single-command offline orchestrator for the localhouse.dev suite",
    after_long_help = "\
EXIT CODES:
  0  Success
  1  Runtime, config, port conflict, or service readiness failure
  2  Invalid CLI syntax or missing required arguments
  3  Doctor/health verification or secret-leak audit failure"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scaffold localhouse.toml and the shared .localhouse/data directory layout.
    Init(InitArgs),
    /// Boot enabled services with port checks, readiness probes, and the local console.
    Up(UpArgs),
    /// Gracefully stop managed services (SIGTERM -> wait -> SIGKILL) and clean up state.
    Down(DownArgs),
    /// Inspect live service health, PIDs, port map, and shared data dir usage.
    Status(StatusArgs),
    /// Verify installed suite binaries, versions, port availability, and optional Docker/DuckDB.
    Doctor(DoctorArgs),
    /// Download and install SHA-256-verified release binaries from get.localhouse.dev/json.
    Install(InstallArgs),
    /// Execute a command with synthetic localhouse environment variables injected.
    Exec(ExecArgs),
    /// Emit a drop-in zero-credential GitHub Actions workflow.
    CiAction(CiActionArgs),
    /// Internal detached supervisor entrypoint invoked by `localhouse up --detach`.
    #[command(name = "__supervise", hide = true)]
    Supervise(UpArgs),
}

#[derive(Args)]
struct InitArgs {
    /// Configuration preset profile (`full`, `ingest`, `sql`, `ci`).
    #[arg(long, default_value = "full")]
    preset: String,
    /// Output path for the scaffolded TOML config file.
    #[arg(long, default_value = DEFAULT_CONFIG_FILE)]
    out: PathBuf,
    /// Overwrite an existing configuration file.
    #[arg(long, default_value_t = false)]
    force: bool,
}

#[derive(Args, Clone)]
struct UpArgs {
    /// Path to `localhouse.toml`.
    #[arg(long, default_value = DEFAULT_CONFIG_FILE)]
    config: PathBuf,
    /// Run supervisor in the background and return once services are ready.
    #[arg(long, default_value_t = false)]
    detach: bool,
    /// Comma-separated subset of services to start (e.g. `zerobus,opensharing`).
    #[arg(long)]
    only: Option<String>,
    /// Disable the embedded web console.
    #[arg(long, default_value_t = false)]
    no_console: bool,
    /// Override the embedded web console port.
    #[arg(long)]
    console_port: Option<u16>,
    /// Override per-service readiness timeout (seconds).
    #[arg(long)]
    ready_timeout: Option<u64>,
}

#[derive(Args)]
struct DownArgs {
    /// Path to `localhouse.toml`.
    #[arg(long, default_value = DEFAULT_CONFIG_FILE)]
    config: PathBuf,
    /// Maximum seconds to wait for graceful SIGTERM shutdown before SIGKILL.
    #[arg(long, default_value_t = 5)]
    timeout: u64,
}

#[derive(Args)]
struct StatusArgs {
    /// Path to `localhouse.toml`.
    #[arg(long, default_value = DEFAULT_CONFIG_FILE)]
    config: PathBuf,
    /// Output machine-readable JSON.
    #[arg(long, default_value_t = false)]
    json: bool,
}

#[derive(Args)]
struct DoctorArgs {
    /// Path to `localhouse.toml`.
    #[arg(long, default_value = DEFAULT_CONFIG_FILE)]
    config: PathBuf,
    /// Output machine-readable JSON.
    #[arg(long, default_value_t = false)]
    json: bool,
    /// Exit with code 3 if any suite daemon binary is missing.
    #[arg(long, default_value_t = false)]
    strict: bool,
}

#[derive(Args)]
struct InstallArgs {
    /// Tool name to install, or `all` for every tool published for this platform.
    #[arg(default_value = "all")]
    tool: String,
    /// Release manifest URL (default: <https://get.localhouse.dev/json>).
    #[arg(long, default_value = DEFAULT_MANIFEST_URL)]
    manifest_url: String,
    /// Target directory for installed binaries (defaults to $LOCALHOUSE_BIN_DIR or ~/.local/bin).
    #[arg(long)]
    bin_dir: Option<PathBuf>,
}

#[derive(Args)]
struct ExecArgs {
    /// Path to `localhouse.toml`.
    #[arg(long, default_value = DEFAULT_CONFIG_FILE)]
    config: PathBuf,
    /// Command and arguments to execute after `--`.
    #[arg(last = true, required = true)]
    cmd: Vec<String>,
}

#[derive(Args)]
struct CiActionArgs {
    /// Comma-separated services to install and start in the generated workflow.
    #[arg(long, default_value = "zerobus,sqlhouse")]
    services: String,
    /// Output workflow file path.
    #[arg(long, default_value = ".github/workflows/localhouse-ci.yml")]
    out: PathBuf,
    /// Overwrite an existing workflow file.
    #[arg(long, default_value_t = false)]
    force: bool,
}

#[tokio::main]
async fn main() -> ExitCode {
    init_tracing();
    let cli = Cli::parse();

    match dispatch(cli.command).await {
        Ok(code) => ExitCode::from(code.as_u8()),
        Err(err) => {
            eprintln!("error: {}", scrub_secrets(&err.to_string()));
            ExitCode::from(err.exit_code().as_u8())
        }
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}

async fn dispatch(command: Commands) -> Result<ExitStatusCode> {
    match command {
        Commands::Init(args) => cmd_init(args),
        Commands::Up(args) => {
            if args.detach {
                cmd_up_detached(args).await
            } else {
                cmd_supervise(args, true).await
            }
        }
        Commands::Supervise(args) => cmd_supervise(args, false).await,
        Commands::Down(args) => cmd_down(args).await,
        Commands::Status(args) => cmd_status(args).await,
        Commands::Doctor(args) => cmd_doctor(args),
        Commands::Install(args) => cmd_install(args).await,
        Commands::Exec(args) => cmd_exec(args),
        Commands::CiAction(args) => cmd_ci_action(args),
    }
}

fn cmd_init(args: InitArgs) -> Result<ExitStatusCode> {
    let preset = Preset::parse(&args.preset)?;
    if args.out.exists() && !args.force {
        return Err(LocalhouseError::AlreadyExists(args.out));
    }

    if let Some(parent) = args.out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| LocalhouseError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    let cfg = LocalhouseConfig::for_preset(preset);
    let toml_text = cfg.to_toml_string()?;
    fs::write(&args.out, toml_text.as_bytes()).map_err(|source| LocalhouseError::Io {
        path: args.out.clone(),
        source,
    })?;

    let workspace_dir = workspace_dir_for_config(&args.out);
    let layout = cfg.ensure_layout(&workspace_dir)?;

    println!(
        "Initialized localhouse workspace (preset={})\n  config:   {}\n  data_dir: {}\n  next:     localhouse doctor && localhouse up --config {}",
        preset.as_str(),
        args.out.display(),
        layout.data_dir.display(),
        args.out.display()
    );
    Ok(ExitStatusCode::Success)
}

fn load_and_prepare_up_config(args: &UpArgs) -> Result<(LocalhouseConfig, PathBuf)> {
    let mut cfg = LocalhouseConfig::load_file(&args.config)?;
    if let Some(only_csv) = &args.only {
        let items: Vec<String> = only_csv
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        cfg.apply_only_filter(&items)?;
    }
    if let Some(port) = args.console_port {
        cfg.workspace.console_port = port;
    }
    cfg.validate()?;
    let workspace_dir = workspace_dir_for_config(&args.config);
    Ok((cfg, workspace_dir))
}

async fn cmd_up_detached(args: UpArgs) -> Result<ExitStatusCode> {
    let (cfg, workspace_dir) = load_and_prepare_up_config(&args)?;
    let layout = cfg.ensure_layout(&workspace_dir)?;

    if let Some(existing) = load_state(&layout.state_file)? {
        if existing.console_pid.is_some_and(is_pid_alive) {
            return Err(LocalhouseError::State(format!(
                "localhouse appears to already be running (pid {:?}); run `localhouse down --config {}` first",
                existing.console_pid,
                args.config.display()
            )));
        }
        let _ = remove_state(&layout.state_file);
    }

    // Fail fast on port conflicts before spawning the detached supervisor.
    check_ports(&collect_port_claims(&cfg, !args.no_console))?;

    let log_path = layout
        .state_file
        .parent()
        .unwrap_or(&layout.workspace_dir)
        .join("orchestrator.log");
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent).map_err(|source| LocalhouseError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let log_file = fs::File::create(&log_path).map_err(|source| LocalhouseError::Io {
        path: log_path.clone(),
        source,
    })?;
    let log_err = log_file.try_clone().map_err(|source| LocalhouseError::Io {
        path: log_path.clone(),
        source,
    })?;

    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("__supervise")
        .arg("--config")
        .arg(&args.config)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));

    if let Some(only) = &args.only {
        cmd.arg("--only").arg(only);
    }
    if args.no_console {
        cmd.arg("--no-console");
    }
    if let Some(port) = args.console_port {
        cmd.arg("--console-port").arg(port.to_string());
    }
    if let Some(timeout) = args.ready_timeout {
        cmd.arg("--ready-timeout").arg(timeout.to_string());
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd
        .spawn()
        .map_err(|source| LocalhouseError::ServiceSpawn {
            service: "orchestrator".to_string(),
            binary: "localhouse".to_string(),
            source,
        })?;
    let supervisor_pid = child.id();

    let enabled_count = cfg.services.values().filter(|s| s.enabled).count();
    let max_wait_secs = args.ready_timeout.map_or_else(
        || {
            cfg.services
                .values()
                .filter(|s| s.enabled)
                .map(|s| s.readiness_timeout_secs)
                .sum::<u64>()
                .saturating_add(10)
        },
        |per_svc| {
            per_svc
                .saturating_mul(enabled_count.max(1) as u64)
                .saturating_add(10)
        },
    );
    let deadline = Instant::now() + Duration::from_secs(max_wait_secs);
    let client = reqwest::Client::new();

    loop {
        if let Some(status) = child.try_wait()? {
            let tail = read_log_tail(&log_path, 20);
            let _ = remove_state(&layout.state_file);
            return Err(LocalhouseError::ReadinessTimeout {
                service: "orchestrator".to_string(),
                reason: format!("detached supervisor exited early with {status}\n{tail}"),
            });
        }

        if let Ok(Some(state)) = load_state(&layout.state_file) {
            let all_ready = state
                .services
                .values()
                .all(|s| s.status == ServiceStatus::Ready);
            let console_ok = if args.no_console {
                true
            } else {
                client
                    .get(format!("{}/readyz", cfg.console_url()))
                    .timeout(Duration::from_secs(1))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
            };
            if all_ready && console_ok {
                println!(
                    "localhouse started (detached, pid={supervisor_pid})\n  services: {} ready\n  data_dir: {}\n  env_file: {}",
                    state.services.len(),
                    state.data_dir,
                    layout.env_file.display()
                );
                if let Some(console_url) = state.console_url {
                    println!("  console:  {console_url}");
                }
                if let Some(auth_url) = state.auth_url {
                    println!("  auth:     {auth_url}/oidc/v1/token");
                }
                println!("  logs:     {}", log_path.display());
                return Ok(ExitStatusCode::Success);
            }
        }

        if Instant::now() >= deadline {
            let _ = terminate_pid(
                supervisor_pid,
                Some(supervisor_pid as i32),
                Duration::from_secs(5),
            )
            .await;
            let _ = remove_state(&layout.state_file);
            let tail = read_log_tail(&log_path, 20);
            return Err(LocalhouseError::ReadinessTimeout {
                service: "orchestrator".to_string(),
                reason: format!(
                    "timed out after {max_wait_secs}s waiting for detached stack\n{tail}"
                ),
            });
        }

        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn cmd_supervise(args: UpArgs, interactive_banner: bool) -> Result<ExitStatusCode> {
    let (cfg, workspace_dir) = load_and_prepare_up_config(&args)?;
    let logs = LogBuffer::default();
    let ready_flag = Arc::new(AtomicBool::new(false));

    let orchestrator = Orchestrator::start(
        cfg.clone(),
        StartOptions {
            config_path: args.config.clone(),
            workspace_dir: workspace_dir.clone(),
            include_console: !args.no_console,
            ready_timeout_override: args.ready_timeout,
        },
        logs.clone(),
    )
    .await?;

    let console_handle = if args.no_console {
        None
    } else {
        let console_state = ConsoleState {
            started_at: Instant::now(),
            config: Arc::new(cfg.clone()),
            workspace_dir,
            data_dir: orchestrator.layout.data_dir.clone(),
            services: orchestrator.services.clone(),
            logs: logs.clone(),
            auth_url: orchestrator.auth_url.clone(),
            ready: ready_flag.clone(),
        };
        match start_console_server(console_state).await {
            Ok(h) => {
                logs.push(
                    "console",
                    LogStream::Orchestrator,
                    &format!("embedded console listening on {}", h.url),
                );
                Some(h)
            }
            Err(err) => {
                let _ = orchestrator.shutdown().await;
                return Err(err);
            }
        }
    };

    ready_flag.store(true, Ordering::Release);
    orchestrator.persist_state(!args.no_console, Some(std::process::id()))?;

    if interactive_banner {
        println!(
            "localhouse is ready (catalog={})\n  data_dir: {}\n  env_file: {}",
            cfg.workspace.catalog,
            orchestrator.layout.data_dir.display(),
            orchestrator.layout.env_file.display()
        );
        if let Some(h) = &console_handle {
            println!("  console:  {}", h.url);
        }
        if let Some(auth_url) = &orchestrator.auth_url {
            println!("  auth:     {auth_url}/oidc/v1/token");
        }
        println!("Press Ctrl+C or run `localhouse down` to stop cleanly.");
    }

    wait_for_shutdown_signal().await;

    ready_flag.store(false, Ordering::Release);
    if let Some(h) = console_handle {
        h.shutdown().await;
    }
    orchestrator.shutdown().await?;
    Ok(ExitStatusCode::Success)
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn cmd_down(args: DownArgs) -> Result<ExitStatusCode> {
    let cfg = LocalhouseConfig::load_or_default(&args.config)?;
    let workspace_dir = workspace_dir_for_config(&args.config);
    let layout = cfg.resolve_layout(&workspace_dir);
    let timeout = Duration::from_secs(args.timeout.max(1));

    let Some(state) = load_state(&layout.state_file)? else {
        println!(
            "No active localhouse stack found at {}",
            layout.state_file.display()
        );
        return Ok(ExitStatusCode::Success);
    };

    let mut stopped_count = 0usize;
    if let Some(supervisor_pid) = state.console_pid {
        if is_pid_alive(supervisor_pid)
            && supervisor_pid != std::process::id()
            && terminate_pid(supervisor_pid, None, timeout).await?
        {
            stopped_count += 1;
        }
    }

    // Ensure no orphaned child daemons remain even if the supervisor died unexpectedly.
    for (name, svc) in &state.services {
        if let Some(pid) = svc.pid {
            if is_pid_alive(pid) {
                println!("cleaning up remaining service '{name}' (pid {pid})...");
                if terminate_pid(pid, svc.pgid, timeout).await? {
                    stopped_count += 1;
                }
            }
        }
    }

    remove_state(&layout.state_file)?;
    println!("localhouse stopped cleanly (signals handled: {stopped_count})");
    Ok(ExitStatusCode::Success)
}

async fn cmd_status(args: StatusArgs) -> Result<ExitStatusCode> {
    let cfg = LocalhouseConfig::load_or_default(&args.config)?;
    let workspace_dir = workspace_dir_for_config(&args.config);
    let layout = cfg.resolve_layout(&workspace_dir);
    let usage = dir_usage(&layout.data_dir);

    let Some(state) = load_state(&layout.state_file)? else {
        if args.json {
            let payload = serde_json::json!({
                "running": false,
                "data_dir": layout.data_dir.display().to_string(),
                "data_dir_usage": usage,
                "services": {},
            });
            println!("{}", serde_json::to_string_pretty(&payload)?);
        } else {
            println!(
                "localhouse is stopped (data_dir: {}, {} bytes)",
                layout.data_dir.display(),
                usage.bytes
            );
        }
        return Ok(ExitStatusCode::Success);
    };

    let client = reqwest::Client::new();
    let mut service_reports = Vec::new();
    let mut healthy = true;

    for (name, svc) in &state.services {
        let alive = svc.pid.is_some_and(is_pid_alive);
        let probe_ok = client
            .get(&svc.health_url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if !alive || !probe_ok {
            healthy = false;
        }
        service_reports.push(serde_json::json!({
            "name": name,
            "binary": svc.binary,
            "pid": svc.pid,
            "alive": alive,
            "healthy": probe_ok,
            "port": svc.port,
            "grpc_port": svc.grpc_port,
            "health_url": svc.health_url,
            "started_at": svc.started_at,
        }));
    }

    let supervisor_alive = state.console_pid.is_some_and(is_pid_alive);
    if !supervisor_alive {
        healthy = false;
    }

    if args.json {
        let payload = serde_json::json!({
            "running": supervisor_alive,
            "healthy": healthy,
            "console_url": state.console_url,
            "console_pid": state.console_pid,
            "auth_url": state.auth_url,
            "catalog": state.catalog,
            "data_dir": state.data_dir,
            "data_dir_usage": DirUsage { bytes: usage.bytes, files: usage.files },
            "started_at": state.started_at,
            "services": service_reports,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "localhouse: {} (catalog={}, data_dir={}, {} bytes, {} files)",
            if healthy { "healthy" } else { "degraded" },
            state.catalog,
            state.data_dir,
            usage.bytes,
            usage.files
        );
        if let Some(url) = &state.console_url {
            println!("  console: {url} (pid={})", state.console_pid.unwrap_or(0));
        }
        if let Some(auth) = &state.auth_url {
            println!("  auth:    {auth}/oidc/v1/token");
        }
        for svc in &service_reports {
            println!(
                "  - {:12} pid={:<7} port={:<5} alive={} healthy={}",
                svc["name"].as_str().unwrap_or(""),
                svc["pid"].as_u64().unwrap_or(0),
                svc["port"].as_u64().unwrap_or(0),
                svc["alive"],
                svc["healthy"]
            );
        }
    }

    if healthy {
        Ok(ExitStatusCode::Success)
    } else {
        Ok(ExitStatusCode::VerificationFailure)
    }
}

fn cmd_doctor(args: DoctorArgs) -> Result<ExitStatusCode> {
    let cfg = LocalhouseConfig::load_or_default(&args.config)?;
    let workspace_dir = workspace_dir_for_config(&args.config);
    let report = run_doctor(&cfg, &workspace_dir);

    let missing_daemon = report
        .tools
        .iter()
        .any(|t| t.kind == ToolKind::Daemon && !t.found);
    let passed = report.ok && (!args.strict || !missing_daemon);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "localhouse doctor ({}/{}, target={})",
            report.os, report.arch, report.target
        );
        println!("Binaries:");
        for tool in &report.tools {
            let status = if tool.found { "OK" } else { "MISSING" };
            let detail = tool
                .version
                .as_deref()
                .or(tool.path.as_deref())
                .unwrap_or("-");
            println!(
                "  [{status:7}] {:16} ({:?})  {detail}",
                tool.binary, tool.kind
            );
            if !tool.found {
                if let Some(cmd) = &tool.install_cmd {
                    println!("            install: {cmd}");
                }
            }
        }
        println!("Ports:");
        for p in &report.ports {
            let status = if p.available { "FREE" } else { "IN USE" };
            println!(
                "  [{status:6}] {:12} {}:{} ({})",
                p.owner, p.bind, p.port, p.protocol
            );
        }
        for note in &report.notes {
            println!("Note: {note}");
        }
    }

    if passed {
        Ok(ExitStatusCode::Success)
    } else {
        Ok(ExitStatusCode::VerificationFailure)
    }
}

async fn cmd_install(args: InstallArgs) -> Result<ExitStatusCode> {
    let client = reqwest::Client::new();
    let manifest = fetch_manifest(&client, &args.manifest_url).await?;
    let target = current_target_triple();
    let bin_dir = args.bin_dir.unwrap_or_else(default_install_dir);

    let targets: Vec<String> = if args.tool == "all" {
        manifest
            .tools
            .iter()
            .filter(|(_, release)| release.artifacts.contains_key(target))
            .map(|(name, _)| name.clone())
            .collect()
    } else {
        vec![args.tool]
    };

    if targets.is_empty() {
        return Err(LocalhouseError::Install {
            tool: "all".to_string(),
            reason: format!("no tools in manifest have artifacts for target '{target}'"),
        });
    }

    for tool_name in targets {
        let installed = install_tool(&client, &manifest, &tool_name, target, &bin_dir).await?;
        println!(
            "installed {} {} -> {} (sha256={})",
            installed.binary,
            installed.version,
            installed.path.display(),
            installed.sha256
        );
    }

    Ok(ExitStatusCode::Success)
}

fn cmd_exec(args: ExecArgs) -> Result<ExitStatusCode> {
    let cfg = LocalhouseConfig::load_or_default(&args.config)?;
    let workspace_dir = workspace_dir_for_config(&args.config);
    let layout = cfg.resolve_layout(&workspace_dir);
    let env_map = build_local_env(&cfg, &layout);

    let (program, rest) = args
        .cmd
        .split_first()
        .ok_or_else(|| LocalhouseError::Exec("missing command after `--`".to_string()))?;

    let status = Command::new(program)
        .args(rest)
        .envs(env_map)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|err| LocalhouseError::Exec(format!("failed to execute '{program}': {err}")))?;

    match status.code() {
        Some(0) => Ok(ExitStatusCode::Success),
        Some(code) => {
            eprintln!("command '{program}' exited with status {code}");
            std::process::exit(code);
        }
        None => Ok(ExitStatusCode::RuntimeFailure),
    }
}

fn cmd_ci_action(args: CiActionArgs) -> Result<ExitStatusCode> {
    if args.out.exists() && !args.force {
        return Err(LocalhouseError::AlreadyExists(args.out));
    }
    let services: Vec<String> = args
        .services
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let yaml = render_ci_action(&services)?;
    if let Some(parent) = args.out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| LocalhouseError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }
    fs::write(&args.out, yaml.as_bytes()).map_err(|source| LocalhouseError::Io {
        path: args.out.clone(),
        source,
    })?;
    println!(
        "wrote zero-credential GitHub Actions workflow to {}",
        args.out.display()
    );
    Ok(ExitStatusCode::Success)
}

fn read_log_tail(path: &Path, lines: usize) -> String {
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    scrub_secrets(&all[start..].join("\n"))
}

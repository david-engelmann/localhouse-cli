//! Generator for drop-in zero-credential GitHub Actions CI workflows.

use std::fmt::Write as _;

use crate::config::KNOWN_SERVICES;
use crate::error::{LocalhouseError, Result};

/// Renders a drop-in GitHub Actions workflow running `localhouse` offline in CI.
pub fn render_ci_action(services: &[String]) -> Result<String> {
    if services.is_empty() {
        return Err(LocalhouseError::ConfigValidation(
            "at least one service must be specified for ci-action".to_string(),
        ));
    }

    let mut normalized = Vec::with_capacity(services.len());
    for svc in services {
        let trimmed = svc.trim();
        if !KNOWN_SERVICES.contains(&trimmed) {
            return Err(LocalhouseError::ConfigValidation(format!(
                "unknown service '{trimmed}' (expected one of: {})",
                KNOWN_SERVICES.join(", ")
            )));
        }
        if !normalized.iter().any(|s: &String| s == trimmed) {
            normalized.push(trimmed.to_string());
        }
    }

    let only_csv = normalized.join(",");
    let mut install_lines = String::new();
    let _ = writeln!(
        install_lines,
        "          localhouse install localhouse || true"
    );
    for svc in &normalized {
        let _ = writeln!(install_lines, "          localhouse install {svc}");
    }

    Ok(format!(
        r#"name: Localhouse Offline CI

on:
  push:
    branches: [main]
  pull_request:

permissions:
  contents: read

jobs:
  localhouse-integration:
    name: Integration tests ({only_csv})
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - uses: actions/checkout@v4
      - name: Install localhouse CLI
        run: |
          curl -fsSL https://get.localhouse.dev/localhouse | sh
          echo "$HOME/.local/bin" >> "$GITHUB_PATH"
      - name: Install requested suite binaries (SHA-256 verified)
        run: |
{install_lines_trimmed}
      - name: Initialize workspace and boot localhouse stack
        run: |
          localhouse init --preset ci --out localhouse.ci.toml --force
          localhouse up --config localhouse.ci.toml --only {only_csv} --detach
      - name: Run integration tests offline
        run: |
          localhouse status --config localhouse.ci.toml --json
          localhouse exec --config localhouse.ci.toml -- echo "Replace this line with your test command"
      - name: Tear down localhouse stack
        if: always()
        run: localhouse down --config localhouse.ci.toml
"#,
        install_lines_trimmed = install_lines.trim_end()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_workflow_for_selected_services() {
        let yaml = render_ci_action(&["zerobus".to_string(), "sqlhouse".to_string()])
            .expect("render workflow");
        assert!(yaml.contains("--only zerobus,sqlhouse"));
        assert!(yaml.contains("localhouse install zerobus"));
        assert!(yaml.contains("localhouse install sqlhouse"));
        assert!(yaml.contains("localhouse down --config localhouse.ci.toml"));
        assert!(!yaml.contains("secrets."));
    }

    #[test]
    fn rejects_unknown_service() {
        let err = render_ci_action(&["unknown".to_string()]).expect_err("should reject unknown");
        assert!(err.to_string().contains("unknown service"));
    }
}

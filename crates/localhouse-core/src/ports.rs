//! TCP port registry and conflict detection.

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr, TcpListener};

use serde::{Deserialize, Serialize};

use crate::config::LocalhouseConfig;
use crate::error::{LocalhouseError, Result};

/// A single TCP port required by the orchestrator or a managed service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortClaim {
    /// Human-readable owner (e.g. `console`, `auth`, `zerobus`).
    pub owner: String,
    /// Bind address string (e.g. `127.0.0.1`).
    pub bind: String,
    /// TCP port number.
    pub port: u16,
    /// Protocol label (`http`, `grpc`, etc.).
    pub protocol: String,
}

/// Collects every TCP port claimed by the active configuration.
#[must_use]
pub fn collect_port_claims(config: &LocalhouseConfig, include_console: bool) -> Vec<PortClaim> {
    let mut claims = Vec::new();
    let bind = config.workspace.bind.clone();

    if include_console {
        claims.push(PortClaim {
            owner: "console".to_string(),
            bind: bind.clone(),
            port: config.workspace.console_port,
            protocol: "http".to_string(),
        });
    }

    if config.auth.enabled {
        claims.push(PortClaim {
            owner: "auth".to_string(),
            bind: bind.clone(),
            port: config.auth.port,
            protocol: "http".to_string(),
        });
    }

    for (name, svc) in &config.services {
        if !svc.enabled {
            continue;
        }
        claims.push(PortClaim {
            owner: name.clone(),
            bind: bind.clone(),
            port: svc.port,
            protocol: "http".to_string(),
        });
        if let Some(grpc_port) = svc.grpc_port {
            claims.push(PortClaim {
                owner: name.clone(),
                bind: bind.clone(),
                port: grpc_port,
                protocol: "grpc".to_string(),
            });
        }
    }

    claims
}

/// Resolves a bind host string (`localhost` or IP literal) to an [`IpAddr`].
pub fn parse_bind_ip(bind: &str) -> Result<IpAddr> {
    if bind.eq_ignore_ascii_case("localhost") {
        return Ok(IpAddr::from([127, 0, 0, 1]));
    }
    bind.parse::<IpAddr>()
        .map_err(|_| LocalhouseError::ConfigValidation(format!("invalid bind address '{bind}'")))
}

/// Checks whether a TCP port can be bound on the given host.
#[must_use]
pub fn is_port_available(bind: &str, port: u16) -> bool {
    let Ok(ip) = parse_bind_ip(bind) else {
        return false;
    };
    TcpListener::bind(SocketAddr::new(ip, port)).is_ok()
}

/// Verifies that all claimed TCP ports are currently free, reporting every conflict together.
pub fn check_ports(claims: &[PortClaim]) -> Result<()> {
    let mut conflicts = String::new();
    for claim in claims {
        let ip = parse_bind_ip(&claim.bind)?;
        let addr = SocketAddr::new(ip, claim.port);
        if let Err(err) = TcpListener::bind(addr) {
            let _ = writeln!(
                conflicts,
                "  - {} ({}) cannot bind {}: {}",
                claim.owner, claim.protocol, addr, err
            );
        }
    }
    if conflicts.is_empty() {
        Ok(())
    } else {
        Err(LocalhouseError::PortConflict(
            conflicts.trim_end().to_string(),
        ))
    }
}

/// Reserves an ephemeral free loopback port for tests and diagnostics.
pub fn pick_free_port(bind: &str) -> Result<u16> {
    let ip = parse_bind_ip(bind)?;
    let listener = TcpListener::bind(SocketAddr::new(ip, 0))?;
    Ok(listener.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_bound_port_conflict() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().expect("local addr").port();

        assert!(!is_port_available("127.0.0.1", port));
        let claim = PortClaim {
            owner: "zerobus".to_string(),
            bind: "127.0.0.1".to_string(),
            port,
            protocol: "http".to_string(),
        };
        let err = check_ports(&[claim]).expect_err("should detect conflict");
        assert!(err.to_string().contains("zerobus"));
        assert!(err.to_string().contains(&port.to_string()));
    }

    #[test]
    fn allows_free_ephemeral_port() {
        let port = pick_free_port("127.0.0.1").expect("pick free port");
        assert!(is_port_available("127.0.0.1", port));
    }
}

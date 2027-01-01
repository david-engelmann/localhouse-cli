//! Secret scrubbing and leak-detection helpers for logs, diagnostics, and fixtures.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// A detected credential-shaped substring found by [`find_secret_leaks`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretFinding {
    /// Human-readable rule label describing what matched.
    pub rule: &'static str,
    /// Truncated safe preview (never includes the full matched secret).
    pub preview: String,
}

struct ScrubRule {
    name: &'static str,
    regex: Regex,
    replacement: &'static str,
    detect_as_leak: bool,
}

static RULES: LazyLock<Vec<ScrubRule>> = LazyLock::new(|| {
    let specs: &[(&str, &str, &str, bool)] = &[
        (
            "Bearer token",
            r"(?i)(authorization\s*:\s*bearer\s+|bearer\s+)[A-Za-z0-9._~+/=-]{12,}",
            "${1}[REDACTED]",
            true,
        ),
        (
            "Basic auth header",
            r"(?i)(authorization\s*:\s*basic\s+)[A-Za-z0-9+/=]{8,}",
            "${1}[REDACTED]",
            true,
        ),
        (
            "JWT",
            r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b",
            "[REDACTED_JWT]",
            true,
        ),
        (
            "Databricks dapi token",
            r"\bdapi[A-Za-z0-9_-]{12,}\b",
            "[REDACTED_DAPI_TOKEN]",
            true,
        ),
        (
            "Databricks dose token",
            r"\bdose[A-Za-z0-9_-]{12,}\b",
            "[REDACTED_DOSE_TOKEN]",
            true,
        ),
        (
            "AWS access key",
            r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
            "[REDACTED_AWS_KEY]",
            true,
        ),
        (
            "AWS secret access key",
            r#"(?i)(aws_secret_access_key\s*[:=]\s*["']?)[A-Za-z0-9/+=]{20,}"#,
            "${1}[REDACTED]",
            true,
        ),
        (
            "Signed URL parameter",
            r#"(?i)([?&](?:X-Amz-Signature|X-Amz-Security-Token|X-Amz-Credential|X-Goog-Signature|Signature|AWSAccessKeyId|sig|se|sp|sv)=)[^&\s"'<>]+"#,
            "${1}[REDACTED]",
            true,
        ),
        (
            "Databricks workspace host",
            r"https?://[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*\.(?:cloud\.databricks\.com|azuredatabricks\.net|gcp\.databricks\.com)",
            "https://[REDACTED_DATABRICKS_HOST]",
            true,
        ),
    ];

    specs
        .iter()
        .filter_map(|(name, pattern, replacement, detect_as_leak)| {
            Regex::new(pattern).ok().map(|regex| ScrubRule {
                name,
                regex,
                replacement,
                detect_as_leak: *detect_as_leak,
            })
        })
        .collect()
});

/// Strips tokens, JWTs, Databricks `dapi`/`dose` tokens, AWS keys, signed URL
/// parameters, and live Databricks workspace hosts from arbitrary text.
///
/// This function is idempotent: calling it twice yields identical output.
#[must_use]
pub fn scrub_secrets(input: &str) -> String {
    let mut out = input.to_string();
    for rule in RULES.iter() {
        out = rule.regex.replace_all(&out, rule.replacement).into_owned();
    }
    out
}

/// Scans text for secret-shaped strings without modifying it.
#[must_use]
pub fn find_secret_leaks(input: &str) -> Vec<SecretFinding> {
    let mut findings = Vec::new();
    for rule in RULES.iter() {
        if !rule.detect_as_leak {
            continue;
        }
        for mat in rule.regex.find_iter(input) {
            let matched = mat.as_str();
            // Skip already-redacted placeholders so scrubbing results pass leak scans.
            if matched.contains("[REDACTED") {
                continue;
            }
            let preview_len = matched.len().min(12);
            let mut end = preview_len;
            while end > 0 && !matched.is_char_boundary(end) {
                end -= 1;
            }
            findings.push(SecretFinding {
                rule: rule.name,
                preview: format!("{}...", &matched[..end]),
            });
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn synthetic_jwt() -> String {
        [
            "eyJhbGciOiJIUzI1NiJ9",
            "eyJzdWIiOiJ0ZXN0In0",
            "abcdefghijkl",
        ]
        .join(".")
    }

    fn synthetic_dapi() -> String {
        format!("dapi{}", "0123456789abcdef")
    }

    fn synthetic_dose() -> String {
        format!("dose{}", "fedcba9876543210")
    }

    fn synthetic_aws_key() -> String {
        format!("{}0123456789ABCDEF", "AKIA")
    }

    #[test]
    fn scrubs_known_secret_shapes() {
        let jwt = synthetic_jwt();
        let dapi = synthetic_dapi();
        let dose = synthetic_dose();
        let aws = synthetic_aws_key();
        let host = ["https://adb-12345", "cloud.databricks.com"].join(".");
        let signed = "https://bucket.example/obj?X-Amz-Signature=deadbeef12345&foo=bar";

        let raw =
            format!("Authorization: Bearer {jwt} | {dapi} | {dose} | {aws} | {host} | {signed}");
        let scrubbed = scrub_secrets(&raw);

        assert!(!scrubbed.contains(&jwt));
        assert!(!scrubbed.contains(&dapi));
        assert!(!scrubbed.contains(&dose));
        assert!(!scrubbed.contains(&aws));
        assert!(!scrubbed.contains("adb-12345"));
        assert!(!scrubbed.contains("deadbeef12345"));
        assert!(scrubbed.contains("foo=bar"));
        assert!(find_secret_leaks(&scrubbed).is_empty());
    }

    #[test]
    fn preserves_local_synthetic_dev_placeholders() {
        let safe =
            "DATABRICKS_TOKEN=localhouse-dev-only-synthetic-token HOST=http://127.0.0.1:8080";
        assert_eq!(scrub_secrets(safe), safe);
        assert!(find_secret_leaks(safe).is_empty());
    }

    #[test]
    fn rules_all_compiled() {
        assert_eq!(RULES.len(), 9);
    }

    proptest! {
        #[test]
        fn scrub_is_idempotent(input in "\\PC{0,256}") {
            let once = scrub_secrets(&input);
            let twice = scrub_secrets(&once);
            prop_assert_eq!(once, twice);
        }

        #[test]
        fn scrubbed_synthetic_tokens_never_leak(suffix in "[A-Za-z0-9]{16,32}") {
            let line = format!(
                "tok=dapi{suffix} other=dose{suffix} hdr=Bearer {suffix} url=https://example.test/x?sig={suffix}"
            );
            let scrubbed = scrub_secrets(&line);
            prop_assert!(!scrubbed.contains(&suffix));
            prop_assert!(find_secret_leaks(&scrubbed).is_empty());
        }
    }
}

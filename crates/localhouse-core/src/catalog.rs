//! Filesystem discovery of shared Delta Lake and Apache Iceberg tables.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::state::dir_usage;

/// Storage table format discovered under the shared data directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableFormat {
    Delta,
    Iceberg,
}

/// Summary metadata for a local table directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    /// Table format (`delta` or `iceberg`).
    pub format: TableFormat,
    /// Catalog segment name.
    pub catalog: String,
    /// Schema/namespace segment name.
    pub schema: String,
    /// Table name.
    pub table: String,
    /// Dot-separated identifier (`catalog.schema.table`).
    pub full_name: String,
    /// Local filesystem path to the table root.
    pub path: String,
    /// Number of files under the table root.
    pub file_count: u64,
    /// Total bytes under the table root.
    pub size_bytes: u64,
}

/// Scans `<data_dir>/delta` and `<data_dir>/iceberg` for local tables.
#[must_use]
pub fn discover_catalog(data_dir: &Path) -> Vec<CatalogEntry> {
    let mut entries = Vec::new();
    scan_format_root(
        &data_dir.join("delta"),
        TableFormat::Delta,
        "_delta_log",
        &mut entries,
    );
    scan_format_root(
        &data_dir.join("iceberg"),
        TableFormat::Iceberg,
        "metadata",
        &mut entries,
    );
    entries.sort_by(|a, b| {
        a.full_name
            .cmp(&b.full_name)
            .then_with(|| a.path.cmp(&b.path))
    });
    entries
}

fn scan_format_root(
    root: &Path,
    format: TableFormat,
    marker_dir: &str,
    out: &mut Vec<CatalogEntry>,
) {
    let Ok(catalogs) = fs::read_dir(root) else {
        return;
    };
    for cat_entry in catalogs.flatten() {
        let cat_path = cat_entry.path();
        if !is_real_dir(&cat_path) {
            continue;
        }
        let catalog = cat_entry.file_name().to_string_lossy().into_owned();
        let Ok(schemas) = fs::read_dir(&cat_path) else {
            continue;
        };
        for schema_entry in schemas.flatten() {
            let schema_path = schema_entry.path();
            if !is_real_dir(&schema_path) {
                continue;
            }
            let schema = schema_entry.file_name().to_string_lossy().into_owned();
            let Ok(tables) = fs::read_dir(&schema_path) else {
                continue;
            };
            for table_entry in tables.flatten() {
                let table_path = table_entry.path();
                if !is_real_dir(&table_path) {
                    continue;
                }
                if !table_path.join(marker_dir).is_dir() {
                    continue;
                }
                let table = table_entry.file_name().to_string_lossy().into_owned();
                let usage = dir_usage(&table_path);
                out.push(CatalogEntry {
                    format,
                    full_name: format!("{catalog}.{schema}.{table}"),
                    catalog: catalog.clone(),
                    schema: schema.clone(),
                    table,
                    path: table_path.display().to_string(),
                    file_count: usage.files,
                    size_bytes: usage.bytes,
                });
            }
        }
    }
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_delta_and_iceberg_tables() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let delta_log = tmp.path().join("delta/main/telemetry/events/_delta_log");
        fs::create_dir_all(&delta_log).expect("create delta log");
        fs::write(delta_log.join("000000.json"), "{}").expect("write commit");

        let ice_meta = tmp.path().join("iceberg/main/analytics/orders/metadata");
        fs::create_dir_all(&ice_meta).expect("create ice metadata");
        fs::write(ice_meta.join("v1.metadata.json"), "{}").expect("write meta");

        // Directory without marker should be ignored.
        fs::create_dir_all(tmp.path().join("delta/main/telemetry/empty")).expect("create empty");

        let entries = discover_catalog(tmp.path());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].full_name, "main.analytics.orders");
        assert_eq!(entries[0].format, TableFormat::Iceberg);
        assert_eq!(entries[1].full_name, "main.telemetry.events");
        assert_eq!(entries[1].format, TableFormat::Delta);
    }
}

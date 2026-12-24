use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::error::XcStringsError;
use crate::io::FileStore;
use crate::service::locale;
use crate::tools::edit::edit_active_catalog;
use crate::tools::{FileCache, mcp_log};
use crate::workflow_operation::edit::Change;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListLocalesParams {
    /// Path to .xcstrings file (optional if already parsed)
    #[serde(default)]
    pub file_path: Option<String>,
}

pub(crate) async fn handle_list_locales(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    params: ListLocalesParams,
) -> Result<serde_json::Value, XcStringsError> {
    let snapshot =
        super::workflow::resolve_read_snapshot(store, cache, params.file_path.as_deref()).await?;
    let view = snapshot.view()?;
    let locales = locale::list_locales(&view.effective_catalog);
    let values = locales
        .into_iter()
        .map(|locale| super::workflow::read_result(locale, &snapshot, &view))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(serde_json::to_value(values)?)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AddLocaleParams {
    /// Path to .xcstrings file (optional if already parsed)
    #[serde(default)]
    pub file_path: Option<String>,
    /// Locale code to add (e.g., "ko", "ja")
    pub locale: String,
}

#[derive(Debug, Serialize)]
struct AddLocaleResult {
    added: usize,
    locale: String,
}

pub(crate) async fn handle_add_locale(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    write_lock: &Mutex<()>,
    params: AddLocaleParams,
) -> Result<serde_json::Value, XcStringsError> {
    let added = edit_active_catalog(
        store,
        cache,
        write_lock,
        params.file_path.as_deref(),
        |catalog| {
            let value = locale::add_locale(catalog, &params.locale)?;
            Ok(Change { value, write: true })
        },
    )
    .await?;

    mcp_log(&format!(
        "Added locale '{}': {} keys initialized",
        params.locale, added
    ));

    let result = AddLocaleResult {
        added,
        locale: params.locale,
    };
    Ok(serde_json::to_value(result)?)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveLocaleParams {
    /// Path to .xcstrings file (optional if already parsed)
    #[serde(default)]
    pub file_path: Option<String>,
    /// Locale code to remove (e.g., "ko", "ja")
    pub locale: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct RemoveLocaleResult {
    removed: usize,
    locale: String,
}

pub(crate) async fn handle_remove_locale(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    write_lock: &Mutex<()>,
    params: RemoveLocaleParams,
) -> Result<serde_json::Value, XcStringsError> {
    let removed = edit_active_catalog(
        store,
        cache,
        write_lock,
        params.file_path.as_deref(),
        |catalog| {
            let source_language = catalog.source_language.clone();
            let value = locale::remove_locale(catalog, &params.locale, &source_language)?;
            Ok(Change { value, write: true })
        },
    )
    .await?;

    mcp_log(&format!(
        "Removed locale '{}': {} entries affected",
        params.locale, removed
    ));

    let result = RemoveLocaleResult {
        removed,
        locale: params.locale,
    };
    Ok(serde_json::to_value(result)?)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::tools::parse::{ParseParams, handle_parse};
    use crate::tools::test_helpers::{MemoryStore, SIMPLE_FIXTURE};

    #[tokio::test]
    async fn test_list_locales_returns_locales() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());

        let params = ListLocalesParams {
            file_path: Some("/test/file.xcstrings".to_string()),
        };
        let result = handle_list_locales(&store, &cache, params).await.unwrap();

        let locales = result.as_array().unwrap();
        assert!(!locales.is_empty());
        assert!(locales.iter().any(|l| l["locale"] == "en"));
        assert!(locales.iter().any(|l| l["locale"] == "uk"));
    }

    #[tokio::test]
    async fn test_add_locale_success() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());
        let write_lock = Mutex::new(());

        let parse_params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        handle_parse(&store, &cache, parse_params).await.unwrap();

        let params = AddLocaleParams {
            file_path: None,
            locale: "fr".to_string(),
        };
        let result = handle_add_locale(&store, &cache, &write_lock, params)
            .await
            .unwrap();

        assert_eq!(result["locale"], "fr");
        assert!(result["added"].as_u64().unwrap() > 0);

        // Verify file was written with the new locale
        let content = store
            .get_content(Path::new("/test/file.xcstrings"))
            .unwrap();
        assert!(content.contains("\"fr\""));
    }

    #[tokio::test]
    async fn test_add_locale_duplicate_error() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());
        let write_lock = Mutex::new(());

        let parse_params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        handle_parse(&store, &cache, parse_params).await.unwrap();

        let params = AddLocaleParams {
            file_path: None,
            locale: "uk".to_string(),
        };
        let result = handle_add_locale(&store, &cache, &write_lock, params).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_remove_locale_success() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());
        let write_lock = Mutex::new(());

        let parse_params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        handle_parse(&store, &cache, parse_params).await.unwrap();

        let params = RemoveLocaleParams {
            file_path: None,
            locale: "uk".to_string(),
        };
        let result = handle_remove_locale(&store, &cache, &write_lock, params)
            .await
            .unwrap();

        assert_eq!(result["locale"], "uk");
        assert!(result["removed"].as_u64().unwrap() > 0);

        // Verify the locale was removed from written file
        let content = store
            .get_content(Path::new("/test/file.xcstrings"))
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        for (_key, entry) in parsed["strings"].as_object().unwrap() {
            if let Some(locs) = entry.get("localizations") {
                assert!(
                    locs.get("uk").is_none(),
                    "uk locale should have been removed"
                );
            }
        }
    }

    #[tokio::test]
    async fn test_remove_source_locale_error() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());
        let write_lock = Mutex::new(());

        let parse_params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        handle_parse(&store, &cache, parse_params).await.unwrap();

        let params = RemoveLocaleParams {
            file_path: None,
            locale: "en".to_string(),
        };
        let result = handle_remove_locale(&store, &cache, &write_lock, params).await;
        assert!(result.is_err());
    }
}

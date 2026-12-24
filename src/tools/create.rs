use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::error::XcStringsError;
use crate::io::FileStore;
use crate::service::creator;
use crate::tools::edit::{edit_active_catalog, refresh_cache};
use crate::tools::{FileCache, mcp_log};
use crate::workflow_operation::edit::{Change, replace_catalog};

// ── create_xcstrings ──

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateXcStringsParams {
    /// Full path for the new .xcstrings file
    pub file_path: String,
    /// Source language code (e.g., "en")
    pub source_language: String,
}

#[derive(Debug, Serialize)]
struct CreateXcStringsResult {
    path: String,
    source_language: String,
}

pub(crate) async fn handle_create_xcstrings(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    params: CreateXcStringsParams,
) -> Result<serde_json::Value, XcStringsError> {
    let path = PathBuf::from(&params.file_path);

    match path.extension().and_then(|e| e.to_str()) {
        Some("xcstrings") => {}
        _ => return Err(XcStringsError::NotXcStrings { path }),
    }

    if store.exists(&path) {
        return Err(XcStringsError::FileAlreadyExists { path });
    }

    let file = creator::create_empty_file(&params.source_language)?;

    store.create_parent_dirs(&path)?;
    // Another process may create the file after the check above.
    replace_catalog(store, &path, None, &file).map_err(|error| match error {
        XcStringsError::ConditionalWriteConflict { .. } => {
            XcStringsError::FileAlreadyExists { path: path.clone() }
        }
        other => other,
    })?;

    let identity = store.file_identity(&path)?;
    refresh_cache(store, cache, &identity, &path, file).await;

    mcp_log(&format!("Created {}", params.file_path));

    let result = CreateXcStringsResult {
        path: params.file_path,
        source_language: params.source_language,
    };
    Ok(serde_json::to_value(result)?)
}

// ── add_keys ──

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AddKeysParams {
    /// Path to .xcstrings file (optional if already parsed)
    #[serde(default)]
    pub file_path: Option<String>,
    /// Keys to add
    pub keys: Vec<AddKeyEntry>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AddKeyEntry {
    /// Localization key name
    pub key: String,
    /// Source language text (the English string or equivalent in your source language)
    pub source_text: String,
    /// Optional developer comment visible to translators as context
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Serialize)]
struct AddKeysResult {
    added: usize,
    skipped: Vec<String>,
}

pub(crate) async fn handle_add_keys(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    write_lock: &Mutex<()>,
    params: AddKeysParams,
) -> Result<serde_json::Value, XcStringsError> {
    let requests: Vec<creator::AddKeyRequest> = params
        .keys
        .iter()
        .map(|e| creator::AddKeyRequest {
            key: e.key.clone(),
            source_text: e.source_text.clone(),
            comment: e.comment.clone(),
        })
        .collect();

    let add_result = edit_active_catalog(
        store,
        cache,
        write_lock,
        params.file_path.as_deref(),
        |catalog| {
            let value = creator::add_keys(catalog, &requests);
            Ok(Change { value, write: true })
        },
    )
    .await?;

    mcp_log(&format!(
        "Added {} keys, skipped {}",
        add_result.added,
        add_result.skipped.len()
    ));

    let result = AddKeysResult {
        added: add_result.added,
        skipped: add_result.skipped,
    };
    Ok(serde_json::to_value(result)?)
}

// ── update_comments ──

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateCommentsParams {
    /// Path to .xcstrings file (optional if already parsed)
    #[serde(default)]
    pub file_path: Option<String>,
    /// Comment updates
    pub comments: Vec<CommentEntry>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CommentEntry {
    /// Localization key name
    pub key: String,
    /// New developer comment. Visible to translators as context for the string.
    pub comment: String,
}

#[derive(Debug, Serialize)]
struct UpdateCommentsResult {
    updated: usize,
}

pub(crate) async fn handle_update_comments(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    write_lock: &Mutex<()>,
    params: UpdateCommentsParams,
) -> Result<serde_json::Value, XcStringsError> {
    let updates: Vec<(String, String)> = params
        .comments
        .iter()
        .map(|e| (e.key.clone(), e.comment.clone()))
        .collect();

    let updated = edit_active_catalog(
        store,
        cache,
        write_lock,
        params.file_path.as_deref(),
        |catalog| {
            let value = creator::update_comments(catalog, &updates);
            Ok(Change { value, write: true })
        },
    )
    .await?;

    mcp_log(&format!("Updated {updated} comments"));

    let result = UpdateCommentsResult { updated };
    Ok(serde_json::to_value(result)?)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::tools::parse::{ParseParams, handle_parse};
    use crate::tools::test_helpers::{MemoryStore, SIMPLE_FIXTURE};

    #[tokio::test]
    async fn test_create_xcstrings_success() {
        let store = MemoryStore::new();
        let cache = Mutex::new(FileCache::new());

        let params = CreateXcStringsParams {
            file_path: "/test/New.xcstrings".to_string(),
            source_language: "en".to_string(),
        };
        let result = handle_create_xcstrings(&store, &cache, params)
            .await
            .unwrap();

        assert_eq!(result["path"], "/test/New.xcstrings");
        assert_eq!(result["source_language"], "en");

        let content = store.get_content(Path::new("/test/New.xcstrings")).unwrap();
        assert!(content.contains("\"sourceLanguage\" : \"en\""));

        let guard = cache.lock().await;
        assert!(guard.active_path().is_some());
    }

    #[tokio::test]
    async fn test_create_xcstrings_already_exists() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());

        let params = CreateXcStringsParams {
            file_path: "/test/file.xcstrings".to_string(),
            source_language: "en".to_string(),
        };
        let result = handle_create_xcstrings(&store, &cache, params).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_create_xcstrings_not_xcstrings_ext() {
        let store = MemoryStore::new();
        let cache = Mutex::new(FileCache::new());

        let params = CreateXcStringsParams {
            file_path: "/test/file.json".to_string(),
            source_language: "en".to_string(),
        };
        let result = handle_create_xcstrings(&store, &cache, params).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_add_keys_success() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());
        let write_lock = Mutex::new(());

        let parse_params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        handle_parse(&store, &cache, parse_params).await.unwrap();

        let params = AddKeysParams {
            file_path: None,
            keys: vec![AddKeyEntry {
                key: "new_key".to_string(),
                source_text: "New Value".to_string(),
                comment: Some("A comment".to_string()),
            }],
        };
        let result = handle_add_keys(&store, &cache, &write_lock, params)
            .await
            .unwrap();

        assert_eq!(result["added"], 1);
        assert!(result["skipped"].as_array().unwrap().is_empty());

        let content = store
            .get_content(Path::new("/test/file.xcstrings"))
            .unwrap();
        assert!(content.contains("new_key"));
    }

    #[tokio::test]
    async fn test_add_keys_duplicate() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());
        let write_lock = Mutex::new(());

        let parse_params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        handle_parse(&store, &cache, parse_params).await.unwrap();

        let params = AddKeysParams {
            file_path: None,
            keys: vec![AddKeyEntry {
                key: "greeting".to_string(),
                source_text: "Duplicate".to_string(),
                comment: None,
            }],
        };
        let result = handle_add_keys(&store, &cache, &write_lock, params)
            .await
            .unwrap();

        assert_eq!(result["added"], 0);
        assert_eq!(result["skipped"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_update_comments_success() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());
        let write_lock = Mutex::new(());

        let parse_params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        handle_parse(&store, &cache, parse_params).await.unwrap();

        let params = UpdateCommentsParams {
            file_path: None,
            comments: vec![CommentEntry {
                key: "greeting".to_string(),
                comment: "Updated comment".to_string(),
            }],
        };
        let result = handle_update_comments(&store, &cache, &write_lock, params)
            .await
            .unwrap();

        assert_eq!(result["updated"], 1);

        let content = store
            .get_content(Path::new("/test/file.xcstrings"))
            .unwrap();
        assert!(content.contains("Updated comment"));
    }
}

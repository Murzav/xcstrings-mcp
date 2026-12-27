use std::path::PathBuf;
use std::time::SystemTime;

use schemars::JsonSchema;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::error::XcStringsError;
use crate::io::FileStore;
use crate::model::xcstrings::XcStringsFile;
use crate::service::parser;
use crate::tools::{FileCache, mcp_log};

/// Reuse verified bytes when available. Retain the native tree only for
/// operations that return a parsed catalog without the serialized bytes.
pub(crate) enum CachedContent {
    Native(Box<XcStringsFile>),
    Bytes {
        bytes: Vec<u8>,
        language: String,
        keys: usize,
    },
}

impl From<XcStringsFile> for CachedContent {
    fn from(file: XcStringsFile) -> Self {
        Self::Native(Box::new(file))
    }
}

impl CachedContent {
    pub fn from_bytes(bytes: Vec<u8>, file: &XcStringsFile) -> Self {
        Self::Bytes {
            bytes,
            language: file.source_language.clone(),
            keys: file.strings.len(),
        }
    }

    pub fn summary(&self) -> (&str, usize) {
        match self {
            Self::Native(file) => (&file.source_language, file.strings.len()),
            Self::Bytes { language, keys, .. } => (language, *keys),
        }
    }

    pub fn catalog(&self) -> Result<XcStringsFile, XcStringsError> {
        match self {
            Self::Native(file) => Ok((**file).clone()),
            Self::Bytes { bytes, .. } => {
                parser::parse(crate::workflow_operation::utf8_text(bytes)?)
            }
        }
    }
}

/// Cached file, shared across tool invocations.
pub(crate) struct CachedFile {
    pub path: PathBuf,
    pub content: CachedContent,
    pub modified: SystemTime,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ParseParams {
    /// Absolute path to the .xcstrings file. Becomes the active file for subsequent tool calls that omit file_path.
    pub file_path: String,
}

/// Parse an .xcstrings file and return a summary.
/// Caches the parsed file for subsequent tool calls.
pub(crate) async fn handle_parse(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    params: ParseParams,
) -> Result<serde_json::Value, XcStringsError> {
    let path = PathBuf::from(&params.file_path);

    match path.extension().and_then(|e| e.to_str()) {
        Some("xcstrings") => {}
        _ => return Err(XcStringsError::NotXcStrings { path }),
    }

    let snapshot = crate::workflow_operation::CatalogSnapshot::load(store, &path)?;
    let view = snapshot.view()?;
    let summary = parser::summarize(&view.effective_catalog);
    let result = super::workflow::read_result(&summary, &snapshot, &view)?;
    let mtime = store.modified_time(&path)?;
    let identity = store.file_identity(&path)?;

    // Verify we can format (catches issues early)
    serde_json::to_writer(std::io::sink(), &snapshot.catalog)?;

    let mut guard = cache.lock().await;
    guard.insert(
        identity,
        CachedFile {
            path,
            content: CachedContent::from_bytes(snapshot.catalog_bytes, &snapshot.catalog),
            modified: mtime,
        },
    );

    mcp_log(&format!(
        "Parsed {} ({} keys, {} locales)",
        params.file_path,
        summary.total_keys,
        summary.locales.len()
    ));

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::test_helpers::{MemoryStore, SIMPLE_FIXTURE};

    #[tokio::test]
    async fn test_handle_parse_success() {
        let store = MemoryStore::new();
        store.add_file("/test/file.xcstrings", SIMPLE_FIXTURE);
        let cache = Mutex::new(FileCache::new());

        let params = ParseParams {
            file_path: "/test/file.xcstrings".to_string(),
        };
        let result = handle_parse(&store, &cache, params).await.unwrap();

        assert_eq!(result["source_language"], "en");
        assert_eq!(result["total_keys"], 2);
        assert_eq!(result["translatable_keys"], 2);

        let guard = cache.lock().await;
        assert!(guard.get(&PathBuf::from("/test/file.xcstrings")).is_some());
    }

    #[tokio::test]
    async fn test_handle_parse_not_xcstrings() {
        let store = MemoryStore::new();
        store.add_file("/test/file.json", "{}");
        let cache = Mutex::new(FileCache::new());

        let params = ParseParams {
            file_path: "/test/file.json".to_string(),
        };
        let result = handle_parse(&store, &cache, params).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_handle_parse_file_not_found() {
        let store = MemoryStore::new();
        let cache = Mutex::new(FileCache::new());

        let params = ParseParams {
            file_path: "/nonexistent.xcstrings".to_string(),
        };
        let result = handle_parse(&store, &cache, params).await;
        assert!(result.is_err());
    }
}

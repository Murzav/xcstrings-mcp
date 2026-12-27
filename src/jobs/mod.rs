//! Compact assignments shared by the CLI and the stdio server.
mod apply;
mod check;
mod plan;
mod registry;

use crate::{
    FileStore, XcStringsError,
    io::{broker, fs::FsFileStore},
    model::xcstrings::paths::LeafPath,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Row {
    /// Local item ID from this batch.
    pub id: usize,
    /// Exactly one translation for every requested locale on this item.
    pub values: BTreeMap<String, String>,
}

/// Continue the same catalog and locale set after a guarded draft write.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NextBatch {
    /// Maximum keys to reserve next (default 40).
    #[schemars(range(min = 1, max = 10000))]
    pub limit: Option<usize>,
    /// Seconds to reserve the next batch (default 1800).
    #[schemars(range(min = 1, max = 86400))]
    pub lease_seconds: Option<u64>,
    /// Use the compact representation for the next items.
    #[serde(default)]
    pub compact: bool,
    /// Return model_text and details instead of items. On committed drafts
    /// with deferred advisories, return guidance.issue_counts instead of issues.
    // Response formatting belongs to the MCP client of the worker only.
    #[serde(default, skip_serializing)]
    pub model_view: bool,
    /// Save valid drafts with advisories for review. Never bypasses a rejection.
    #[serde(default)]
    pub defer_advisories: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Claim {
        locales: Vec<String>,
        limit: usize,
        lease_seconds: u64,
    },
    Status {
        locales: Vec<String>,
    },
    Check {
        locales: Vec<String>,
        limit: usize,
        offset: usize,
        expected_report_version: Option<String>,
        include_advisories: bool,
    },
    Resume {
        batch_id: String,
    },
    Release {
        batch_id: String,
    },
    Advance {
        batch_id: String,
        translations: Vec<Row>,
        next_batch: NextBatch,
    },
    Apply {
        batch_id: String,
        translations: Vec<Row>,
        dry_run: bool,
    },
}

impl Action {
    pub(crate) fn writes_catalog(&self) -> bool {
        matches!(
            self,
            Self::Apply { dry_run: false, .. } | Self::Advance { .. }
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub catalog: PathBuf,
    pub glossary: PathBuf,
    pub max_bytes: u64,
    pub action: Action,
}

#[derive(Default, Serialize, Deserialize, Debug, Clone)]
pub struct Progress {
    pub total: usize,
    pub completed: usize,
    pub remaining: usize,
    pub pending_review: usize,
    pub reserved: usize,
    pub blocked: usize,
    pub stale_keys: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Item {
    pub id: usize,
    pub key: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: LeafPath,
    pub targets: Vec<String>,
    #[serde(flatten)]
    pub details: Map<String, Value>,
}

#[derive(Debug)]
pub(super) struct Plan {
    pub items: Vec<Item>,
    pub progress: Progress,
    pub diagnostics: Vec<Value>,
}

fn invalid(message: impl Into<String>) -> XcStringsError {
    XcStringsError::InvalidFormat(message.into())
}

pub async fn dispatch(
    catalog: &Path,
    glossary: &Path,
    action: Action,
    shared: bool,
) -> Result<Value, XcStringsError> {
    dispatch_with_store(&FsFileStore::new(), catalog, glossary, action, shared).await
}

pub(crate) async fn dispatch_with_store(
    store: &dyn FileStore,
    catalog: &Path,
    glossary: &Path,
    action: Action,
    shared: bool,
) -> Result<Value, XcStringsError> {
    if catalog.extension().and_then(|v| v.to_str()) != Some("xcstrings") {
        return Err(XcStringsError::NotXcStrings {
            path: catalog.to_owned(),
        });
    }
    let max_bytes = store
        .job_file_limit()
        .ok_or_else(|| invalid("translation jobs require a local filesystem store"))?;
    let request = Request {
        catalog: store.file_identity(catalog)?,
        glossary: std::env::current_dir()?.join(glossary),
        max_bytes,
        action,
    };
    if shared {
        broker::call(request).await
    } else {
        execute(request).await
    }
}

pub(crate) async fn execute(request: Request) -> Result<Value, XcStringsError> {
    let store = FsFileStore::with_max_file_size(request.max_bytes);
    if store.file_identity(&request.catalog)? != request.catalog
        || request.catalog.extension().and_then(|v| v.to_str()) != Some("xcstrings")
    {
        return Err(invalid("catalog identity changed; reopen the catalog"));
    }
    let _ticket = if request.action.writes_catalog() {
        let queue = store
            .submission_queue(&request.catalog)?
            .ok_or_else(|| invalid("submission queue unavailable"))?;
        Some(queue.enter().await?)
    } else {
        None
    };
    registry::run(&store, request)
}

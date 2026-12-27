use super::{XcStringsMcpServer, encode_response};
use crate::jobs::{Action, Row, dispatch_with_store};
use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Claim {
    /// Catalog path, or omit to use the active parsed file.
    file_path: Option<String>,
    /// Target language codes, e.g. ["de","fr"].
    locales: Vec<String>,
    /// Maximum keys, including all their forms (default 40, range 1–10000).
    limit: Option<usize>,
    /// Seconds before uncommitted work becomes available again (default 1800, range 1–86400).
    lease_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Status {
    file_path: Option<String>,
    /// Omit to recover all active batch IDs even after incompatible catalog edits.
    #[serde(default)]
    locales: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Batch {
    file_path: Option<String>,
    batch_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Submit {
    file_path: Option<String>,
    batch_id: String,
    translations: Vec<Row>,
    #[serde(default)]
    dry_run: bool,
}

impl XcStringsMcpServer {
    async fn job(&self, path: Option<String>, action: Action) -> Result<String, String> {
        let path = match path {
            Some(path) => path.into(),
            None => self
                .cache
                .lock()
                .await
                .active_path()
                .cloned()
                .ok_or_else(|| crate::XcStringsError::NoActiveFile.to_string())?,
        };
        let _guard = if matches!(action, Action::Apply { dry_run: false, .. }) {
            Some(self.write_lock.lock().await)
        } else {
            None
        };
        let result = dispatch_with_store(
            self.store.as_ref(),
            &path,
            &self.glossary_path,
            action,
            self.shared_worker,
        )
        .await
        .map_err(|e| e.to_string())?;
        encode_response(&result)
    }
}

#[tool_router(router=job_tool_router,vis="pub(super)")]
impl XcStringsMcpServer {
    #[tool(
        name = "get_translation_batch",
        description = "Reserve missing translations across locales. Pass file_path directly. Returns batch_id and numbered items with source text, target languages, variation paths and relevant guidance. Empty items can mean other workers have reservations. Check progress."
    )]
    async fn get_translation_batch(
        &self,
        Parameters(p): Parameters<Claim>,
    ) -> Result<String, String> {
        self.job(
            p.file_path,
            Action::Claim {
                locales: p.locales,
                limit: p.limit.unwrap_or(40),
                lease_seconds: p.lease_seconds.unwrap_or(1800),
            },
        )
        .await
    }
    #[tool(
        name = "get_translation_status",
        description = "Read per-catalog translation progress and active batches after a restart. Remaining includes reserved destinations. Drafts await review. Failed counts validation failures in active reservations."
    )]
    async fn get_translation_status(
        &self,
        Parameters(p): Parameters<Status>,
    ) -> Result<String, String> {
        self.job(p.file_path, Action::Status { locales: p.locales })
            .await
    }
    #[tool(
        name = "resume_translation_batch",
        description = "Recover the original items and IDs of a live batch. Changed inputs require releasing the batch and translating fresh items."
    )]
    async fn resume_translation_batch(
        &self,
        Parameters(p): Parameters<Batch>,
    ) -> Result<String, String> {
        self.job(
            p.file_path,
            Action::Resume {
                batch_id: p.batch_id,
            },
        )
        .await
    }
    #[tool(
        name = "release_translation_batch",
        description = "Release an abandoned batch for reassignment without changing the catalog. Only release your own work."
    )]
    async fn release_translation_batch(
        &self,
        Parameters(p): Parameters<Batch>,
    ) -> Result<String, String> {
        self.job(
            p.file_path,
            Action::Release {
                batch_id: p.batch_id,
            },
        )
        .await
    }
    #[tool(
        name = "submit_translation_batch",
        description = "Submit the whole numbered batch once, e.g. translations=[{\"id\":1,\"values\":{\"de\":\"Öffnen\"}}]. Include every requested locale per item. Native validation is atomic. Inspect guidance and warnings. dry_run validates without saving. Success saves needs_review drafts."
    )]
    async fn submit_translation_batch(
        &self,
        Parameters(p): Parameters<Submit>,
    ) -> Result<String, String> {
        self.job(
            p.file_path,
            Action::Apply {
                batch_id: p.batch_id,
                translations: p.translations,
                dry_run: p.dry_run,
            },
        )
        .await
    }
}

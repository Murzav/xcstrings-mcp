use super::{XcStringsMcpServer, encode_response};
use crate::jobs::{Action, NextBatch, Row, dispatch_with_store};
use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use std::collections::BTreeMap;

mod compact;
mod model_view;

use model_view::View;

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
    /// Omit examples, repeated text and a shared single target from items.
    #[serde(default)]
    compact: bool,
    /// Replace items with model_text (JSON lines of first ID and up to ten entries),
    /// item_count and sparse details by ID. Takes precedence over compact.
    #[serde(default)]
    model_view: bool,
}

fn default_problem_limit() -> usize {
    20
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Check {
    /// Catalog path, or omit to use the active parsed file.
    file_path: Option<String>,
    /// One or more target language codes.
    #[schemars(length(min = 1))]
    locales: Vec<String>,
    /// Maximum problems per page.
    #[serde(default = "default_problem_limit")]
    #[schemars(range(min = 1, max = 100))]
    limit: usize,
    /// Use next_offset from the preceding page.
    #[serde(default)]
    offset: usize,
    /// Required for nonzero offset. Copy report_version from the preceding page.
    expected_report_version: Option<String>,
    /// Include non-blocking warnings and terminology advice in problems.
    #[serde(default)]
    include_advisories: bool,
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
struct Resume {
    file_path: Option<String>,
    batch_id: String,
    /// Omit examples, repeated text and a shared single target from items.
    #[serde(default)]
    compact: bool,
    /// Replace items with model_text (JSON lines of first ID and up to ten entries),
    /// item_count and sparse details by ID. Takes precedence over compact.
    #[serde(default)]
    model_view: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend(
    "not" = {"required":["next_batch","dry_run"],"patternProperties":{"^dry_run$":{"const":true}}},
    "if" = {"required": ["translations"]},
    "then" = {"not": {"anyOf": [{"required": ["locale"]}, {"required": ["values_by_id"]}]}},
    "else" = {"required": ["locale", "values_by_id"]}
))]
struct Submit {
    file_path: Option<String>,
    batch_id: String,
    /// All numbered rows. Omit when using locale and values_by_id.
    #[serde(
        default,
        deserialize_with = "compact::provided",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Vec<Row>")]
    translations: Option<Vec<Row>>,
    /// The one target shared by every item. Use only with values_by_id.
    #[serde(
        default,
        deserialize_with = "compact::provided",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "String")]
    locale: Option<String>,
    /// Every item ID as a positive decimal string mapped to its translated text.
    #[serde(
        default,
        deserialize_with = "compact::provided",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "BTreeMap<String, String>", extend("propertyNames" = {"pattern": "^[1-9][0-9]*$"}))]
    values_by_id: Option<BTreeMap<String, String>>,
    #[serde(default)]
    dry_run: bool,
    /// Validate, commit drafts and reserve the next batch for the same locales.
    /// Incompatible with dry_run=true. Check committed before consuming next_batch.
    #[serde(
        default,
        deserialize_with = "compact::next_batch",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "NextBatch")]
    next_batch: Option<NextBatch>,
}

impl XcStringsMcpServer {
    async fn job(
        &self,
        path: Option<String>,
        action: Action,
        view: View,
    ) -> Result<String, String> {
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
        let guard = if action.writes_catalog() {
            Some(self.write_lock.lock().await)
        } else {
            None
        };
        let mut result = dispatch_with_store(
            self.store.as_ref(),
            &path,
            &self.glossary_path,
            action,
            self.shared_worker,
        )
        .await
        .map_err(|e| e.to_string())?;
        drop(guard);
        view.render(&mut result);
        encode_response(&result)
    }
}

#[tool_router(router=job_tool_router,vis="pub(super)")]
impl XcStringsMcpServer {
    #[tool(
        name = "get_translation_batch",
        description = "Reserve missing translations across locales. Returns batch_id and numbered items with source text, targets, variation paths and guidance. With compact=true, use key for absent text and top-level targets for absent item targets. Resume without compact for examples. With model_view=true each model_text line is [first_id,entry,...]. Entries are text, [text,key] or [text,key,path]. Check details by ID and progress for reservations."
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
            View::new(p.compact, p.model_view),
        )
        .await
    }
    #[tool(
        name = "check_translations",
        description = "Check target locales without changing the catalog or approving drafts. Returns summary, by_locale, paged problems, next_offset and report_version. Valid drafts await review. Only actionable problems are listed unless include_advisories=true."
    )]
    async fn check_translations(&self, Parameters(p): Parameters<Check>) -> Result<String, String> {
        self.job(
            p.file_path,
            Action::Check {
                locales: p.locales,
                limit: p.limit,
                offset: p.offset,
                expected_report_version: p.expected_report_version,
                include_advisories: p.include_advisories,
            },
            View::Full,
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
        self.job(
            p.file_path,
            Action::Status { locales: p.locales },
            View::Full,
        )
        .await
    }
    #[tool(
        name = "resume_translation_batch",
        description = "Recover the original items and IDs of a live batch. With compact=true, examples are omitted, missing text means key and missing item targets means top-level targets. model_view=true uses the same JSON lines as get_translation_batch. Release stale inputs."
    )]
    async fn resume_translation_batch(
        &self,
        Parameters(p): Parameters<Resume>,
    ) -> Result<String, String> {
        self.job(
            p.file_path,
            Action::Resume {
                batch_id: p.batch_id,
            },
            View::new(p.compact, p.model_view),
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
            View::Full,
        )
        .await
    }
    #[tool(
        name = "submit_translation_batch",
        description = "Submit every item once. For one shared target send locale=\"de\" with values_by_id={\"1\":\"Öffnen\"}. Otherwise send translations=[{\"id\":1,\"values\":{\"de\":\"Öffnen\"}}] with all requested targets per item. Never mix forms. dry_run validates without saving. Success atomically saves needs_review drafts. Pass next_batch to validate, save and claim in one call. Advisories pause before writing unless deferred. Inspect committed, rejected, warnings and guidance. Never resubmit a committed batch on next_error or lease_warning."
    )]
    async fn submit_translation_batch(
        &self,
        Parameters(p): Parameters<Submit>,
    ) -> Result<String, String> {
        let translations = compact::rows(p.translations, p.locale, p.values_by_id)?;
        let Some(next_batch) = p.next_batch else {
            return self
                .job(
                    p.file_path,
                    Action::Apply {
                        batch_id: p.batch_id,
                        translations,
                        dry_run: p.dry_run,
                    },
                    View::Full,
                )
                .await;
        };
        if p.dry_run {
            return Err("next_batch cannot be combined with dry_run=true".into());
        }
        let view = View::next(&next_batch);
        self.job(
            p.file_path,
            Action::Advance {
                batch_id: p.batch_id,
                translations,
                next_batch,
            },
            view,
        )
        .await
    }
}

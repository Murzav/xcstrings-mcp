use super::XcStringsMcpServer;
use rmcp::{
    ServerHandler,
    model::{Implementation, ProtocolVersion, ServerCapabilities, ServerConfig},
    prompt_handler, tool_handler,
};

#[tool_handler(router = self.tool_router)]
#[prompt_handler(router = self.prompt_router)]
impl ServerHandler for XcStringsMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new(
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
        ))
        .with_protocol_version(ProtocolVersion::V_2025_06_18)
        .with_instructions(
            "MCP server for iOS/macOS .xcstrings String Catalog localization.\n\
                 \n\
                 SETUP: discover_files to find files, parse_xcstrings to load \
                 (required before other tools unless file_path is passed). \
                 create_xcstrings for new files.\n\
                 \n\
                 BATCHES: Reuse verified schemas or check tools/list. Pass file_path and locales to get_translation_status and get_translation_batch. Prefer model_view=true where advertised on claims, resume_translation_batch and next_batch. Print model_text once as-is. Each JSON line starts with the first ID, then up to ten consecutive entries as text (= key), [text,key] or [text,key,path]. Consult details by ID for context, rules and targets. Fall back to compact=true if supported, then full items. Use key for omitted text and batch targets for omitted targets. Resume without either flag for examples. Save claim receipts. Send batch_id with locale and values_by_id for a shared single target if advertised. Otherwise send translations with all item IDs and values.\n\
                 For continued drafting prefer one submit_translation_batch call per batch with next_batch={\"model_view\":true} when advertised. Never combine with dry_run=true. Rejection prevents both write and claim. On review_required=true inspect warnings and guidance.issues, correct or retry with next_batch.defer_advisories=true. Only a deferred model-view commit replaces guidance.issues with guidance.issue_counts by code. Warnings are unchanged. With committed=true continue from next_batch until batch_id=null and item_count=0 (or items=[]). Without support, preview, inspect diagnostics, commit and claim separately.\n\
                 RECOVERY: On committed=true with next_error or lease_warning never resubmit. Check get_translation_status. After lost replies check status and affected values via get_key. Match your own receipt before resume_translation_batch or release_translation_batch. Never auto-approve drafts.\n\
                 CHECK: Use check_translations with locales after a run. Set include_advisories=true for full advisory rows. Valid drafts await review. For later pages send next_offset as offset and report_version as expected_report_version. Restart at offset 0 after changes.\n\
                 DIRECT TRANSLATION: get_untranslated → translate → submit_translations \
                 (use dry_run=true first). Inspect leaves and diagnostics; copy each leaf path \
                 into its submission (path=[] explicitly selects the root), with the captured expected_source_version. Accepted values are needs_review drafts; do not resubmit them to increase coverage. get_plurals covers \
                 plural/device/substitution chains. Legacy plural_forms/substitution_name \
                 require omitting path. Use continue_on_error=false for an atomic native batch. \
                 Use get_context for nearby keys, get_glossary for term consistency.\n\
                 \n\
                 REVIEW: preview/apply sync_source_changes with expected (from input_revisions); the first run in the default mode=review resets every existing translation in all locales to needs_review, so ask the user before choosing it over mode=adopt_existing; inspect get_review_queue and get_context, then approve_translations only after reviewing the exact captured source/target versions. Restart queue offset=0 after mutations; unchanged later pages require expected_queue_version. get_coverage for statistics, validate_translations for blocking errors \
                 and non-blocking warnings (format arguments, ambiguous percent prose, missing plurals), get_stale for removed keys, \
                 get_diff for source keys changed on disk (call it before other reads).\n\
                 COMPLETENESS: every required leaf must be translated or machine_translated; \
                 intentional empty text in those states is complete. Draft/missing leaves, \
                 unsupported shapes, and unknown locales remain incomplete. CLDR 48.2.1 \
                 recommendations are not Xcode's compiler minimum. Report diagnostics; \
                 never delete unknown data or invent translations to force 100% coverage.\n\
                 \n\
                 MANAGE: list_locales, add_locale/remove_locale, \
                 add_keys/delete_keys/rename_key/get_key, search_keys, \
                 update_comments, delete_translations, list_files.\n\
                 MERGE: merge_xcstrings performs a conservative three-way catalog merge. \
                 Dry-run first, resolve conflicts, then apply with returned fingerprints.\n\
                 \n\
                 MIGRATE: import_strings for legacy .strings/.stringsdict → .xcstrings. \
                 export_xliff/import_xliff support Apple XLIFF 1.2 variations and exact original \
                 scopes. Imports preserve draft states and explicit empty targets; missing \
                 targets are no-ops. Any rejection prevents the entire selected import. \
                 Inspect accepted_destinations: native accepted counts requests, XLIFF counts \
                 trans-units. Unsafe Apple interoperability cases are rejected explicitly; \
                 compare changed content after Xcode import.\n\
                 \n\
                 GLOSSARY: get_glossary/update_glossary — persists across sessions for \
                 term consistency, with advisory checks and explicit unavailable status. update_context stores authored facts with revision guards.\n\
                 \n\
                 Pagination: for tools returning has_more/offset/total, repeat with \
                 offset += batch_size while has_more is true, without concurrent mutations. Capture drafting worklists before writes; drafts require separate review. \
                 Source locale translations cannot be submitted or deleted.",
        )
    }
}

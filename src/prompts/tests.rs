use super::*;
use rmcp::model::{ContentBlock, TextContent};
use std::path::PathBuf;
use std::sync::Arc;

fn make_server() -> XcStringsMcpServer {
    let store = Arc::new(crate::tools::test_helpers::MemoryStore::new());
    XcStringsMcpServer::new(store, PathBuf::from("/tmp/g.json"))
}

#[test]
fn translate_batch_returns_content() {
    let server = make_server();
    let result = server
        .translate_batch(Parameters(TranslateBatchParams {
            locale: "uk".into(),
            count: Some("10".into()),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("get_translation_batch with locales=[\"uk\"], limit=10"));
    assert!(text.contains("tools/list"));
    assert!(text.contains("compact=true"));
    assert!(text.contains(r#"locale="uk" and values_by_id"#));
    assert!(text.contains("otherwise use translations"));
    assert!(text.contains("format conversions, flags, width, length and precision"));
    assert!(text.contains("Use positions for reordered arguments"));
    assert!(text.contains("submit_translation_batch with dry_run=true"));
    assert!(text.contains("returned batch_id"));
    assert!(text.contains("each id once and values for exactly its targets"));
    assert!(text.contains("warnings and guidance.issues"));
    assert!(text.contains("Accepted drafts stay needs_review"));
    assert!(text.contains("Stop after this batch"));
}

#[test]
fn translate_batch_default_count() {
    let server = make_server();
    let result = server
        .translate_batch(Parameters(TranslateBatchParams {
            locale: "de".into(),
            count: None,
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains(r#"locales=["de"], limit=20"#));
}

#[test]
fn review_translations_returns_content() {
    let server = make_server();
    let result = server
        .review_translations(Parameters(ReviewTranslationsParams {
            locale: "fr".into(),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("fr"));
    assert!(text.contains("validate_translations"));
    assert!(text.contains("blocking errors"));
    assert!(text.contains("non-blocking warnings"));
    assert!(text.contains("approve_translations"));
    assert!(text.contains("expected_source_version/expected_target_version"));
    assert!(text.contains("restart the queue at offset=0"));
    assert!(text.contains("Never approve solely to increase coverage"));
}

#[test]
fn full_translate_returns_content() {
    let server = make_server();
    let result = server
        .full_translate(Parameters(FullTranslateParams {
            locale: "ja".into(),
            file_path: "/App/L.xcstrings".into(),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("ja"));
    assert!(text.contains("/App/L.xcstrings"));
    assert!(text.contains(r#"locales=["ja"], limit=250, lease_seconds=1800"#));
    assert!(text.contains("one active batch"));
    assert!(text.contains("compact=true"));
    assert!(text.contains("missing text means the key"));
    assert!(text.contains("top-level targets"));
    assert!(text.contains(r#"locale="ja" and values_by_id"#));
    assert!(text.contains("otherwise use translations"));
    assert!(text.contains("key, path, comment"));
    assert!(text.contains("resume_translation_batch"));
    assert!(text.contains("release_translation_batch"));
    assert!(text.contains("file, locale, batch_id, expires_at"));
    assert!(text.contains("Only for exact reconciliation"));
    assert!(text.contains("file, locale, key, path, status, value"));
    assert!(text.contains("get_key before retrying"));
    assert!(text.contains("Never auto-approve"));
    let (preview, commit) = text.split_once("dry_run=false").unwrap();
    assert!(preview.contains("submit_translation_batch with dry_run=true"));
    assert!(commit.contains("needs_review"));
}

#[test]
fn full_translate_reserves_catalog_checks_for_the_coordinator() {
    let text = text_of(
        make_server().full_translate(Parameters(FullTranslateParams {
            locale: "fr".into(),
            file_path: "/App/F.xcstrings".into(),
        })),
    );

    let (worker, coordinator) = text.split_once("Coordinator only").unwrap();
    assert!(worker.contains("get_translation_status"));
    assert!(worker.contains("next_batch"));
    assert!(worker.contains("defer_advisories"));
    assert!(worker.contains("committed"));
    assert!(worker.contains("next_error"));
    assert!(worker.contains("lease_warning"));
    assert!(!worker.contains("check_translations"));
    assert!(!worker.contains("get_review_queue"));
    assert!(!worker.contains("validate_translations"));
    assert!(coordinator.contains("after all workers stop"));
    assert!(coordinator.contains("check_translations once per catalog"));
    assert!(coordinator.contains("all assigned locales together"));
    assert!(coordinator.contains("offset=next_offset"));
    assert!(coordinator.contains("expected_report_version=report_version"));
    assert!(coordinator.contains("Recheck only changed catalogs"));
    assert!(coordinator.contains("tools/list"));
    assert!(coordinator.contains("validate_translations"));
}

#[test]
fn localization_audit_returns_content() {
    let server = make_server();
    let result = server
        .localization_audit(Parameters(LocalizationAuditParams {
            locale: "uk".into(),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("uk"));
    assert!(text.contains("get_coverage"));
    assert!(text.contains("get_stale"));
    assert!(text.contains("ambiguous percent-in-prose"));
}

#[test]
fn fix_validation_errors_returns_content() {
    let server = make_server();
    let result = server
        .fix_validation_errors(Parameters(FixValidationErrorsParams {
            locale: "de".into(),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("de"));
    assert!(text.contains("blocking format errors"));
    assert!(text.contains("warnings[]"));
}

#[test]
fn extract_strings_returns_content() {
    let server = make_server();
    let result = server
        .extract_strings(Parameters(ExtractStringsParams {
            source_language: "en".into(),
            file_path: "/App/L.xcstrings".into(),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("create_xcstrings"));
    assert!(text.contains("add_keys"));
    assert!(text.contains("String(localized"));
}

#[test]
fn add_language_with_file_path() {
    let server = make_server();
    let result = server
        .add_language(Parameters(AddLanguageParams {
            locale: "ko".into(),
            file_path: Some("/App/L.xcstrings".into()),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("ko"));
    assert!(text.contains("/App/L.xcstrings"));
}

#[test]
fn cleanup_stale_returns_content() {
    let server = make_server();
    let result = server
        .cleanup_stale(Parameters(CleanupStaleParams {
            file_path: Some("/App/L.xcstrings".into()),
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("get_stale"));
    assert!(text.contains("delete_keys"));
    assert!(text.contains("/App/L.xcstrings"));
}

#[test]
fn cleanup_stale_without_file_path() {
    let server = make_server();
    let result = server
        .cleanup_stale(Parameters(CleanupStaleParams { file_path: None }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("Ensure a file is already parsed"));
}

#[test]
fn add_language_without_file_path() {
    let server = make_server();
    let result = server
        .add_language(Parameters(AddLanguageParams {
            locale: "zh".into(),
            file_path: None,
        }))
        .unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    assert!(text.contains("zh"));
    assert!(text.contains("Ensure a file is already parsed"));
}

fn text_of(result: Result<GetPromptResult, rmcp::ErrorData>) -> String {
    let result = result.unwrap();
    let ContentBlock::Text(TextContent { ref text, .. }) = result.messages[0].content else {
        panic!("expected text")
    };
    text.clone()
}

/// The first review-mode sync resets every locale, not only the reviewed one.
#[test]
fn review_prompt_asks_the_user_before_the_first_sync() {
    let text = text_of(
        make_server().review_translations(Parameters(ReviewTranslationsParams {
            locale: "fr".into(),
        })),
    );

    assert!(text.contains("\"uninitialized\", STOP and ask the user"));
    assert!(text.contains("resets every existing translation in ALL locales"));
}

/// Lease-based assignment must not mix in legacy offsets after a commit.
#[test]
fn translate_batch_prompt_uses_reservations_without_offset_pagination() {
    let text = text_of(
        make_server().translate_batch(Parameters(TranslateBatchParams {
            locale: "uk".into(),
            count: Some("35".into()),
        })),
    );

    assert!(text.contains("limit=35"));
    assert!(text.contains("get_translation_status for reservations and blockers"));
    assert!(!text.contains("offset"));
}

/// `String(localized: "key \\(x)")` looks up `key %@`, not `key`.
#[test]
fn extract_prompt_keeps_arguments_out_of_the_key() {
    let text = text_of(
        make_server().extract_strings(Parameters(ExtractStringsParams {
            file_path: "/app/L.xcstrings".into(),
            source_language: "en".into(),
        })),
    );

    assert!(text.contains(r#"String(localized: "key.name", defaultValue: "Hello \(name)")"#));
    assert!(text.contains("Never interpolate inside the key"));
}

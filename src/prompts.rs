use rmcp::{
    handler::server::wrapper::Parameters,
    model::{GetPromptResult, PromptMessage, Role},
    prompt, prompt_router,
};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::server::XcStringsMcpServer;

const DEFAULT_TRANSLATE_BATCH_COUNT: u32 = 20;
const MAX_TRANSLATE_BATCH_COUNT: u32 = 100;

const BATCH_VIEW: &str = "Prefer model_view=true where advertised on get_translation_batch, resume_translation_batch and any next_batch. \
    Print model_text once as-is. Each JSON line starts with the first ID, then up to ten consecutive entries. \
    Read a string as both text and key, or use [text,key] or [text,key,path]. An omitted path means []. \
    Keep the key and format guidance. Reuse known terms. Show only details[id] needed for ambiguity, exact glossary matches and applicable rules. \
    Use per-ID targets when present, otherwise top-level targets. Fall back to compact=true if supported, then full items. \
    In compact mode missing text means the key. Resume without either flag for original rows with examples.";

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct TranslateBatchParams {
    /// The target locale code (e.g. "uk", "fr", "de")
    locale: String,
    /// Number of strings to translate per batch as an MCP string (1-100, default: 20)
    count: Option<String>,
}

fn parse_translate_batch_count(count: Option<&str>) -> Result<u32, rmcp::ErrorData> {
    let Some(raw_count) = count else {
        return Ok(DEFAULT_TRANSLATE_BATCH_COUNT);
    };
    let count = raw_count.parse::<u32>().map_err(|_| {
        rmcp::ErrorData::invalid_params(
            format!("count must be an integer in 1..=100, got {raw_count:?}"),
            None,
        )
    })?;
    if !(1..=MAX_TRANSLATE_BATCH_COUNT).contains(&count) {
        return Err(rmcp::ErrorData::invalid_params(
            format!("count must be in 1..=100, got {count}"),
            None,
        ));
    }
    Ok(count)
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ReviewTranslationsParams {
    /// The locale code to review translations for
    locale: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct LocalizationAuditParams {
    /// The locale code to audit
    locale: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct FixValidationErrorsParams {
    /// The locale code to fix validation errors for
    locale: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct AddLanguageParams {
    /// The target locale code to add
    locale: String,
    /// Path to the .xcstrings file (optional if already parsed)
    file_path: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct FullTranslateParams {
    /// The target locale code
    locale: String,
    /// Path to the .xcstrings file
    file_path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct CleanupStaleParams {
    /// Path to the .xcstrings file (optional if already parsed)
    file_path: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ExtractStringsParams {
    /// Source language code (e.g. "en")
    source_language: String,
    /// Path to the .xcstrings file to create or update
    file_path: String,
}

#[prompt_router(vis = "pub(crate)")]
impl XcStringsMcpServer {
    /// Instructions for translating a batch of strings to a target locale
    #[prompt(
        name = "translate_batch",
        description = "Instructions for translating a batch of strings to a target locale"
    )]
    fn translate_batch(
        &self,
        Parameters(params): Parameters<TranslateBatchParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let count = parse_translate_batch_count(params.count.as_deref())?;
        let content = format!(
            "You are translating iOS app strings to {locale}.\n\
            \n\
            Instructions:\n\
            1. Check tools/list. Call get_translation_batch with locales=[\"{locale}\"], limit={count}. Pass file_path unless you already selected a catalog. If empty, check get_translation_status for reservations and blockers. {BATCH_VIEW}\n\
            2. Translate the numbered items naturally. Preserve each leaf's format conversions, flags, width, length and precision. Use positions for reordered arguments.\n\
            3. Consult each item's path, comment, context, examples and glossary rules. Report unavailable guidance.\n\
            4. Preview submit_translation_batch with dry_run=true and the returned batch_id. Send each id once and values for exactly its targets. If advertised, use locale=\"{locale}\" and values_by_id (string IDs mapped to text), otherwise use translations rows. Inspect rejected, warnings and guidance.issues.\n\
            5. Correct the whole batch and commit with dry_run=false. Accepted drafts stay needs_review. Stop after this batch. Omit next_batch to avoid reserving more work. If input changed release the reservation and reassess the new text.\n\
            \n\
            Guidelines:\n\
            - Keep translations concise \u{2014} mobile UI has limited space\n\
            - Maintain consistent terminology. Use get_glossary for further details\n\
            - Plural forms: write each required category as a native speaker would and keep the number placeholder in every form\n\
            - If a string's meaning is unclear, read its comment with get_context; if it is still unclear, report it instead of guessing\n\
            - Don't translate brand names or technical identifiers\n\
            - Preserve the tone and formality level of the source text\n\
            - Fix rejected definite-argument errors before retranslating; review warnings without changing intentional percentage prose merely to silence them",
            locale = params.locale,
            count = count,
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description(format!(
                    "Translate a batch of {count} strings to {}",
                    params.locale
                )),
        )
    }

    /// Instructions for reviewing existing translations for quality
    #[prompt(
        name = "review_translations",
        description = "Instructions for reviewing existing translations for quality"
    )]
    fn review_translations(
        &self,
        Parameters(params): Parameters<ReviewTranslationsParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let content = format!(
            "You are reviewing existing translations for locale \"{locale}\".\n\
            \n\
            Instructions:\n\
            1. Call validate_translations with locale=\"{locale}\" to find blocking errors and non-blocking warnings\n\
            2. Call get_coverage to see overall progress across locales, then inspect \"{locale}\"\n\
            3. For each validation issue, assess severity:\n\
            \x20  - Definite Foundation argument mismatches or invalid positions: BLOCKING \u{2014} fix before submit\n\
            \x20  - Ambiguous percent-in-prose differences: WARNING \u{2014} review context; valid prose may remain unchanged\n\
            \x20  - Missing required variation leaves: HIGH \u{2014} incomplete by CLDR recommendations, distinct from compiler validity\n\
            \x20  - Missing and draft translations are NOT reported here; use get_untranslated and get_review_queue\n\
            4. Review a sample of translated strings for quality:\n\
            \x20  - Natural language flow (not word-for-word translation)\n\
            \x20  - Consistent terminology\n\
            \x20  - Appropriate length for mobile UI\n\
            \x20  - Correct gender/number agreement\n\
            5. Call sync_source_changes (dry_run=true) and read report.tracking_before. If it is \"uninitialized\", STOP and ask the user: mode=\"review\" resets every existing translation in ALL locales to needs_review; mode=\"adopt_existing\" keeps their states. Then apply with the chosen mode, dry_run=false and expected=<returned input_revisions>\n\
            6. Read get_review_queue for exact paths and expected_source_version/expected_target_version. Check current source, old source evidence, terminology and get_context before approving each draft. Leave items with an empty value alone: they are untranslated placeholders\n\
            7. Only after actual review, preview approve_translations then apply using those captured versions. It changes state only. Never approve solely to increase coverage\n\
            8. After any mutation restart the queue at offset=0; later unchanged pages require expected_queue_version. Report unresolved items and specific suggested fixes",
            locale = params.locale,
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description(format!(
                    "Review translations for locale \"{}\"",
                    params.locale
                )),
        )
    }

    /// Complete workflow for translating an entire file
    #[prompt(
        name = "full_translate",
        description = "Complete workflow for translating an entire file"
    )]
    fn full_translate(
        &self,
        Parameters(params): Parameters<FullTranslateParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let content = format!(
            "Complete translation workflow for {file_path} \u{2192} {locale}.\n\
            \n\
            Pass file_path=\"{file_path}\" throughout. If parallel work is authorized, the coordinator verifies catalogs, tool schemas, glossary access and initial get_translation_status across assigned locales, then gives each locale worker the verified paths and capabilities. Use separate MCP connections and private scratch directories with shared Unix socket workers, identical canonical paths and one glossary. Never copy catalogs or edit app code.\n\
            \n\
            Worker for {locale} only (a solo translator also coordinates)\n\
            1. Reuse verified files, schemas and glossary. Run discover_files or tools/list only for missing or stale information. Check get_translation_status for locales=[\"{locale}\"] before and after each file. Hold one active batch. Save each claim receipt (file, locale, batch_id, expires_at) locally. Start with get_translation_batch for locales=[\"{locale}\"], limit=250, lease_seconds=1800. {BATCH_VIEW}\n\
            2. Translate each form in context without external services or old target copies. Keep id, source text, key, path, comment, glossary and substitution metadata together, especially for short labels. Inspect ambiguous labels at the call site. Flag uncertainty. Preserve numbers, units, format arguments and positions, %%, newlines, Markdown and product names. Never merge equal text across screens or edit catalogs directly.\n\
            3. Send batch_id and each ID exactly once. If advertised, use locale=\"{locale}\" and values_by_id (string IDs mapped to text), otherwise use translations with id and values for exactly its targets. Prefer one submit_translation_batch call per batch with \"next_batch\":{{\"limit\":250,\"lease_seconds\":1800,\"model_view\":true,\"defer_advisories\":true}} when supported. In one client invocation submit, save receipts, inspect diagnostics and show the next entries as above. Never print all details, diagnostic totals, status, receipts or schemas. No separate preview, claim or model turn between safe steps. Native checks for typed paths, plurals and format arguments stay strict. Any rejection prevents both write and claim. Correct and resend the whole batch.\n\
            4. Inspect rejected, warnings and guidance.issues even on the last batch. Only a commit with next_batch.model_view=true and defer_advisories=true replaces guidance.issues with guidance.issue_counts by code. Warnings stay intact. With committed=true use next_batch until batch_id=null and item_count=0 (or items=[]). Never combine next_batch with dry_run=true. By default warnings, glossary issues and unavailable guidance pause with review_required=true and committed=false. Inspect them, correct or retry with defer_advisories=true. Only if next_batch is unsupported, preview submit_translation_batch with dry_run=true, inspect rejected, warnings and guidance.issues, repeat a successful preview with dry_run=false and claim separately.\n\
            5. Keep commit receipts for needs_review drafts local. Only for exact reconciliation, append private JSONL per committed field with file, locale, key, path, status, value. Decode nonempty model_text by splitting on literal LF and JSON-parsing each line. Never split on pipes. Track corrections and uncertain outcomes separately. Never count previews.\n\
            6. Check status near expiry. On committed=true with next_error or lease_warning, check status and never resubmit. After a lost reply check status and verify affected values with get_key before retrying. Match your own claim receipt before resume_translation_batch or release_translation_batch. Reassess changed or expired inputs. Never carry IDs between batches. Return only counts (remaining, reserved, failed, pending_review, blocked) and unresolved addresses. Never auto-approve drafts.\n\
            \n\
            Coordinator only, after all workers stop and requests settle\n\
            Run check_translations once per catalog, sequentially, with file_path and all assigned locales together. If absent from tools/list, use get_translation_status, validate_translations and get_review_queue per advertised schemas.\n\
            Read summary, by_locale, tracking and glossary_status. Only problems are listed. Warnings and terminology are counted. Set include_advisories=true for their rows. Follow offset=next_offset until null with expected_report_version=report_version from page one. Restart stale reports at offset=0.\n\
            Check empty_target in context and preserve intentional blank translations. Send only affected addresses, source and diagnostics back for correction. Recheck only changed catalogs. Verify exact writes separately against journals if needed. Drafts may remain even with no problems. Reserve get_review_queue and review_translations for explicit review. Check get_coverage before claiming readiness. Missing, new, needs_review and unsupported leaves remain incomplete.",
            file_path = params.file_path,
            locale = params.locale,
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description(format!(
                    "Full translation workflow for {} to {}",
                    params.file_path, params.locale
                )),
        )
    }

    /// Complete localization audit for a locale
    #[prompt(
        name = "localization_audit",
        description = "Run a complete localization audit: coverage, validation, stale keys, glossary consistency"
    )]
    fn localization_audit(
        &self,
        Parameters(params): Parameters<LocalizationAuditParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let content = format!(
            "Complete localization audit for locale \"{locale}\".\n\
            \n\
            Step 1: Check coverage\n\
            \x20 Call get_coverage to see translation progress for {locale}\n\
            \n\
            Step 2: Validate existing translations\n\
            \x20 Call validate_translations to find technical issues for {locale}\n\
            \x20 Categorize by severity:\n\
            \x20   BLOCKING: definite Foundation argument mismatch or invalid position\n\
            \x20   WARNING: ambiguous percent-in-prose difference \u{2014} review, but do not rewrite valid prose solely to silence it\n\
            \x20   HIGH: missing required variation leaves \u{2014} incomplete by CLDR recommendations\n\
            \x20   Missing and draft translations are NOT reported here; use get_untranslated and get_review_queue\n\
            \n\
            Step 3: Check for stale keys\n\
            \x20 Call get_stale with locale=\"{locale}\" to find removed strings\n\
            \x20 These can be safely ignored or cleaned up\n\
            \n\
            Step 4: Check glossary consistency\n\
            \x20 Call get_glossary for the source/target locale pair\n\
            \x20 Use search_keys to spot-check that key terms match glossary\n\
            \n\
            Step 5: Summary report\n\
            \x20 Report: coverage %, validation errors by severity,\n\
            \x20 stale key count, and any glossary inconsistencies found",
            locale = params.locale,
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description(format!("Localization audit for \"{}\"", params.locale)),
        )
    }

    /// Fix all validation errors for a locale
    #[prompt(
        name = "fix_validation_errors",
        description = "Guided workflow to find and fix all validation errors for a locale"
    )]
    fn fix_validation_errors(
        &self,
        Parameters(params): Parameters<FixValidationErrorsParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let content = format!(
            "Fix validation errors for locale \"{locale}\".\n\
            \n\
            Step 1: Get all validation issues\n\
            \x20 Call validate_translations with locale=\"{locale}\"\n\
            \n\
            Step 2: Fix blocking format errors first\n\
            \x20 For each definite Foundation argument mismatch or invalid position:\n\
            \x20 - Call get_context to understand the string's purpose\n\
            \x20 - Preserve conversion, length modifier, flags, width, and precision; positional reordering is allowed when argument numbers remain correct\n\
            \x20 - Submit with submit_translations using expected_source_version captured with the source (dry_run=true first to verify); this saves needs_review\n\
            \n\
            Step 3: Review warnings[]\n\
            \x20 Ambiguous percent-in-prose differences are non-blocking; confirm the wording is intentional instead of forcing it to resemble a format argument\n\
            \n\
            Step 4: Fix HIGH issues (missing plural forms)\n\
            \x20 For each missing plural/device/substitution leaf:\n\
            \x20 - Call get_plurals to see required CLDR forms for {locale}\n\
            \x20 - Provide all required forms (one, few, many, other etc.)\n\
            \x20 - Submit with the exact returned path; use plural_forms only for a legacy aggregate with no path\n\
            \n\
            Step 5: Complete missing or draft translations\n\
            \x20 Preserve intentional blank translated/machine_translated leaves; new/needs_review leaves remain incomplete\n\
            \x20 Call get_untranslated and translate in batches\n\
            \n\
            Step 6: Verify\n\
            \x20 Call validate_translations again; inspect reports and advisory terminology. Report drafts awaiting separate get_review_queue/approve_translations review",
            locale = params.locale,
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description(format!("Fix validation errors for \"{}\"", params.locale)),
        )
    }

    /// Extract hardcoded strings from Swift source code into .xcstrings
    #[prompt(
        name = "extract_strings",
        description = "Guided workflow to extract hardcoded strings from Swift source code into an .xcstrings file"
    )]
    fn extract_strings(
        &self,
        Parameters(params): Parameters<ExtractStringsParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let content = format!(
            "Extract hardcoded strings from Swift source code into {file_path}.\n\
            \n\
            Step 1: Create or parse the .xcstrings file\n\
            \x20 If {file_path} does not exist:\n\
            \x20   Call create_xcstrings with file_path=\"{file_path}\" and \
            source_language=\"{source_language}\"\n\
            \x20 If it already exists:\n\
            \x20   Call parse_xcstrings with file_path=\"{file_path}\"\n\
            \n\
            Step 2: Scan Swift files for hardcoded strings\n\
            \x20 Look for patterns like:\n\
            \x20   - Text(\"...\") and Label(\"...\")\n\
            \x20   - String literals in .alert(), .navigationTitle(), etc.\n\
            \x20   - NSLocalizedString(\"...\", comment: \"...\")\n\
            \x20   - Any user-visible string literal\n\
            \x20 Skip: debug logs, print(), assert messages, identifiers\n\
            \n\
            Step 3: Generate key names\n\
            \x20 Use dot.separated.convention based on context:\n\
            \x20   - screen.element.description (e.g., settings.title, login.button.submit)\n\
            \x20   - Keep keys short but descriptive\n\
            \x20   - Group related keys with shared prefixes\n\
            \n\
            Step 4: Add keys to the .xcstrings file\n\
            \x20 Call add_keys with the generated keys and source text\n\
            \x20 Include developer comments describing the context\n\
            \n\
            Step 5: Replace hardcoded strings in Swift code\n\
            \x20 Without arguments: String(localized: \"key.name\")\n\
            \x20 With arguments, keep the key literal: String(localized: \"key.name\", defaultValue: \"Hello \\(name)\"), and add source text \"Hello %@\" (%lld for Int). Never interpolate inside the key: that changes the key\n\
            \n\
            Step 6: Validate\n\
            \x20 Call parse_xcstrings to verify the file is valid\n\
            \x20 Ensure all replaced strings have corresponding keys",
            file_path = params.file_path,
            source_language = params.source_language,
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description(format!(
                    "Extract strings from Swift code into {}",
                    params.file_path
                )),
        )
    }

    /// Find and remove stale/unused localization keys
    #[prompt(
        name = "cleanup_stale",
        description = "Find and remove stale/unused localization keys"
    )]
    fn cleanup_stale(
        &self,
        Parameters(params): Parameters<CleanupStaleParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let file_instruction = params
            .file_path
            .as_ref()
            .map(|fp| format!("\n  Call parse_xcstrings with file_path=\"{fp}\""))
            .unwrap_or_else(|| {
                "\n  Ensure a file is already parsed (call parse_xcstrings if needed)".to_string()
            });

        let content = format!(
            "Find and remove stale/unused localization keys.\n\
            \n\
            1. Parse the file{file_instruction}\n\
            2. Call list_locales and choose the locale to pass; stale status belongs to the key, so any one gives the same list\n\
            3. Call get_stale(locale=\"<locale>\", batch_size=100) to find keys removed from source code\n\
            4. Review each stale key with get_key and get_context to confirm it is unused\n\
            5. Show the user the list, then call delete_keys: it removes each key in every locale and has no dry run\n\
            6. Call get_coverage and get_stale(locale=\"<locale>\", batch_size=100) to verify cleanup",
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description("Find and remove stale/unused localization keys"),
        )
    }

    /// Add a new language and begin translating
    #[prompt(
        name = "add_language",
        description = "Guided workflow to add a new locale and translate all strings"
    )]
    fn add_language(
        &self,
        Parameters(params): Parameters<AddLanguageParams>,
    ) -> Result<GetPromptResult, rmcp::ErrorData> {
        let file_instruction = params
            .file_path
            .as_ref()
            .map(|fp| format!("\n  Call parse_xcstrings with file_path=\"{fp}\""))
            .unwrap_or_else(|| {
                "\n  Ensure a file is already parsed (call parse_xcstrings if needed)".to_string()
            });

        let content = format!(
            "Add and translate a new language: {locale}.\n\
            \n\
            Step 1: Parse the file{file_instruction}\n\
            \n\
            Step 2: Add the locale\n\
            \x20 Call add_locale with locale=\"{locale}\"\n\
            \n\
            Step 3: Check scope\n\
            \x20 Call get_coverage to see how many strings need translation\n\
            \x20 Call get_translation_status with locales=[\"{locale}\"] to inspect missing work\n\
            \n\
            Step 4: Check glossary\n\
            \x20 For terminology, call get_glossary with source_locale (source_language from parse_xcstrings) and target_locale=\"{locale}\"\n\
            \x20 Use consistent terminology throughout\n\
            \n\
            Step 5: Translate required leaves\n\
            \x20 Check tools/list. Start with get_translation_batch for locales=[\"{locale}\"], limit=20. Save each claim receipt. Preserve existing drafts for review. {BATCH_VIEW}\n\
            \x20 Translate each batch naturally, preserving definite Foundation argument components. Valid positional reordering is allowed\n\
            \x20 Submit the current batch_id and each id and values exactly once. When advertised, use one submit_translation_batch call with next_batch={{\"limit\":20,\"model_view\":true}} per batch. Never combine with dry_run=true. Rejection saves nothing and claims nothing. Fix the full batch. On review_required=true inspect warnings and guidance.issues, correct or retry with defer_advisories=true inside next_batch\n\
            \x20 On committed=true use the returned next_batch until batch_id=null and item_count=0 (or items=[]). Deferred model-view commits return guidance.issue_counts by code in place of guidance.issues. For advisory rows use check_translations with include_advisories=true after drafting. If next_error or lease_warning appears after commit, check status and never resubmit. After a lost reply check status and affected values via get_key. Resume only a matching receipt. Without next_batch support, preview, inspect diagnostics, commit and claim separately. Check final get_translation_status. Accepted values remain needs_review\n\
            \x20 Process each planned leaf once; stop after drafting and report get_review_queue for separate review, including unsupported diagnostics\n\
            \n\
            Step 6: Check plural, device and substitution forms\n\
            \x20 get_plurals returns keys already in your worklist, plus their required_forms. Use it to confirm no category is missing; submit only leaves with no state or state=new, and keep each leaf's own format arguments\n\
            \x20 Use CLDR 48.2.1 requirements; legacy plural_forms/substitution_name must not be combined with path\n\
            \n\
            Step 7: Validate and finalize\n\
            \x20 Call validate_translations to fix blocking errors and review non-blocking warnings\n\
            \x20 Call get_coverage and report draft counts. Use review_translations for separate acceptance; missing/draft leaves and unknown shapes/locales remain incomplete",
            locale = params.locale,
            file_instruction = file_instruction,
        );

        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, content)])
                .with_description(format!("Add language \"{}\" and translate", params.locale)),
        )
    }
}

#[cfg(test)]
#[path = "prompts/tests.rs"]
mod tests;

//! Titles and behaviour hints for every tool, in one reviewable table.
//!
//! Clients use the hints to let reads run freely and to ask before a tool that
//! can overwrite or remove existing catalog content.

use rmcp::{handler::server::router::tool::ToolRouter, model::ToolAnnotations};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// Touches no file.
    Reads,
    /// Writes, but keeps every existing text and state it did not create.
    Adds,
    /// Can overwrite or remove existing texts, states, keys or files.
    Changes,
}

use Effect::{Adds, Changes, Reads};

const TOOLS: &[(&str, &str, Effect)] = &[
    ("add_keys", "Add localization keys", Adds),
    ("add_locale", "Add a locale", Adds),
    ("approve_translations", "Approve reviewed drafts", Changes),
    (
        "check_translations",
        "Check translations for problems",
        Reads,
    ),
    ("create_xcstrings", "Create an empty String Catalog", Adds),
    ("delete_keys", "Delete localization keys", Changes),
    ("delete_translations", "Reset translations", Changes),
    ("discover_files", "Find localization files", Reads),
    ("export_xliff", "Export XLIFF for translators", Changes),
    ("get_context", "Get translation context of a key", Reads),
    ("get_coverage", "Get translation coverage", Reads),
    ("get_diff", "Compare the cached file with disk", Reads),
    ("get_glossary", "Read glossary rules", Reads),
    ("get_key", "Inspect one key in all locales", Reads),
    ("get_plurals", "List plural and device work", Reads),
    ("get_review_queue", "List drafts awaiting review", Reads),
    ("get_stale", "List stale keys", Reads),
    (
        "get_translation_batch",
        "Reserve missing translations",
        Adds,
    ),
    (
        "get_translation_status",
        "Check translation progress",
        Reads,
    ),
    ("get_untranslated", "List untranslated strings", Reads),
    (
        "import_strings",
        "Migrate legacy .strings/.stringsdict",
        Adds,
    ),
    ("import_xliff", "Import XLIFF translations", Changes),
    ("list_files", "List parsed files", Reads),
    ("list_locales", "List locales", Reads),
    ("merge_xcstrings", "Three-way catalog merge", Changes),
    ("parse_xcstrings", "Open a String Catalog", Reads),
    (
        "release_translation_batch",
        "Release reserved translations",
        Changes,
    ),
    ("remove_locale", "Remove a locale", Changes),
    ("rename_key", "Rename a key", Changes),
    (
        "resume_translation_batch",
        "Recover reserved translations",
        Reads,
    ),
    ("search_keys", "Search keys and source text", Reads),
    (
        "submit_translation_batch",
        "Save a reserved translation batch",
        Changes,
    ),
    ("submit_translations", "Save translation drafts", Changes),
    ("sync_source_changes", "Synchronize source changes", Changes),
    ("update_comments", "Update developer comments", Changes),
    ("update_context", "Update authored context", Changes),
    ("update_glossary", "Update glossary rules", Changes),
    ("validate_translations", "Validate translations", Reads),
];

/// Attach titles and hints; a tool missing from [`TOOLS`] stays unannotated,
/// which the MCP surface test rejects.
pub(super) fn annotated<S>(mut router: ToolRouter<S>) -> ToolRouter<S> {
    for (name, title, effect) in TOOLS {
        if let Some(route) = router.map.get_mut(*name) {
            route.attr.title = Some((*title).to_owned());
            let hints = ToolAnnotations::new()
                .read_only(*effect == Reads)
                .open_world(false);
            route.attr.annotations = Some(match effect {
                Reads => hints,
                Adds => hints.destructive(false),
                Changes => hints.destructive(true),
            });
        }
    }
    router
}

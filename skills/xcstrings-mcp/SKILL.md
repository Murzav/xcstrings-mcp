---
name: xcstrings-mcp
description: >
  Use this skill for ANY task involving iOS/macOS localization: translating an app, adding or
  removing languages, checking coverage, finding missing, stale or "yellow" strings, validating
  format specifiers and plural forms, adding, renaming or deleting keys, extracting hardcoded
  strings from Swift code, migrating from .strings, .stringsdict or .lproj folders, exporting and
  importing XLIFF for translators, resolving git conflicts in String Catalogs, managing a glossary,
  or auditing localization quality. Activate whenever the user mentions translations, languages,
  localization, i18n, App Store markets, or a file such as Localizable.xcstrings or
  InfoPlist.xcstrings, and when code with NSLocalizedString, String(localized:) or
  LocalizedStringKey gets new user-facing text.
---

# xcstrings-mcp Skill

## Never do this

```
// NEVER read .xcstrings directly — wastes context window, risks corruption
Read("Localizable.xcstrings")
Bash("cat Localizable.xcstrings")
Bash("grep 'hello' Localizable.xcstrings")

// NEVER edit .xcstrings JSON manually
Edit("Localizable.xcstrings", ...)

// NEVER search for .xcstrings files with bash
Bash("find . -name '*.xcstrings'")
```

Use the xcstrings-mcp tools instead. Reading a catalog whole wastes the context window, and a
manual edit can break Xcode's formatting and bypasses format and plural validation.

---

## Prerequisites

**Step 0.** Reuse the coordinator's verified files and schemas. Refresh only missing or stale data via `tools/list` and discovery.
```
discover_files({"directory":"."})
```
Pass `file_path` explicitly. Examples omit prefixes. In Codex use `ALL_TOOLS` and `functions.exec` when available.
Without MCP, check `xcstrings-mcp translation --help`. Offer `brew install Murzav/tap/xcstrings-mcp`
and `codex mcp add xcstrings-mcp -- xcstrings-mcp` or `claude mcp add xcstrings-mcp -- xcstrings-mcp`.
Do not change configuration or replace an installed binary without approval.

## Workflows

### Translate missing strings with batch tools

Check status and claim once. Prefer `model_view:true` and one `submit_translation_batch` call per
batch with `next_batch` where advertised. Here one item is missing in both languages.

```
get_translation_status({"file_path":"Localizable.xcstrings","locales":["de","fr"]})
get_translation_batch({"file_path":"Localizable.xcstrings","locales":["de","fr"],"limit":40,"lease_seconds":1800,"model_view":true})
submit_translation_batch({"file_path":"Localizable.xcstrings","batch_id":"<returned batch_id>","translations":[{"id":1,"values":{"de":"Speichern","fr":"Enregistrer"}}],"next_batch":{"model_view":true}})
```

- Send each ID once for exactly its `details[id].targets` or shared `targets`. See worker step 2.
  Preserve format arguments and substitutions. Flag stale keys and unavailable guidance.
- `next_batch` inherits locales. Defaults are 40 keys, 1800 seconds, full items and advisory review.
  Never combine it with `dry_run:true`. A rejection saves and reserves nothing new. Fix the full batch.
- Warnings, unavailable guidance or glossary issues normally return `committed:false, dry_run:true, review_required:true`
  without a new claim. Inspect `warnings` and `guidance.issues`, correct or retry with
  `next_batch.defer_advisories:true` to accept valid wording. See worker step 4 for deferred issues.
- On `committed:true`, continue with `next_batch` until `batch_id:null` and zero entries.
  Check status for reservations and blockers. Empty `new` is a normal placeholder.
  `remaining` includes `reserved`. `completed` includes `pending_review`. Never auto-approve.
- For a single batch or if `next_batch` is absent from the schema, omit it. Preview with
  `dry_run:true`, inspect diagnostics, commit with `dry_run:false` and claim separately if needed.
  Run the final check once drafting stops. Resume or release only your own matching receipt.
```
submit_translation_batch({"file_path":"Localizable.xcstrings","batch_id":"<returned batch_id>","translations":[{"id":1,"values":{"de":"Speichern","fr":"Enregistrer"}}],"dry_run":true})
resume_translation_batch({"file_path":"Localizable.xcstrings","batch_id":"<active batch_id>","model_view":true})
release_translation_batch({"file_path":"Localizable.xcstrings","batch_id":"<abandoned batch_id>"})
```

### Parallel translation when delegation is authorized

**Coordinator.** Discover catalogs once. Check schemas, glossary and initial `get_translation_status`.
Share verified capabilities, canonical paths, glossary, project rules and Unix socket workers. Use one worker,
MCP connection and scratch directory per locale. Avoid `--no-shared-worker`, catalog copies and app edits.
In Codex use `collaboration.spawn_agent`, `collaboration.list_agents` and `collaboration.wait_agent` when available.

**Worker prompt.** Draft only {locale} via MCP. No outside services or old target copies.
1. Reuse verified files, schemas and glossary. Repeat `discover_files` or `tools/list` only if missing or stale.
   Check `get_translation_status` before and after each file. Do not print receipts, status, schemas or diagnostic totals.
   Start with one `get_translation_batch` for `locales:["{locale}"], limit:250, lease_seconds:1800`.
   Keep one active batch. Save each claim receipt (file, locale, batch_id, expires_at) locally.
2. Prefer `model_view:true` on claim, `resume_translation_batch` and `next_batch` where advertised.
   Print `model_text` once as-is. Each JSON line starts with the first ID, then up to 10 consecutive entries.
   Read text (= key), `[text,key]` or `[text,key,path]`. Missing path means `[]`. Keep keys with short labels.
   Never print all `details`. Show only `details[id]` for ambiguity, exact glossary matches and rules. Reuse known terms.
   Fall back to `compact:true` if supported, then full items. Inherit omitted targets from the batch and text from key.
   For ambiguity check the call site or resume without either flag for examples. Flag uncertainty.
   Keep keys and `format_specifiers`. Preserve arguments, substitutions, units, numbers, `%%`, newlines, Markdown and product names.
3. Send every batch-local ID once with batch_id. Use `locale` and `values_by_id` (decimal ID strings to text)
   if advertised, else `translations` rows for exactly each target. Prefer ONE `submit_translation_batch` call per batch with
   `"next_batch":{"limit":250,"lease_seconds":1800,"model_view":true,"defer_advisories":true}` when supported.
   In one client invocation submit, save receipts, inspect diagnostics and show the next entries as above.
   No separate preview, claim or model turn between safe steps. Never combine `next_batch` with `dry_run:true`.
4. Inspect `rejected`, `warnings` and `guidance.issues` even on the last batch. Rejection prevents write and claim.
   Fix the whole batch. On `review_required:true` inspect advisories before retrying. Only a deferred model-view
   commit replaces `guidance.issues` with `guidance.issue_counts` by code. Warnings stay intact.
   On `committed:true` continue until `next_batch.batch_id:null` and `item_count:0` or empty items. Without `next_batch`,
   preview with `dry_run:true`, inspect diagnostics, commit with `dry_run:false` and claim separately. Keep commit receipts.
   Only for exact reconciliation, split nonempty `model_text` on literal LF (never pipes), JSON-parse each line and append
   private JSONL per confirmed write with `file, locale, key, path, status, value`. Separate corrections and uncertain outcomes.
5. Check status near expiry. On `committed:true` with `next_error` or `lease_warning`, check status
   and never resubmit. After a lost reply or directory sync failure check status and verify affected values via `get_key`.
   Match your own receipt before `resume_translation_batch` or `release_translation_batch`.
   Reassess changed or expired inputs. Return counts and unresolved addresses only. Never auto-approve.
   Leave catalog checks and review queues to the coordinator.

### Final check by the coordinator or solo translator

After all workers stop and requests settle, check catalogs sequentially, all assigned locales
together in one report per catalog. Always pass `file_path` and the required `locales`.

```
check_translations({"file_path":"Localizable.xcstrings","locales":["de","fr"]})
```

Read `summary`, `by_locale`, `tracking` and `glossary_status`. Only `problems` are listed, including
missing forms, reservations, blockers, failures, format errors and source changes. Check
`empty_target` in context. Preserve intentional blank translations. Warnings and
terminology issues are counted. Set `include_advisories:true` for their rows (default false).
Start at `offset:0` with `limit` 1–100 (default 20). Until `next_offset` is null, use it as
`offset` with `expected_report_version` from the first `report_version`. Keep filters fixed.
Restart a stale report. If the tool is absent, use status, `validate_translations` and
`get_review_queue` according to the advertised schemas.

Send only problem addresses, source and diagnostics to the relevant worker. Recheck only
changed catalogs. For exact write verification compare current values separately against
journals by file, locale, key and path. Flag duplicate addresses. Repeated wording is fine.
A clean report can include pending drafts. Reserve the full queue for actual review.

### File workflow for large jobs

```sh
xcstrings-mcp translation export --locales de,fr --output batch.jsonl Localizable.xcstrings
xcstrings-mcp translation apply --input batch.jsonl --dry-run Localizable.xcstrings
xcstrings-mcp translation apply --input batch.jsonl Localizable.xcstrings
xcstrings-mcp translation status --locales de,fr Localizable.xcstrings
```

Use a new local JSONL file for each export. Fill only `values` in each row before preview.
Keep JSONL private. Resume with `translation export --batch-id ID --output resumed.jsonl`
or release with `translation release --batch-id ID`, passing the same catalog.
Use the same `--glossary-path` throughout. Use `--no-shared-worker` for direct execution
when local sockets are unavailable. Both modes coordinate reservations.

### Fallback for servers without batch tools, including 4.0.0

```
discover_files({"directory":"."})                         // only if paths are missing or stale
→ parse_xcstrings({"file_path":"Localizable.xcstrings"}) // load into cache
→ list_locales({})                                       // get all locale codes
→ get_coverage({})                                       // see what needs work

For each locale:
  read all get_untranslated pages before writing to capture a finite worklist:
    get_untranslated({"locale":"uk","batch_size":40,"compact":true})
    use compact only if listed in the tool schema, otherwise omit it
    inherit source_text from the unit when absent on a leaf, treat omitted lists as empty
    retain each source_version; preserve existing drafts for review
    inspect leaves and diagnostics; translate each planned leaf once
    submit_translations({"translations":[{"key":"button.save","locale":"uk","expected_source_version":"<copy source_version captured with this input>","path":[],"value":"Зберегти"}]})
    accepted values stay needs_review; do not resubmit them because coverage is incomplete
  validate_translations and report get_review_queue for separate acceptance
```

Coordinate one writer per catalog on older servers. After a conflict, read the current
destination and source before retrying. Never overwrite another worker's draft
automatically. Use the full response for review tokens.

Submission refuses these mistakes in strings with arguments:

- A single percent sign in a string with arguments reads one of them or is not shown. Write `50 %% der` for "50 % der".
- Arguments in another order without their numbers. Write `%2$@ hat %1$lld`.
- A plural form that leaves the number out, which it may do only where the source form does, must number the others: `One file for %2$@`. Without the position the app prints the wrong argument or crashes (`plural_argument_conflict`).
- An argument may move between a text and the forms of its substitution (`%#@n@`), but then submit the text and all its forms in one call.
- A substitution must format the same argument as the source substitution of that name (`substitution_argument_mismatch`).
- `device.other` holds plain text without a substitution.

String Sets (App Shortcuts phrases) cannot be submitted either. Leave them to Xcode and report them.

### Review drafts and track source changes

Native submissions save `needs_review`, preserving text without counting it as complete. Draft generation must process a finite captured worklist once. Do not repeatedly submit existing drafts or approve them merely to improve coverage.

A checkpoint is needed for `approve_translations` and for importing finished XLIFF translations.

1. Preview `sync_source_changes` with `dry_run:true`. **Ask the user before the first run.** The default `review` mode resets every existing translation, in all locales, to `needs_review`. `adopt_existing` keeps their states; choose it when the user trusts them.
2. Apply the chosen mode with `expected` copied from the preview's `input_revisions`. Check `catalog_written`, `checkpoint_written`, `retry_required`, and `phase_error`. Two guarded file writes are not one transaction; on partial failure obtain a fresh preview and retry.
3. Read `get_review_queue`. Inspect source, previous-source evidence, actual draft text, diagnostics, and `get_context`. Missing translations are drafting work, not approval items.
4. Only after review, submit `approve_translations` with each item's `destination` flattened to `key`/`locale`/`path`, `expected_source_version` from `source_version`, and `expected_target_version` from `target_version`. Preview first. Approval changes state only and rejects the entire batch if any item is stale or invalid.
5. After any mutation restart the queue at offset zero. Later unchanged pages require `expected_queue_version` from the same first page. Report unresolved items. Never approve an item whose `value` is empty unless the blank is intentional.

Keep `<catalog>.xcstrings-mcp.json` alongside its catalog in version control: it stores source checkpoints, authored context and bounded pending-review evidence. Source/context edits immediately reduce effective readiness on reads; synchronization persists `needs_review` without losing text. Before initialization existing native ready states retain their counts but are explicitly untracked. External editors can author ready states after a current checkpoint; this is native readiness, not proof of approval through MCP. Pending evidence follows matching content and is not an audit log.

### Author context without inventing facts

Read `get_context` for the current key even when neighbor count is zero. `current` includes the source token, `authored_contexts` exposes the raw record for get-modify-set, and `leaf_contexts` contains exact variation overrides. Explicit neighbors rank before same-screen neighbors and the labeled prefix heuristic. Variable positions/formats are observed; their meanings must be authored.

Use `update_context` with `edits:[{"action":"set","key":"button.save","context":{"context":{"screen":"Editor","role":"button","purpose":"Save the current document"}}}]`. `set` replaces the whole addressed record: preserve unknown fields and leaf overrides when editing. Preview with `dry_run:true`, then pass the preview `input_revisions` as `expected`. `remove` deletes one authored record. Authored context changes invalidate source versions and require tracked translations to be reviewed. Screenshot references are inert metadata; they are not fetched or analyzed.

### Add a new language

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ add_locale({"locale":"uk"})                            // creates empty entries
→ get_untranslated({"locale":"uk","batch_size":50})      // fallback if batch tools are unavailable
→ submit_translations({"translations":[{"key":"button.save","locale":"uk","expected_source_version":"<copy source_version captured with this input>","value":"Зберегти"}]})
→ get_review_queue({"locale":"uk"})                   // drafts await separate review
→ get_coverage({})                                      // drafts remain incomplete
```

`add_locale` creates empty entries, as Xcode does. An app built before they are filled shows blank
text in that language, so tell the user to ship it only when `get_coverage` is complete.

### Remove a language

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ list_locales({})                                      // confirm locale code
→ remove_locale({"locale":"fr"})
```

### Check coverage & audit

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"}) for each file
→ get_coverage({})                                      // per-locale percentages
→ validate_translations({})                             // format specifier errors, plural issues
→ get_stale({"locale":"uk"})                          // unused/removed keys to clean up
```

`validate_translations` does not report missing, draft or blank texts; `get_untranslated` does.

To see which source keys Xcode changed while you worked, call `get_diff({})` before any other tool:
other reads refresh the cache, after which the diff is empty.

Use built-in prompt `localization_audit` for full automated audit.

### Fix validation errors

Use built-in prompt: `fix_validation_errors`
Or manually:
```
validate_translations({})
→ search_keys({"pattern":"button.save","locale":"uk"})
→ submit_translations({"translations":[{"key":"button.save","locale":"uk","expected_source_version":"<copy source_version captured with this input>","value":"Зберегти"}]})
```

### Handle plurals, devices, substitutions, and chains

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ get_plurals({"locale":"uk"})                        // inspect leaves[].path and diagnostics
→ submit_translations({"translations":[
    {"key":"phone_items","locale":"uk","expected_source_version":"<copy source_version captured with this input>","path":[{"device":"iphone"},{"plural":"few"}],"value":"%lld елементи"},
    {"key":"bird_count","locale":"uk","expected_source_version":"<copy source_version captured with this input>","path":[{"substitution":"BIRDS"},{"plural":"other"}],"value":"%arg птаха"}
  ],"dry_run":true})
→ inspect rejected/warnings, then submit with dry_run=false
```

Copy paths returned by the tools. `path: []` means the root stringUnit. Omit `path` for legacy simple requests or `plural_forms`/`substitution_name` aggregates; never combine those selectors with `path`. Preserve each leaf's own format arguments and substitution metadata. Native `accepted` counts input requests; `accepted_destinations` identifies actual key/locale/path leaves. Use `continue_on_error:false` for an all-or-nothing native batch.

All seven devices are supported: iphone, ipad, mac, applewatch, appletv, applevision, other. Supported chains include device→plural. Device text can reference substitutions declared at the localization root; their leaf paths start with `substitution`, independently of the device path. Nested substitutions inside a device branch are unsupported. A plural case cannot have further variations; device.other is a simple fallback. Target-only variations are valid. Unknown fields survive editing, but unsupported axes/shapes and unknown locales remain diagnostic and incomplete.

**Use the returned CLDR 48.2.1 requirements:** Ukrainian one/few/many/other, English one/other, French one/many/other, Japanese other. These completion recommendations exceed Xcode's compiler minimum in some locales. All required leaves must be translated or machine_translated; intentional empty text in those states is complete. Missing, new, needs_review, and unknown states are incomplete. Do not overwrite an intentional blank or mark source fallback text translated merely to increase coverage.

### Add new localization keys

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ add_keys({"keys":[{"key":"button.save","source_text":"Save","comment":"Save button title"}]})
→ get_untranslated({"locale":"uk"}) for each locale
→ submit_translations({"translations":[{"key":"button.save","locale":"uk","expected_source_version":"<copy source_version captured with this input>","value":"Зберегти"}]})
```

### Extract hardcoded strings from Swift code

Use built-in prompt: `extract_strings`
This scans Swift source for hardcoded user-facing strings and adds them to `.xcstrings`.

### Migrate from legacy .strings / .stringsdict

```
discover_files({"directory":"."})                        // finds .xcstrings AND .strings files
→ import_strings({
    "directory":"./Resources",
    "source_language":"en",
    "output_path":"Localizable.xcstrings",
    "dry_run":true
  })                                                   // preview first, no writes
→ review dry_run output carefully
→ import_strings({
    "directory":"./Resources",
    "source_language":"en",
    "output_path":"Localizable.xcstrings"
  })                                                   // actual write
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ get_plurals({"locale":"uk"})                        // verify .stringsdict plural rules imported
→ get_untranslated({"locale":"uk"}) for remaining gaps
→ submit_translations({"translations":[{"key":"button.save","locale":"uk","expected_source_version":"<copy source_version captured with this input>","value":"Зберегти"}]})
```

Supports UTF-8 and UTF-16, merge into existing `.xcstrings`. Counters in the result cover only keys the run added.

One catalog holds one table. If `directory` has several (`Localizable`, `InfoPlist`, ...), the import is refused and lists them: run once per table with `"table":"InfoPlist"` and a matching `output_path` (CLI: `--table`).

Migrated keys default to `"extractionState": "migrated"`. Xcode string symbol generation (`STRING_CATALOG_GENERATE_SYMBOLS`) only covers `manual` keys, so if the project uses generated symbols, import with `"extraction_state":"manual"` (CLI: `migrate --extraction-state manual`):

```
→ import_strings({
    "directory":"./Resources",
    "source_language":"en",
    "output_path":"Localizable.xcstrings",
    "extraction_state":"manual"
  })                                                   // keys created by this run become manual
```

- Only keys created by the run get the state; keys already in the output keep theirs. To switch an already-migrated catalog, delete the output and its `<catalog>.xcstrings-mcp.json` sidecar if one exists, then migrate again and run `sync_source_changes`. A leftover sidecar keeps the old tracking, so re-imported translations come back `translated` and skip review. Do this before translating: it discards everything changed since the first migration, including later translations, review approvals, authored context, comments and `generatesSymbol` flags.
- Xcode never marks `manual` keys stale and won't adopt them as automatically extracted.
- Symbol generation can then fail the build for keys that collide after camel-casing (`Cancel`/`cancel`) and Swift-reserved keys (`self`, `Type`). Set `"generatesSymbol": false` on those keys, and run `mkdir -p <dir> && xcrun xcstringstool generate-symbols <catalog> -o <dir> -l swift` after migrating to check.

### Export for external translators (XLIFF)

Synchronize source tracking before exporting. Save the returned `source_versions` map together with the XML; it belongs to this catalog identity and this export. Import requires that captured map, including every imported key. Never replace old tokens with current ones to force outdated work through. CLI export also writes a `.source-versions.json` companion; CLI import requires `--source-versions PATH`.

Keys that cannot be exported are listed in `skipped` with a reason while the others are written; tell the user about them.

Export supports Apple XLIFF 1.2 IDs for simple, plural, device, substitution, and supported chained leaves. It includes incomplete leaves by default; set `untranslated_only:false` for all leaves. Set `original` to the exact file scope expected by the recipient.

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ export_xliff({"locale":"uk","original":"App/Localizable.xcstrings","output_path":"translations_uk.xliff"})
```

### Import back from translators (XLIFF)

Import one exact `original` when several catalog scopes exist; omitted selection is allowed only for one distinct scope. Do not guess a basename. Keys marked `shouldTranslate: false` are left alone and listed in `skipped`; targets in a `rejected-*` state become drafts. Check `skipped_scopes`, `rejected`, `accepted_destinations`, and `missing_targets`. Import is all-or-nothing for the selected scope, using a fresh catalog and conditional atomic write. Rejection, stale-write failure, and dry run do not change the catalog or active cache.

Draft new/needs-review targets retain their text and state; translated + leveraged-mt maps to machine_translated. Missing target is a no-op, but an explicit empty translated target intentionally clears a leaf and is complete. This also applies to the exact empty catalog key. Xcode may skip drafts; do not mistake its behavior for the server's import policy. XLIFF accepted/exported counts are trans-units, which may share a catalog key.

Ambiguous destinations, duplicate IDs after XML normalization, malformed structures/namespaces, unsupported states, opaque inline placeholders, and unsafe shapes fail before writes. The importer accepts Xcode’s source-less plural units only when they contain a target and resolve to an existing target plural leaf; source-less simple units remain invalid. XLIFF 2.x is unsupported. Xcode can silently ignore literal keys that look like valid variation IDs or lose target-only substitution leaves. Unsafe literal-ID exports and delimiter-bearing substitution names fail safely; ordinary keys containing `|==|` remain supported. Keep native typed paths for supported catalogs that cannot safely roundtrip through Xcode, and compare changed content after external imports.

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ import_xliff({"xliff_path":"translations_uk.xliff","original":"App/Localizable.xcstrings","expected_source_versions":{"button.save":"<copy this key from the saved export source_versions map>"},"dry_run":true})
→ review result, then repeat with dry_run=false
→ validate_translations({})
→ get_coverage({})
```

### Manage glossary for consistent terminology

```
get_glossary({"source_locale":"en","target_locale":"uk"}) // check existing terms
→ update_glossary({
    "source_locale":"en",
    "target_locale":"uk",
    "entries":{"Dashboard":"Панель","Settings":"Налаштування"},
    "expected_revision":"<copy revision from get_glossary>",
    "dry_run":true
  })
```

Preview, inspect `rejected`, then apply with `dry_run:false` and the same captured revision. Rich `upsert` rules support `preferred`, `forbidden`, `do_not_translate`, source/accepted variants and scoped exceptions. Checks are advisory: `status:unavailable` means policy could not be evaluated, while `absent` means no policy exists. Legacy files migrate only on explicit update.

**Always consult glossary before translating to ensure brand/product term consistency.**

### Clean up stale/unused keys

Use built-in prompt: `cleanup_stale`
Or manually:
```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ get_stale({"locale":"en","batch_size":100})
→ review stale keys
→ delete_keys({"keys":["unused_key_1","unused_key_2"]})
→ get_coverage({})                                      // verify no impact
```

### Rename a key (after Swift refactoring)

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ search_keys({"pattern":"old_key_name","locale":"uk"}) // find the key
→ rename_key({"old_key":"old_key_name","new_key":"new_key_name"})
```

Translations, their review state and authored context are kept. If the response says
`source_text_changed: true`, the key had no source text of its own: users now see the new name in the
source language, and its translations need review. Add the old text as source text if that is not
wanted, and change the key in the Swift code as well.

### Inspect a specific key

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ get_key({"key":"button.save"})                         // all locales at once
```

Returns source text, comment, and per-locale translation states, leaves, and diagnostics.

### Fix broken translations

```
discover_files({"directory":"."})
→ parse_xcstrings({"file_path":"Localizable.xcstrings"})
→ validate_translations({})
→ delete_translations({"keys":["broken_key"],"locale":"uk"}) // reset to untranslated
→ get_untranslated({"locale":"uk"})                            // re-translate
→ submit_translations({"translations":[{"key":"broken_key","locale":"uk","expected_source_version":"<copy source_version captured with this input>","value":"Виправлено"}]})
```

### Merge conflicting String Catalog branches

During a git merge, take the three versions from the index. The conflicted file itself can be the
`output_path`; the input paths must be absolute or below the working directory.

```sh
git show :1:App/Localizable.xcstrings > /tmp/base.xcstrings
git show :2:App/Localizable.xcstrings > /tmp/current.xcstrings
git show :3:App/Localizable.xcstrings > /tmp/incoming.xcstrings
```

```
merge_xcstrings({
    "base_path":"/tmp/base.xcstrings",
    "current_path":"/tmp/current.xcstrings",
    "incoming_path":"/tmp/incoming.xcstrings",
    "output_path":"/tmp/merged.xcstrings",
    "dry_run":true
  })
→ review conflicts and introduced_validation_issues
→ copy each complete `conflicts[].id` and the complete `expected_fingerprints`
  values from that same dry-run; never construct, shorten, or reuse them
→ merge_xcstrings({
    "base_path":"/tmp/base.xcstrings",
    "current_path":"/tmp/current.xcstrings",
    "incoming_path":"/tmp/incoming.xcstrings",
    "output_path":"/tmp/merged.xcstrings",
    "dry_run":false,
    "resolutions":[{"conflict_id":"merge-v1:<placeholder; copy exact dry-run conflicts[].id over this entire string>","choice":"current"}],
    "expected_fingerprints":{
      "base":"sha256:<placeholder; copy exact dry-run expected_fingerprints.base over this entire string>",
      "current":"sha256:<placeholder; copy exact dry-run expected_fingerprints.current over this entire string>",
      "incoming":"sha256:<placeholder; copy exact dry-run expected_fingerprints.incoming over this entire string>",
      "output":null
    }
  })
→ parse_xcstrings({"file_path":"/tmp/merged.xcstrings"})
→ validate_translations({})
```

`invalidated_destinations` lists translations that became drafts because the merged source text is
not the one they were made for: review them. If the `.xcstrings-mcp.json` file conflicts too, do not
merge it by hand. Keep one side, then preview `sync_source_changes`; authored context and pending
reviews of the other side are lost, so tell the user.

The `merge-v1:` and `sha256:` placeholders above show the exact wire shape. Overwrite each entire quoted placeholder, including the displayed prefix, with the exact complete string returned by dry-run. Never invent conflict values or edit the raw catalog. Choose only one authored side. Repeat dry-run after any stale-fingerprint error; do not reuse old fingerprints. A CLI dry-run with unresolved conflicts emits the JSON report but exits with status 2. Both merge and native typed mutation preserve unknown fields and existing member order.

---

## Error Handling

| Error | Action |
|---|---|
| `unknown field` | The tool does not take that argument and nothing ran. Many edits have no `dry_run` |
| `locale not found` | Use a code from `list_locales`; `add_locale` creates new ones |
| Several tables found | Run `import_strings` once per `table`, each with its own `output_path` |
| `unsupported_workflow_version` | The checkpoint file was written by 4.x and this server is older: update it |
| File too large | Raise `XCSTRINGS_MAX_FILE_SIZE_MB` (default 50) in the server's environment |
| File is read-only | Ask the user; do not change permissions yourself |
| `parse_xcstrings` fails | Check path from `discover_files`, verify file exists |
| `submit_translations` write error | Cooperating writers wait on the stable lock; on an actual error, re-read the file and follow the reported filesystem cause |
| path resolves to an internal sidecar | Use the real `.xcstrings` catalog path; never target an `xcstrings-mcp` lock or temp file |
| `validate_translations` returns errors | Use `fix_validation_errors` prompt |
| `import_strings` encoding error | Verify the input is supported UTF-8 or UTF-16; encoding is detected automatically |
| XLIFF rejected or stale write | No selected translations were written; resolve diagnostics and preview again against fresh catalog bytes |
| Unsupported locale or variation diagnostics | Preserve the catalog data and report the unsupported shape; never claim complete coverage |
| `merge_xcstrings` reports conflicts | Choose `current`, `incoming`, or `base` for every stable conflict ID, then apply with fresh fingerprints |
| `merge_xcstrings` reports stale fingerprints | Discard the failed apply inputs, run a new dry-run, and never retry apply with the old fingerprint object |
| MCP tool not found | Ask user to run `brew install Murzav/tap/xcstrings-mcp` |

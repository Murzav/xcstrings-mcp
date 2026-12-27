# 🌐 xcstrings-mcp

MCP server for iOS/macOS .xcstrings (String Catalog) localization. Parse, translate, validate, and export from any AI coding assistant.

[![CI](https://github.com/Murzav/xcstrings-mcp/actions/workflows/ci.yml/badge.svg)](https://github.com/Murzav/xcstrings-mcp/actions/workflows/ci.yml)
![Coverage](https://img.shields.io/endpoint?url=https://gist.githubusercontent.com/Murzav/b7cd209fd268df81711e04622ff051e8/raw/coverage.json)
[![Crates.io](https://img.shields.io/crates/v/xcstrings-mcp)](https://crates.io/crates/xcstrings-mcp)
[![Downloads](https://img.shields.io/crates/d/xcstrings-mcp)](https://crates.io/crates/xcstrings-mcp)
[![MSRV](https://img.shields.io/badge/MSRV-1.88-blue)](https://blog.rust-lang.org/)
[![License](https://img.shields.io/crates/l/xcstrings-mcp)](LICENSE-MIT)
[![MCP](https://img.shields.io/badge/MCP-compatible-green)](https://modelcontextprotocol.io)

![The server lists missing German texts, refuses a translation that lost its argument, and marks the drafts complete after a review](assets/demo.gif)

<sub>A scripted conversation; the tool calls and their results are real. Recorded with [`assets/demo.tape`](assets/demo.tape).</sub>

## Why this exists

`.xcstrings` files are big JSON. Loading one whole into a model burns a noticeable chunk of the context window for almost no reason — most translation work touches a handful of keys at a time. Hand-editing is also fragile: Xcode formats these files in a very specific way (the `" : "` spacing, key order), and a stray reformat shows up as pure diff noise on the next commit. And then there are CLDR plurals, where every locale wants its own subset of `zero/one/two/few/many/other` — easy to miss, painful to debug.

xcstrings-mcp is a small Rust process that sits between the assistant and the file. The assistant calls structured tools to read a batch, validate translations, and write atomically while preserving catalog data and Xcode's JSON formatting.

## Features

- 38 MCP tools, 8 prompts, and 13 CLI commands for the full translation lifecycle
- Batch translation that fits the context window: pull 50–100 keys at a time
- Recursive Apple plural, device, substitution, and supported chained variations, with typed paths for individual translation leaves
- Format-argument and CLDR plural validation that follows Foundation: lost, swapped or mistyped arguments are refused, also inside plural and substitution forms and next to unspaced Chinese, Japanese or Korean text (`%lld日`)
- Atomic writes with Xcode's `" : "` colon spacing; known/unknown fields, explicit defaults/nulls, and member order survive edits (BOM stripped on read and never re-emitted)
- Legacy migration from `.strings` and `.stringsdict` (UTF-8/UTF-16, plural rules, positional specifiers), one catalog per table
- Apple XLIFF 1.2 variation IDs, exact file scopes, draft text/state preservation, and all-or-nothing import with stale-write detection; strict XML structure/namespaces and fully unqualified legacy input remain supported
- Glossary support so terminology stays consistent across locales
- Conservative ordered three-way catalog merge with stable conflicts, dry-run fingerprints, and compare-and-swap apply
- Tested with Claude Code, Cursor, VS Code + Copilot, Windsurf, Zed, and OpenAI Codex; should work with any MCP client

## Quick Start

### Install

```sh
brew install Murzav/tap/xcstrings-mcp
# or
cargo install xcstrings-mcp
# or
cargo binstall xcstrings-mcp
```

### Configure

<details>
<summary><strong>Claude Code</strong></summary>

```sh
claude mcp add xcstrings-mcp -- xcstrings-mcp
```
</details>

<details>
<summary><strong>Cursor</strong></summary>

Add to `.cursor/mcp.json`:
```json
{
  "mcpServers": {
    "xcstrings-mcp": {
      "command": "xcstrings-mcp",
      "args": []
    }
  }
}
```
</details>

<details>
<summary><strong>Windsurf</strong></summary>

Add to `~/.codeium/windsurf/mcp_config.json`:
```json
{
  "mcpServers": {
    "xcstrings-mcp": {
      "command": "xcstrings-mcp",
      "args": []
    }
  }
}
```
</details>

<details>
<summary><strong>VS Code + Copilot</strong></summary>

Add to `.mcp.json` in the workspace root:
```json
{
  "mcpServers": {
    "xcstrings-mcp": {
      "type": "stdio",
      "command": "xcstrings-mcp",
      "args": [],
      "tools": ["*"]
    }
  }
}
```

An existing `.vscode/mcp.json` with a `servers` object keeps working until VS Code removes that format ([documentation](https://code.visualstudio.com/docs/agents/reference/mcp-configuration)).
</details>

<details>
<summary><strong>Zed</strong></summary>

Add to Zed settings (`settings.json`):
```json
{
  "context_servers": {
    "xcstrings-mcp": {
      "command": "xcstrings-mcp",
      "args": []
    }
  }
}
```
</details>

<details>
<summary><strong>OpenAI Codex</strong></summary>

```sh
codex mcp add xcstrings-mcp -- xcstrings-mcp
```

This adds the server to `~/.codex/config.toml`:
```toml
[mcp_servers.xcstrings-mcp]
command = "xcstrings-mcp"
```
</details>

<details>
<summary><strong>Any MCP client (generic)</strong></summary>

xcstrings-mcp communicates via stdio using JSON-RPC. Point your MCP client to the binary:
```
command: xcstrings-mcp
transport: stdio
```
</details>

### Upgrading to 4.0

Upgrade everyone who shares a catalog at the same time: 4.0 writes the `.xcstrings-mcp.json` file in a smaller format that 3.x refuses to use. No manual conversion is needed. These changes can affect scripts and prompts:

- Tools refuse arguments they do not declare. `add_locale` with `dry_run: true` used to ignore the argument and write the file.
- Migrating a directory with several tables needs `--table` / `table`; run it once per table.
- `validate` fails for a locale that the catalog does not contain, and reports more translations that break at run time. Some translations that passed before now have errors.
- `export` writes the keys it can, lists the others in `skipped` and then exits with 2.
- `total_keys` in a migration report counts the keys that the run added.
- Conflict IDs of `merge` can differ from 3.x, so repeat saved dry runs.

The [changelog](CHANGELOG.md) has the complete list, the fix for each new validation error, and the changes in the Rust API.

<details>
<summary><strong>Upgrading from 2.x to 3.0</strong></summary>

Version 3 separates drafting from acceptance. Native `submit_translations` now saves `needs_review`, and every request requires `expected_source_version` copied from the input key's `source_version`. A source or authored-context edit invalidates that token. Read the new source and reconsider the translation after rejection; copying a fresh token onto an old answer defeats the protection.

- Initialize tracking with `sync_source_changes`: preview, then apply with `expected` copied from `input_revisions`. The default `review` mode preserves text and marks **all existing ready translations** for review. Choose `adopt_existing` only when deliberately trusting existing native states; their historical freshness remains unknown.
- Review existing drafts with `get_review_queue`, then explicitly call `approve_translations` with exact key/locale/path and captured source/target versions. Approval changes state only. After mutations restart queue pagination at offset zero; subsequent unchanged pages require `expected_queue_version`.
- `export_xliff` returns the captured `source_versions` map. Pass it as `expected_source_versions` on import. CLI export writes a companion map, and CLI import now requires `--source-versions PATH`. Ready imports require a current checkpoint. Maps bind to the canonical catalog identity, so exporting a copy does not authorize importing into a different catalog.
- `get_context` now returns a package with `current`, authored facts, variables, terms and neighbors, rather than just a neighbor array. `validate_translations` and CLI `validate --json` return an object: read the previous validation array from `reports`; `terminology`, `tracking`, freshness lists and `input_revisions` are separate fields.
- `update_glossary` apply requires `expected_revision` from a read or preview. Existing maps read without rewriting; explicit updates migrate them to structured schema 2. Preserve unknown metadata when replacing rules.

Keep the new `<catalog>.xcstrings-mcp.json` sidecar with the catalog in version control. It contains portable source snapshots, authored context and pending-review evidence. Reads account for source/context changes without rewriting the catalog. Synchronization writes the catalog first and the checkpoint second, each guarded against stale inputs. These are two writes, not a cross-file transaction: inspect `retry_required`/`phase_error` and preview again after partial failure. Locks coordinate cooperating writers; external applications may ignore those locks.

Before initialization, native ready states still count and are labeled untracked. With a current checkpoint, a ready state authored by an external editor is accepted as native readiness, not evidence of MCP approval. Pending-review evidence follows matching target content; it is bounded change context, not a historical event log. An unobserved external ready-to-draft cycle with identical content cannot be distinguished from the prior draft.

Rust callers must populate `CompletedTranslation::expected_source_version` and pass captured maps through `xliff_operation::ImportOptions`. Use `CatalogSnapshot`, guarded operations and `FileStore::write_if_inputs_match` for workflow-aware integration; pure catalog helpers do not perform I/O revision checks. Custom stores default to rejecting guarded writes until they implement the contract. The binary name, stdio configuration, Rust 1.88 minimum and recursive catalog model remain unchanged.
</details>

<details>
<summary><strong>Upgrading from 1.x to 2.0</strong></summary>

The binary name and stdio MCP configuration are unchanged. Rust applications that embed `XcStringsMcpServer` need Rust 1.88 or newer and a compatible `rmcp` 3.4 dependency:

```toml
rmcp = { version = "3.4", features = ["server", "transport-io", "macros"] }
```

`rmcp` 2.x and 3.x expose distinct Rust traits and response types, so an embedder compiled against `rmcp` 2.x must update its direct dependency before adopting this release.

The public catalog model is recursive. Catalog maps use `model::xcstrings::OrderedMap` (`IndexMap`), and plural/device branches are `Localization` values with optional `string_unit`, nested variations, and substitutions. Replace old map types and leaf struct literals accordingly. Use `XcStringsFile::new`, `StringUnit::new`, `Localization::with_unit`, or `..Default::default()` for new catalog objects; retain `extra` and `layout` when changing parsed objects. Rust `CompletedTranslation` literals need `path: None` for legacy requests or `Some(vec![...])` for an explicit leaf.

For full Apple XLIFF import in Rust, use `service::xliff::parse_document` followed by catalog-aware `service::xliff::plan_import`, or `xliff_operation::execute_import` with a `FileStore` for the conditional atomic write. The retained `service::xliff::import_xliff` adapter returns flattened simple translations. It rejects Apple-delimited IDs, multiple file originals, and draft, machine-translated, or unsupported target states instead of discarding their semantics; explicit empty ready targets are retained. Migrate callers that need full variation, scope, and state support to the catalog-aware API.

MCP inspection adds `leaves` and `diagnostics`; existing summary fields remain available. Native `accepted` counts submitted requests, while XLIFF `accepted`/`exported_count` count translation units. Use `accepted_destinations` for concrete key/locale/path identities. XLIFF import now rejects the entire selected scope on any invalid unit, imports draft states, and treats an explicit empty target as intentional text. Missing targets remain no-ops. The application release number is independent of the catalog's `version` field, which native edits preserve.

The public `XcStringsError` enum is now non-exhaustive so future error variants do not create the same source break. Downstream matches must add a wildcard arm:

```rust
match error {
    XcStringsError::FileNotFound { .. } => handle_missing(),
    XcStringsError::InvalidFormat(message) => handle_invalid(message),
    _ => handle_other(),
}
```
</details>

## Usage

For missing translations, pass the catalog path directly to [translation batches](TRANSLATION.md).
One request can reserve several languages, even with multiple agents sharing the same catalog.

```
get_translation_status → get_translation_batch → submit_translation_batch → check_translations
```

Check `tools/list` first. For drafting, prefer [`model_view:true`](TRANSLATION.md#model-view)
where supported on `get_translation_batch`, `resume_translation_batch` and
`submit_translation_batch.next_batch`. Print `model_text` once as-is. Each JSON
line starts with a batch-local ID followed by up to ten consecutive entries.
Keep the keys and consult `details` by ID for context, rules and per-item targets.
Fall back to `compact:true` where advertised, then full items.

If `submit_translation_batch` accepts `next_batch`, claim once, then submit and
reserve more work in one call per batch. For example, a German worker with two
items and support for `values_by_id` and model view can send

```json
{"file_path":"Localizable.xcstrings","batch_id":"<batch_id>","locale":"de","values_by_id":{"1":"Speichern","2":"Öffnen"},"next_batch":{"limit":40,"lease_seconds":1800,"model_view":true}}
```

`next_batch: {}` inherits the original locales and defaults to 40 keys, 1,800
seconds, full items and `defer_advisories:false`. Never combine it with
`dry_run:true`. A rejection prevents both the write and the next reservation.
Warnings or glossary issues pause the batch by default with `committed:false`,
`dry_run:true`, `review_required:true` and no next batch. Inspect the diagnostics,
correct the text or retry with `defer_advisories:true` inside `next_batch`.
Only a committed model-view submission with deferred advisories replaces
`guidance.issues` with `guidance.issue_counts` by code. Warnings are unchanged.
For full advisory rows use `check_translations` with `include_advisories:true`.

Success adds `committed:true` and a new claim under `next_batch`. Save each
claim receipt and use its new IDs. When `batch_id` is null and `item_count` is
zero (or `items` is empty), check status for other reservations and blockers.
If `next_error` or `lease_warning` accompanies `committed:true`, check status and
never resubmit the saved batch. After a lost reply check status and verify
affected values with `get_key`. Resume only a claim matching your own receipt.
On older batch servers omit `next_batch`, preview, inspect diagnostics, commit
and claim separately.

For parallel work assign one locale per worker and share the verified paths and
schemas. After workers finish, run `check_translations` once per catalog with all
target locales. Its paged report covers missing forms, structure, format
arguments and terminology. Valid drafts stay pending for human review.

For direct edits and review, use the existing workflow.

1. Parse the `.xcstrings` once to cache it.
2. Capture a finite worklist and source versions before writing.
3. Submit each planned translation once. The server validates and atomically saves drafts.
4. Inspect context and the review queue, then explicitly approve reviewed drafts. Drafts remain incomplete in coverage; do not loop over them or auto-approve to reach 100%.

```
parse_xcstrings → sync_source_changes → get_untranslated → submit_translations
get_review_queue → review source/context/text → approve_translations
```

The first `sync_source_changes` decides what happens to translations you already have. Its default mode, `review`, sends all of them, in every language, back to `needs_review`. Pass `mode: "adopt_existing"` to keep them as they are.

Commit the `<catalog>.xcstrings-mcp.json` file that it creates together with the catalog. Lock files stay behind after writes; ignore them:

```gitignore
*.xcstrings-mcp.lock
```

Parse only the catalogs you want in the session cache. The server keeps them all in memory and tracks which is "active". `list_files` shows what's loaded. If the same displayed symlink is retargeted and parsed again, its obsolete canonical identity is evicted so the list contains one current entry.

## Tools

Every tool carries MCP annotations (`readOnlyHint`, `destructiveHint`), so a client can run reads freely and ask before edits.

| Tool | Description |
|------|-------------|
| `parse_xcstrings` | Parse and cache `.xcstrings` file |
| `get_translation_batch` | Reserve missing forms and receive local IDs, context and terminology |
| `submit_translation_batch` | Validate and save drafts atomically, optionally reserving the next batch |
| `get_translation_status` | Check progress by locale or list active batches across a catalog |
| `check_translations` | Check multiple locales in one snapshot and return totals with only problem rows |
| `resume_translation_batch` | Retrieve an active batch after a restart |
| `release_translation_batch` | Return an abandoned assignment to the queue |
| `get_untranslated` | Get untranslated strings with batching; `format_specifiers` lists definite arguments only |
| `submit_translations` | Validate and save drafts atomically; blocking format failures go to `rejected[]`, accepted percent-prose ambiguities to `warnings[]` |
| `get_coverage` | Per-locale coverage statistics |
| `get_stale` | Find stale/removed keys; `format_specifiers` excludes percent-in-prose ambiguities |
| `validate_translations` | File-wide errors/warnings using the same simple, plural, and substitution format rules as submit |
| `list_locales` | List locales with stats |
| `add_locale` | Add new locale with empty translations, which an app shows as blank text until they are filled |
| `remove_locale` | Remove a locale from all entries |
| `get_plurals` | Extract keys needing plural translation with definite-only `format_specifiers` |
| `get_review_queue` | Existing drafts, exact versions and previous-source evidence |
| `approve_translations` | Approve reviewed drafts without changing their text |
| `sync_source_changes` | Record the current sources; translations of changed sources go back to review |
| `update_context` | Set/remove authored context with revision guards |
| `get_context` | Current source, authored context, variables, relevant terms and neighbors |
| `list_files` | List all cached files with active status |
| `get_diff` | Source keys changed on disk since the last read; call it before other tools, which refresh the cache |
| `get_glossary` | Get translation glossary entries for a locale pair |
| `update_glossary` | Add or update glossary terms |
| `export_xliff` | Export supported Apple translation leaves and variation IDs to XLIFF 1.2 |
| `import_xliff` | Import one exact catalog scope atomically, preserving target text and translation states |
| `import_strings` | Migrate legacy `.strings`/`.stringsdict` files to `.xcstrings` |
| `search_keys` | Search keys by substring; `format_specifiers` lists definite arguments only |
| `create_xcstrings` | Create a new empty .xcstrings file |
| `add_keys` | Add new localization keys with source text |
| `discover_files` | Find .xcstrings and legacy .strings/.stringsdict files |
| `update_comments` | Update developer comments on localization keys |
| `delete_keys` | Delete localization keys and all their translations |
| `delete_translations` | Remove translations for specific keys in a locale, resetting to untranslated |
| `get_key` | Get all translations for a specific key across all locales |
| `rename_key` | Rename a localization key, keeping translations, review state and context |
| `merge_xcstrings` | Three-way semantic merge of complete catalogs with stable conflicts, resolutions, validation delta, and exact-byte CAS apply |

### Large translation jobs

For direct submissions without reservations, request `get_untranslated({"locale":"de","batch_size":40,"compact":true})`.
Use the unit's `source_text` unless a leaf supplies its own. Missing `diagnostics`,
`format_specifiers` and `substitutions` lists are empty. Keep the unit's `source_version`
and each required leaf's exact `path`. An empty `new` value is a normal untranslated
slot. Existing drafts still need review. The compact view omits leaf workflow tokens
and reports `native_state` only if it differs from the effective state. Leave
`compact` off for the full review metadata. Both views use identical validation on submit.

Separate processes can translate different locales of the same catalog. Filesystem
`submit_translations`, `submit_translation_batch` and `approve_translations` calls register in a per-catalog FIFO before validation and
commit. Order starts at registration, not model invocation. Waiting times out after
30 seconds. For direct `submit_translations`, a change to the same key and locale during the wait rejects the batch,
even if it affected a different plural form. Re-read the destination before retrying.
This does not detect a destination edit that predates submission. A source change
still requires a fresh `expected_source_version`.

The queue uses temporary hidden `*.xcstrings-mcp.lock` tickets next to the file.
The next submission clears abandoned tickets. Leave stable lock files in place.
Dry runs skip the queue. Other commands, older clients and external editors do not
join it. Exact input checks run again before rename, but an editor that ignores the
locks can still race the final rename.

### Translating Apple variations

Inspect `leaves` from `get_untranslated`, `get_plurals`, or each locale in `get_key.translations`. Each leaf includes its typed `path`, source text, current value/state when present, required/completion flags, and substitution metadata. Copy the returned path into a submission:

```json
{"translations":[
  {"key":"items","locale":"fr","expected_source_version":"<copy captured source_version>","path":[{"plural":"many"}],"value":"%lld éléments"},
  {"key":"phone_items","locale":"fr","expected_source_version":"<copy captured source_version>","path":[{"device":"iphone"},{"plural":"other"}],"value":"%lld éléments"},
  {"key":"bird_count","locale":"fr","expected_source_version":"<copy captured source_version>","path":[{"substitution":"BIRDS"},{"plural":"one"}],"value":"%arg oiseau"}
],"dry_run":true}
```

`path: []` explicitly selects the root `stringUnit`. Omitting `path` retains legacy simple submissions and `plural_forms`/`substitution_name` aggregates; do not mix those selectors with `path`. Preserve the format arguments shown for that leaf, including `%arg` where present. Duplicate or overlapping destinations are rejected. For an all-or-nothing native batch, set `continue_on_error: false`.

Supported device categories are `iphone`, `ipad`, `mac`, `applewatch`, `appletv`, `applevision`, and `other`. Supported chains include device→plural. Device text can reference substitutions declared at the localization root; their leaf paths start with `substitution`, independently of the device path. Nested substitutions inside a device branch are unsupported. A plural case cannot be further varied, and `device.other` must be a simple fallback. Source and target may use different valid shapes, including target-only variations. Unknown fields and enum values survive native edits; unsupported axes/shapes and unknown locales remain diagnostic and incomplete.

Coverage requires every required leaf to be `translated` or `machine_translated`. Explicit empty text in either state is complete; missing, `new`, and `needs_review` leaves are incomplete. Required plural categories come from pinned CLDR 48.2.1: for example Ukrainian requires `one/few/many/other`, and French `one/many/other`. These are completeness recommendations, not Xcode's minimum compiler requirements. Successful compilation alone does not prove translation completeness.

Validation refuses text that Foundation would print wrongly or crash on. The usual fixes:

| Error | Fix |
|-------|-----|
| `unescaped_percent` | `50 % der` reads an argument in a string that has some, and other single signs are not shown: write `50 %% der` |
| `plural_argument_conflict` | The form leaves the number out: number the others, `One file for %2$@`. If the source form shows the number, show it too |
| `substitution_argument_mismatch` | Give the substitution the `argNum` of the source, or a name the source does not use |
| `format_specifier_count_mismatch` | Show the same arguments as the source |

### Context and terminology

`get_context` always includes the current key, even with zero neighbors. Author screen, role, purpose, variable meanings, explicit neighbors and leaf overrides through `update_context`. Set replaces a complete record: read `authored_contexts`, preserve unknown fields, preview the edit, then apply with `expected` from `input_revisions`. Positional arguments and substitution names come from actual format strings; meanings stay unknown unless authored. Neighbor provenance distinguishes explicit relationships, shared screens and the prefix heuristic. Screenshot references are inert metadata; the server does not fetch images or infer UI facts.

Glossary rules support preferred and forbidden terms, do-not-translate names, accepted inflections, source variants, exact key/path or authored screen/role scopes, and scoped exceptions with reasons. Matching is deterministic and case-sensitive with Unicode normalization; choose word or literal matching explicitly. Format placeholders are masked. Checks report advisory diagnostics on submission, import, approval and validation without silently rewriting text. Missing policy is `absent`; unreadable or malformed policy is `unavailable`, never a false clean result. Unknown context needed for a scoped rule is reported as unevaluated.

### Apple XLIFF workflow

Importing finished translations needs a source checkpoint, which only the `sync_source_changes` tool creates; the CLI has no command for it.

Export defaults to incomplete leaves; keys that XLIFF cannot express are listed in `skipped` while the others are written. use `untranslated_only: false` (CLI `--all`) for every leaf. `original` sets the exact exported `<file original="…">`; import requires it when several distinct originals exist and reports skipped scopes. It never guesses a catalog from a basename. Dotted substitution names and keys containing `|==|` are resolved in catalog context, not split blindly.

Preview with `dry_run: true`, inspect `rejected`, `accepted_destinations`, `missing_targets`, and `skipped_scopes`, then apply. A rejected batch or stale write leaves the catalog and cache unchanged. Native unknown metadata survives the import. Draft `new`/`needs-review-*` targets retain text and state; `translated` with `state-qualifier="leveraged-mt"` maps to `machine_translated`. A missing `<target>` does nothing; `<target state="translated"/>` intentionally clears the leaf. Keys marked `shouldTranslate: false` are skipped, and `rejected-*` targets become drafts. Xcode itself may skip drafts, so its behavior differs here.

Apple interoperability has limits. Xcode can ignore changes to a literal key such as `ambiguous|==|plural.one` even without a competing base key, so export rejects literals resembling valid variation IDs. Exact literal imports and native edits remain supported when the destination is unambiguous; ordinary keys such as `varied|==|key` are supported. Substitution names containing `|==|` cannot safely roundtrip through Xcode and fail XLIFF conversion before writes. Xcode can also silently drop newly introduced target-only substitution leaves, so verify changed content after an external import. The importer accepts Xcode’s source-less plural units only when they contain a target and resolve to an existing target plural leaf; source-less simple units remain invalid. XLIFF 2.x and opaque inline placeholder semantics are unsupported; malformed XML, unsupported state mappings, and unsafe shapes are rejected.

### Merging catalog conflicts

`merge_xcstrings` takes an explicit common ancestor (`base`), the checked-out catalog (`current`), the catalog being merged (`incoming`), and an `output` path. It works on ordered raw JSON: current-side order is retained, incoming-only map entries are appended in incoming order, and future fields survive a clean merge. Known catalog maps are merged recursively, but each `stringUnit` and every unknown subtree is atomic, so the merge never invents a value/state combination or combines future schema it does not understand.

In a git conflict, take the three versions from the index; the conflicted file itself can be the output:

```sh
git show :1:App/Localizable.xcstrings > /tmp/base.xcstrings
git show :2:App/Localizable.xcstrings > /tmp/current.xcstrings
git show :3:App/Localizable.xcstrings > /tmp/incoming.xcstrings
```

Always start with a dry-run:

```text
merge_xcstrings(
  base_path: "/tmp/base.xcstrings",
  current_path: "/tmp/current.xcstrings",
  incoming_path: "/tmp/incoming.xcstrings",
  output_path: "/tmp/merged.xcstrings",
  dry_run: true
)
```

The report contains raw-byte `sha256:` fingerprints, key counts, automatic current/incoming choices, existing and introduced validation issues, and a paginated conflict list. Resolve each stable conflict ID by selecting only `current`, `incoming`, or `base`. Then call the tool again with `dry_run: false`, the resolutions, and the report's complete `expected_fingerprints` object. Apply refuses unresolved conflicts, newly introduced blocking validation errors, changed inputs, and stale, missing, or unexpectedly created output. `invalidated_destinations` lists the translations that became drafts because the merged source text is not the one they were made for.

The equivalent CLI is machine-readable on stdout. A dry-run with unresolved conflicts still emits the complete JSON report and performs no write, but exits with status 2 so automation cannot mistake it for a conflict-free preview:

```sh
xcstrings-mcp --json merge \
  --base /tmp/base.xcstrings \
  --current /tmp/current.xcstrings \
  --incoming /tmp/incoming.xcstrings \
  --output /tmp/merged.xcstrings

xcstrings-mcp --json merge \
  --base /tmp/base.xcstrings \
  --current /tmp/current.xcstrings \
  --incoming /tmp/incoming.xcstrings \
  --output /tmp/merged.xcstrings \
  --dry-run false \
  --resolution 'merge-v1:...=current' \
  --expected-fingerprints '{"base":"sha256:...","current":"sha256:...","incoming":"sha256:...","output":null}'
```

Filesystem apply compares the exact expected output bytes while holding a stable sibling advisory lock, then writes one target-owned temporary file, fsyncs it, and atomically renames it. Any orphan cleanup for that target happens under the same lock. Expected absence is directory-entry aware, so an unexpected dangling symlink is rejected instead of replaced. Live `.xcstrings` aliases must resolve to real `.xcstrings` catalogs; internal lock/temp sidecars are reserved, and redirected, non-regular, or multiply linked lock files fail closed. This serializes cooperating xcstrings-mcp CLI/MCP writers. It cannot prevent an external editor that ignores the advisory lock; the fingerprint/CAS checks detect stale state when it is observable, but this is not a multi-file atomic snapshot. Both semantic merge and native catalog mutation preserve unknown fields.

### Prompts

| Prompt | Description |
|--------|-------------|
| `translate_batch` | Step-by-step instructions for batch translation |
| `review_translations` | Instructions for quality review of translations |
| `full_translate` | Complete workflow for translating an entire file |
| `localization_audit` | Full audit: coverage, validation, stale keys, glossary |
| `fix_validation_errors` | Guided workflow to fix all validation issues |
| `add_language` | Add a new locale and translate all strings |
| `extract_strings` | Extract hardcoded strings from Swift code into .xcstrings |
| `cleanup_stale` | Find and remove stale/unused localization keys |

### Migrating from legacy .strings

If you're moving from `.strings` / `.stringsdict`:

```
discover_files → import_strings → get_untranslated → submit_translations
```

Always preview with `dry_run` before writing:
```
import_strings(directory: "./Resources", source_language: "en", output_path: "./Localizable.xcstrings", dry_run: true)
import_strings(directory: "./Resources", source_language: "en", output_path: "./Localizable.xcstrings")
```

A catalog holds one table, so a directory with several (`Localizable`, `InfoPlist`, storyboard names, ...) is refused until you pick one. Run once per table:
```
import_strings(directory: "./Resources", table: "Localizable", source_language: "en", output_path: "./Localizable.xcstrings")
import_strings(directory: "./Resources", table: "InfoPlist", source_language: "en", output_path: "./InfoPlist.xcstrings")
```
The CLI option is `--table`. Every table needs its source-language file: the source text of a storyboard table lives in `Base.lproj`, which is not read, so such a table is refused. Files listed explicitly (`file_paths`, `--files`) may still span tables; the report then warns that they were combined.

If your project uses `.stringsdict` plurals, pull plural keys explicitly after import:
```
import_strings → get_plurals → get_untranslated → submit_translations
```

Migration handles UTF-8 and UTF-16, single- and multi-variable plural rules with positional specifiers, developer comments, unquoted keys, and merging into an existing `.xcstrings`. Keys the output already holds are skipped, and `total_keys`, `plural_keys` and `keys_count` count only what the run added. In `.stringsdict` entries that mix plural variables with other specifiers, arguments get explicit positions (`%#@songs@ in %@` becomes `%#@songs@ in %2$@`), so formatting stays the same and symbol generation accepts them.

Migrated keys get `"extractionState": "migrated"`. Xcode string symbol generation (`STRING_CATALOG_GENERATE_SYMBOLS`) only covers `manual` keys, so pass `extraction_state: "manual"` (CLI: `--extraction-state manual`) if you use generated symbols:
```
import_strings(directory: "./Resources", source_language: "en", output_path: "./Localizable.xcstrings", extraction_state: "manual")
```

- Only keys created by that run get the state; keys already in the output keep theirs. To switch an already-migrated catalog, delete the output and its `<catalog>.xcstrings-mcp.json` sidecar if one exists, then migrate again and run `sync_source_changes`. A leftover sidecar keeps the old tracking, so re-imported translations come back `translated` and skip review. Do this before translating: it discards everything changed since the first migration, including later translations, review approvals, authored context, comments and `generatesSymbol` flags.
- Xcode never marks `manual` keys stale and won't adopt them as automatically extracted.
- Symbol generation can then fail the build for keys that collide after camel-casing (`"Cancel"` / `"cancel"`) and Swift-reserved keys (`"self"`, `"Type"`). Set `"generatesSymbol": false` on those keys. Run `mkdir -p <dir> && xcrun xcstringstool generate-symbols <catalog> -o <dir> -l swift` after migrating to check.

### Starting from scratch

For a brand-new file:

```
create_xcstrings → add_keys → add_locale → get_untranslated → submit_translations
```

The `extract_strings` prompt walks the assistant through pulling hardcoded strings out of Swift source and into the catalog.

## CLI Commands

Same binary, just call it with a subcommand. Useful in CI, shell scripts, or for one-off poking around without an assistant.

CLI commands auto-discover `.xcstrings` in the current directory tree, so most invocations don't need a path:

```bash
cd MyProject/
xcstrings-mcp coverage              # finds Localizable.xcstrings on its own
xcstrings-mcp validate --locale uk
xcstrings-mcp add-locale fr
xcstrings-mcp export --locale de -o out.xliff
```

| Command | Description |
|---------|-------------|
| `info` | File summary: source language, keys, locales |
| `coverage` | Translation coverage per locale |
| `validate` | Check format arguments, substitution placeholders, percent-prose warnings, and required leaf completeness |
| `search <pattern>` | Find keys by substring |
| `stale` | List stale/removed keys |
| `add-locale <locale>` | Add a new locale |
| `remove-locale <locale>` | Remove a locale |
| `export` | Export supported Apple leaves to XLIFF 1.2; `--all` includes complete translations |
| `import` | Atomically import one XLIFF 1.2 scope; `--original` selects an exact file original |
| `migrate` | Migrate legacy .strings/.stringsdict; `--table` picks one table of a directory; `--extraction-state manual` marks created keys for Xcode string symbol generation |
| `merge` | Three-way semantic catalog merge; dry-run by default, apply with exact fingerprints and resolutions |
| `translation <command>` | [Export, apply, resume, inspect and release JSONL jobs](TRANSLATION.md) |
| `completions <shell>` | Generate shell completions |

XLIFF unit IDs are compared after XML 1.0 attribute normalization. An Xcode
export whose distinct raw keys differ only by an attribute line break versus a
space therefore fails closed as a duplicate instead of silently overwriting a
catalog translation.

```sh
xcstrings-mcp export Localizable.xcstrings --locale fr --all --original App/Localizable.xcstrings -o fr.xliff
xcstrings-mcp import Localizable.xcstrings --xliff fr.xliff --source-versions fr.xliff.source-versions.json --original App/Localizable.xcstrings --dry-run --json
```

`--json` is available everywhere for machine-readable output. Mutating commands support `--dry-run`. Exit codes: 0 for success, 1 for a failure, and 2 when `validate` finds errors or warnings, `export` skips keys, `import` rejects the file, or a `merge` preview has unresolved conflicts. Validation keeps definite format mismatches and invalid positional arguments blocking, recognizes arguments next to unspaced Han, Hiragana, Katakana, and Hangul text, and rejects `%arg` when it is merely a prefix of a longer Unicode word. XLIFF import reports accepted ambiguous percent sequences in `warnings[]` (and on stderr in human-readable mode).

### CLI Options

```sh
xcstrings-mcp --glossary-path ./my-glossary.json
```

| Flag | Default | Description |
|------|---------|-------------|
| `--glossary-path` | `glossary.json` | Path to glossary file for consistent terminology |

| Environment variable | Default | Description |
|----------------------|---------|-------------|
| `XCSTRINGS_MAX_FILE_SIZE_MB` | `50` | Largest file to read or write |
| `RUST_LOG` | – | Log level on stderr, e.g. `debug` |

## Claude Code Skill

There's a [Claude Code skill](skills/xcstrings-mcp/SKILL.md) shipped with the project that teaches Claude which tools to use for each job, and what to ask you first. It activates automatically on localization-related requests.

What it actually does for you:

- Stops Claude from reading raw `.xcstrings` files (which would just dump tens of thousands of tokens into the context for no benefit)
- Picks the right tool sequence per workflow (translate, migrate, audit, export, and catalog merge/conflict resolution)
- Handles required CLDR categories and typed variation paths (Ukrainian `one/few/many/other`, Japanese `other`)
- Keeps glossary terms consistent across translations
- Spawns one subagent per language for parallel multi-locale work

Install:

```sh
mkdir -p ~/.claude/skills/xcstrings-mcp && curl -sL \
  https://raw.githubusercontent.com/Murzav/xcstrings-mcp/main/skills/xcstrings-mcp/SKILL.md \
  -o ~/.claude/skills/xcstrings-mcp/SKILL.md
```

Or clone and copy:
```sh
cp -r skills/xcstrings-mcp ~/.claude/skills/
```

The skill covers full translation, language management, coverage audits, legacy migration, Apple XLIFF variations, catalog merge/conflict resolution, and glossary work.

## Performance

Measured as a client sees it, from sending a request to receiving the answer:

| Catalog | Parse, ms | Untranslated, ms | Validate, ms | First sync, ms | Review queue, ms | Submit 50, ms | Peak memory, MB |
|:--------|----------:|-----------------:|-------------:|---------------:|-----------------:|--------------:|----------------:|
| 1.1 MB (600 keys × 10 languages) | 30 | 17 | 20 | 99 | 49 | 48 | 82 |
| 4.4 MB (2,000 × 10) | 103 | 60 | 71 | 301 | 167 | 140 | 265 |
| 11.1 MB (5,000 × 10) | 260 | 148 | 176 | 740 | 443 | 344 | 618 |
| 54.7 MB (10,000 × 30) | 1,243 | 646 | 703 | 3,821 | 2,242 | 1,617 | 2,779 |

Version 4.0.0 on an Apple M1 Pro with 16 GB and macOS 27.2, 2026-12-25; medians of 7 runs, 5 for the largest catalog, on generated catalogs. The last one needs a higher `XCSTRINGS_MAX_FILE_SIZE_MB`. Compared with 3.1.0 on the 11.1 MB catalog, the first sync takes 0.7 s instead of 2.8 s, the review queue 0.4 s instead of 1.1 s, and peak memory falls from 1,092 MB to 618 MB. Validation checks more and takes about 11% longer.

To repeat the measurement:

```sh
cargo build --release
scripts/benchmark.py target/release/xcstrings-mcp
```

## Architecture

```
┌─────────────┐    stdio/JSON-RPC   ┌──────────────────┐    File I/O    ┌───────────────────────┐
│ Claude Code │◄───────────────────►│  xcstrings-mcp   │◄──────────────►│ Localizable.xcstrings │
│ (translates)│                     │ (Rust MCP server)│                │ (JSON on disk)        │
└─────────────┘                     └──────────────────┘                └───────────────────────┘
```

Plain layered architecture: `server` → `tools` → `service` → `model`, with `io` injected through the `FileStore` trait.

- `server` — MCP routing and handler dispatch
- `tools` — tool implementations, grouped by area (parse/extract/keys/translate/manage/...)
- `service` — the actual logic (parser, extractor, merger, validator, formatter), no filesystem access
- `model` — serde types for the `.xcstrings` format, CLDR plural rules, and format specifiers
- `io` — `FileStore` trait and the real filesystem implementation with stable advisory locking, exact-byte conditional writes, and atomic replacement
- `cli` — the standalone subcommands; `prompts.rs` defines the MCP prompts; `error.rs` is the single project-wide error enum

## Related

- [Model Context Protocol](https://modelcontextprotocol.io) — open protocol for AI tool integration
- [Xcode String Catalogs](https://developer.apple.com/documentation/xcode/localizing-and-varying-text-with-a-string-catalog) — Apple's localization format
- [CLDR Plural Rules](https://cldr.unicode.org/index/cldr-spec/plural-rules) — Unicode plural categories used for validation

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and guidelines.

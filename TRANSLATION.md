# Resumable translation batches

Use these tools to fill missing text in a local Xcode String Catalog. The server
assigns work and validates submissions. The client supplies translations.

## MCP

Pass `file_path` on every call, or parse a catalog once to select it in this session.
Request several languages together. For example, on a one-key catalog with “Save”
missing in German and French, request `get_translation_batch` with these arguments.

```json
{"file_path":"Localizable.xcstrings","locales":["de","fr"],"limit":40,"lease_seconds":1800}
```

By default each item includes a batch-local `id`, key, source `text`, and the exact `targets`.
An omitted path means the root. The key limit keeps related forms together even
when that produces more rows. Some plural forms only need a subset of languages.
Use the returned comment, context, substitutions, examples and glossary rules
where present. Check `glossary_status`. An unavailable policy cannot verify terminology.
Extracted stale keys carry `stale:true` so they can be reviewed separately.

Submit with `submit_translation_batch`. Replace the batch ID, copy the numbered
IDs exactly once each and supply exactly the requested languages for each item.

```json
{"file_path":"Localizable.xcstrings","batch_id":"<batch_id>","translations":[{"id":1,"values":{"de":"Speichern","fr":"Enregistrer"}}],"dry_run":true}
```

Check `rejected`, `warnings` and `guidance.issues`. A blocking validation error
rejects the whole submission. Correct the indicated items and send the full batch
again. A dry run leaves the reservation intact. Set `dry_run:false` to commit.
Success writes `needs_review` and consumes the reservation. Repeat with the next
batch. Check the finished catalog once all workers have stopped.

### Submit and reserve in one call

If the live schema advertises `next_batch`, prefer a single submission per
batch. The server validates it in memory, commits valid drafts, and reserves
the next items for the same catalog and locales under the same registry lock.
For example, a German worker with one item can request the next batch in
[model view](#model-view) when supported.

```json
{"file_path":"Localizable.xcstrings","batch_id":"<batch_id>","locale":"de","values_by_id":{"1":"Speichern"},"next_batch":{"model_view":true,"limit":250,"lease_seconds":1800}}
```

- Omit `dry_run`. A rejection saves no drafts and reserves nothing new.
  Warnings, terminology issues or unavailable guidance pause the write with
  `review_required:true`. Inspect the advisories and correct the batch, or set
  `next_batch.defer_advisories:true` to leave valid drafts for review. Blocking
  checks always apply. No draft is approved.
- Only a commit with both `next_batch.model_view:true` and
  `next_batch.defer_advisories:true` replaces `guidance.issues` with
  `guidance.issue_counts`, a map of counts by code. Warnings are unchanged.
  Rejections and review pauses retain full diagnostics. For full advisory
  rows on the finished catalog use `check_translations` with `include_advisories:true`.
- On `committed:true`, record the receipt. Save the new `next_batch.batch_id`
  and expiry before interpreting fresh item IDs. A null batch ID with zero
  entries ends this loop. Check status for remaining reservations or blockers.
- If `next_error` or `lease_warning` accompanies a commit, check status and
  never resend that submission. A directory sync failure can leave a visible write or reservation. After that error or a lost reply verify affected values
  and active receipts before continuing. Never take over an unknown lease.

### Model view

For drafting, prefer `model_view:true` wherever `tools/list` advertises it on
`get_translation_batch`, `resume_translation_batch` and inside
`submit_translation_batch.next_batch`. It takes precedence over `compact:true`.
The batch replaces `items` with `item_count`, `model_text` and `details`.
Print the decoded `model_text` string once as-is. A line can look like this.

```json
[1,"Save",["Open","menu.open"],["One","count",[{"plural":"one"}]]]
```

Each JSON array starts with the first ID and holds up to ten consecutive
entries. Here ID 1 uses “Save” for both text and key. ID 2 has distinct
`[text,key]`. ID 3 includes a typed variation path as `[text,key,path]`,
even when text equals key. Omitted paths mean `[]`. For exact journals,
split nonempty `model_text` on literal LF and JSON-parse each line. There is
no trailing LF. An empty batch has `model_text:""`, `item_count:0` and `details:{}`.

A shared single target appears in top-level `targets`. Otherwise read each
entry's `targets` in `details` under its decimal ID string. This sparse object
is always present, even when empty. It retains other metadata such as `comment`,
`stale`, `format_specifiers`, substitutions, context and glossary rules without
repeating the ID, text, key or path. Show only the details needed for ambiguous
labels, exact term matches and applicable rules. Keep the keys and format
guidance. Resume without either flag for the original rows including examples.

### Compact batches

If model view is unavailable, use `compact:true` where supported on claims,
resumes and `next_batch`. Use `key` when `text` is
absent and the top-level `targets` when the item omits them. The server lifts
a common single target out of the items. Keys, comments, paths, format tokens,
context and relevant terms are retained. Older servers return full items.

For a batch where every item targets only German, a worker can preview
`submit_translation_batch` like this.

```json
{"file_path":"Localizable.xcstrings","batch_id":"<batch_id>","locale":"de","values_by_id":{"1":"Speichern","2":"Öffnen"},"dry_run":true}
```

Use the exact decimal item IDs with no leading zeros. Supply the entire batch.
For mixed targets use `translations` instead. Both forms use the same guards,
validation, atomic commit and recovery rules. Save the claim ID and expiry
before submitting. If the result is uncertain and the lease is gone, inspect
the affected keys before retrying.

### Final check

Assign one locale per worker with the same canonical catalog and glossary
paths. Have the coordinator call `check_translations` sequentially across
catalogs. Include all assigned locales in one request per catalog.

```json
{"file_path":"Localizable.xcstrings","locales":["de","pl","ja","ar","fr"]}
```

- `summary` and `by_locale` count destinations using the progress rules below.
  `active_batches`, `source_changed_keys`, `untracked_keys` and
  `pending_source_changes` are catalog-level summary fields. An uninitialized
  `tracking` state means no historical source comparison is available.
- `problems` contains only diagnostics. Missing or reserved slots, rejected
  attempts on live leases, blockers, empty targets and source changes are
  distinct from `errors` (format and structural checks). One destination can
  have multiple diagnostics. A structural blocker can cover multiple leaves.
  Empty Xcode `new` slots are missing work. An `empty_target` on a nonblank
  source calls for inspection because the blank may be intentional.
- `missing_plural_forms` includes missing CLDR forms and lost plural paths.
  The check also flags lost device and substitution paths. These are translation
  completeness checks. Xcode can compile some catalogs with fewer variants.
  The same format validator used by `validate_translations` checks filled
  leaves. Progress excludes nontranslatable entries and blank keys with no
  nonblank source. Warnings use this same scope.
- `warnings` and `terminology` are counted even when details are hidden.
  Inspect `glossary_status` and `glossary_error`. To list advisory rows too,
  start a new report with `include_advisories:true`.
- `total_problems` counts all diagnostics matching the filter. `limit` defaults
  to 20 and accepts 1–100. While `next_offset` is non-null, pass it as `offset`
  with `expected_report_version` set to the first `report_version`. Preserve
  locale order and filters. Restart from zero after changes to the inputs or
  active reservations.

A clean report can contain pending drafts. It does not approve translations,
assess fluency or compare text to an external journal. Use `get_review_queue`
for explicit review and `get_coverage` for readiness. On older servers, use
status, per-locale validation and review queue pages for the final inspection.

## Recovery and concurrency

Call `get_translation_status` with `file_path` and `locales`. Progress counts
individual key, locale and variation destinations.

| Field | Meaning |
| --- | --- |
| `completed` | Already filled, including drafts waiting for review |
| `pending_review` | Subset of completed requiring review, including existing nonempty drafts |
| `remaining` | Missing text, including reserved work and empty Xcode `new` slots |
| `reserved` | Subset of remaining currently assigned to workers |
| `failed` | Destinations rejected by validation on the last real submit of active batches |
| `blocked` | Unsupported forms or states requiring intervention |
| `total` | Completed plus remaining plus blocked |
| `stale_keys` | Count of stale keys, independent of the destination counts |

An empty batch can mean another worker holds all remaining work. Each worker
claims its own batch. Omit `locales` from status to list all active IDs even if
the catalog is now malformed. After a lost response check status and the catalog
before retrying. Use `resume_translation_batch` with the original `batch_id` and
the same glossary path. Use `release_translation_batch` for abandoned assignments.
Source, authored context, selected target localization or glossary changes can
invalidate a batch. Release it and reassess the new input before submitting again.

Limits are 1–10,000 keys and 1–86,400 seconds. MCP defaults to 40 keys, CLI to
100, both to 1,800 seconds. Expiration uses Unix time. Reservations are local to
the current OS user and canonical catalog path. The private directory
`/tmp/xcjobs-<uid>` contains lock files, sockets and temporary assignment records
including source text and context. Expired entries stop reserving work on the
next operation and are discarded on the next registry update. Temporary file
cleanup can remove assignments. Saved drafts remain in the catalog.

The executable starts one serial worker per active catalog for the six batch
tools and the translation CLI. It exits after 30 seconds idle. Existing tools
keep their session-local caches. Use `--no-shared-worker` for direct execution
with the same reservations, write queue and validation. External editors do
not join the queue. The server rechecks inputs before replacing a file, but
cannot prevent an editor from racing the final rename.

## CLI

```sh
xcstrings-mcp translation export --locales de,fr --output batch.jsonl Localizable.xcstrings
# Fill only the values object on each line. Keep the file private.
xcstrings-mcp translation apply --input batch.jsonl --dry-run Localizable.xcstrings
xcstrings-mcp translation apply --input batch.jsonl Localizable.xcstrings
xcstrings-mcp translation status --locales de,fr Localizable.xcstrings
xcstrings-mcp translation status Localizable.xcstrings
```

Export to a new `.jsonl` file or omit `--output` to stream JSONL to stdout.
An empty export contains zero rows. A resumed export restores the original
assignment. Keep any edits to your own JSONL file until the commit succeeds.

```sh
xcstrings-mcp translation export --batch-id "$ID" --output resumed.jsonl Localizable.xcstrings
xcstrings-mcp translation release --batch-id "$ID" Localizable.xcstrings
```

Use the same `--glossary-path` throughout. Commands return structured results
on stdout and errors on stderr. Exit 0 indicates success, 1 an input or runtime
error, and 2 a validation rejection or a command-line syntax error.

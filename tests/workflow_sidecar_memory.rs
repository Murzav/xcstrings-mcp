//! One stored source may serve any number of targets, so no step may copy it per
//! target: a small sidecar would otherwise expand to gigabytes. The test counts
//! allocated bytes, which also catches copies that are freed at once.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use xcstrings_mcp::model::workflow::*;
use xcstrings_mcp::service::{parser, workflow};

struct Counting;
static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller upholds the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` came from `System` with this layout.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const ID: &str = "/project/Localizable.xcstrings";
const SOURCE_BYTES: usize = 1 << 20;
const FEW: usize = 4;
const MANY: usize = 36;

fn catalog(targets: usize, source: &str) -> Value {
    let mut locales = json!({"en": {"stringUnit": {"state": "translated", "value": source}}});
    for index in 0..targets {
        // Private-use subtags give any number of valid locales.
        locales[format!("de-x-a{index}")] =
            json!({"stringUnit": {"state": "needs_review", "value": "T"}});
    }
    json!({"sourceLanguage": "en", "version": "1.0", "strings": {"k": {"localizations": locales}}})
}

fn allocated<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = ALLOCATED.load(Ordering::Relaxed);
    let value = run();
    (value, ALLOCATED.load(Ordering::Relaxed) - before)
}

/// Bytes allocated by each step on a document whose old and new sources are large.
fn steps(targets: usize) -> Vec<(&'static str, usize)> {
    let load = |fill: &str| {
        parser::parse(&catalog(targets, &fill.repeat(SOURCE_BYTES)).to_string()).unwrap()
    };
    let (first, second, third) = (load("a"), load("b"), load("c"));
    let sync = |file, document: &WorkflowDocument, mode| {
        let plan = workflow::plan_source_sync(ID, file, document, mode).unwrap();
        workflow::plan_checkpoint(file, document, &plan).unwrap()
    };
    let adopted = sync(
        &first,
        &WorkflowDocument::default(),
        SyncMode::AdoptExisting,
    );
    let document = sync(&second, &adopted, SyncMode::Review);
    assert_eq!(document.pending_review.len(), targets);

    let (text, format) = allocated(|| workflow::format_document(&document).unwrap());
    let (restored, parse) = allocated(|| workflow::parse_document(&text).unwrap());
    assert_eq!(restored, document);
    let query = ReviewQuery {
        batch_size: 1,
        ..Default::default()
    };
    let (page, queue) =
        allocated(|| workflow::review_queue(ID, &second, &restored, &query).unwrap());
    assert_eq!((page.total, page.items.len()), (targets, 1));
    let (_, resync) = allocated(|| sync(&third, &restored, SyncMode::Review));
    let mut renamed = second.clone();
    let entry = renamed.strings.shift_remove("k").unwrap();
    renamed.strings.insert("m".into(), entry);
    let (records, rename) =
        allocated(|| workflow::rename_records(&second, &renamed, &restored, "k", "m").unwrap());
    assert_eq!(records.unwrap().pending_review.len(), targets);
    vec![
        ("rename", rename),
        ("format", format),
        ("parse", parse),
        ("queue", queue),
        ("sync", resync),
    ]
}

#[test]
fn no_step_copies_a_source_for_each_target() {
    let few = steps(FEW);
    let many = steps(MANY);
    for ((step, few), (_, many)) in few.into_iter().zip(many) {
        let growth = many.saturating_sub(few);
        assert!(
            growth < SOURCE_BYTES,
            "{step}: {} more targets allocated {growth} more bytes",
            MANY - FEW
        );
    }
}

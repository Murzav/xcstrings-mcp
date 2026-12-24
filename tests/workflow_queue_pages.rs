//! Rows outside the page are only counted, so counting must agree with listing.
use serde_json::{Value, json};
use xcstrings_mcp::model::workflow::*;
use xcstrings_mcp::service::{parser, workflow};

const ID: &str = "/project/Localizable.xcstrings";

fn page(size: usize, offset: usize, reasons: &[ReviewReason], version: Option<&str>) -> ReviewPage {
    let unit = |state: &str| json!({"stringUnit": {"state": state, "value": state}});
    // `it` has no reason but a diagnostic; `fr` has neither and is no row.
    let file = parser::parse(
        &json!({"sourceLanguage": "en", "version": "1.0", "strings": {"k": {"localizations": {
            "en": unit("translated"), "de": unit("needs_review"), "fr": unit("translated"),
            "it": unit("future_state"), "pl": unit("new"), "uk": unit("needs_review")
        }}}})
        .to_string(),
    )
    .unwrap();
    let empty = WorkflowDocument::default();
    let plan = workflow::plan_source_sync(ID, &file, &empty, SyncMode::AdoptExisting).unwrap();
    let mut document = workflow::plan_checkpoint(&file, &empty, &plan).unwrap();
    document.pending_review.clear();
    let query = ReviewQuery {
        batch_size: size,
        offset,
        reasons: reasons.to_vec(),
        expected_queue_version: version.map(str::to_owned),
        ..Default::default()
    };
    workflow::review_queue(ID, &file, &document, &query).unwrap()
}

fn locales(page: &ReviewPage) -> Vec<&str> {
    page.items
        .iter()
        .map(|item| item.destination.locale.as_str())
        .collect()
}

#[test]
fn pages_of_every_size_list_the_same_rows_and_total() {
    let all = page(100, 0, &[], None);
    assert_eq!(locales(&all), ["de", "it", "pl", "uk"]);
    assert_eq!((all.total, all.next_offset), (4, None));
    assert_eq!(all.items[1].reasons, []);

    for size in 1..=4 {
        let mut rows: Vec<Value> = Vec::new();
        let mut next = Some(0);
        while let Some(offset) = next {
            let part = page(size, offset, &[], Some(&all.queue_version));
            assert_eq!(part.total, 4);
            rows.extend(
                part.items
                    .iter()
                    .map(|item| serde_json::to_value(item).unwrap()),
            );
            next = part.next_offset;
        }
        assert_eq!(Value::from(rows), serde_json::to_value(&all.items).unwrap());
    }
}

#[test]
fn reason_filter_counts_only_matching_rows() {
    let drafts = page(1, 0, &[ReviewReason::Draft], None);
    assert_eq!(locales(&drafts), ["de"]);
    assert_eq!((drafts.total, drafts.next_offset), (3, Some(1)));
}

#[test]
fn offset_past_the_end_is_an_empty_last_page() {
    let version = page(1, 0, &[], None).queue_version;
    let past = page(2, 9, &[], Some(&version));
    assert!(past.items.is_empty());
    assert_eq!((past.total, past.next_offset), (4, None));
}

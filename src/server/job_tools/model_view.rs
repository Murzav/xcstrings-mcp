//! Render a reservation for a model without changing the saved rows or IDs.
use super::compact;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(super) enum View {
    Full,
    Compact,
    Model { defer_advisories: bool },
}

impl View {
    pub(super) fn new(compact: bool, model: bool) -> Self {
        match (model, compact) {
            (true, _) => Self::Model {
                defer_advisories: false,
            },
            (_, true) => Self::Compact,
            _ => Self::Full,
        }
    }

    pub(super) fn next(options: &super::NextBatch) -> Self {
        if options.model_view {
            Self::Model {
                defer_advisories: options.defer_advisories,
            }
        } else {
            Self::new(options.compact, false)
        }
    }

    pub(super) fn render(self, reply: &mut Value) {
        if matches!(self, Self::Full) {
            return;
        }
        if matches!(
            self,
            Self::Model {
                defer_advisories: true
            }
        ) && reply["committed"] == true
        {
            summarize(&mut reply["guidance"]);
        }
        let batch = if reply.get("next_batch").is_some() {
            &mut reply["next_batch"]
        } else {
            reply
        };
        compact::shorten(batch);
        if matches!(self, Self::Model { .. }) {
            pack(batch);
        }
    }
}

fn pack(batch: &mut Value) {
    let Some(Value::Array(items)) = batch.as_object_mut().and_then(|b| b.remove("items")) else {
        return;
    };
    let mut details = Map::new();
    let mut text = String::new();
    let count = items.len();
    let mut line = Vec::with_capacity(11);
    for (index, row) in items.into_iter().enumerate() {
        let Value::Object(mut fields) = row else {
            continue;
        };
        let id = fields.remove("id").unwrap_or_default();
        let value = entry(&mut fields);
        if !fields.is_empty() {
            details.insert(id.to_string(), Value::Object(fields));
        }
        if line.is_empty() {
            line.push(id);
        }
        line.push(value);
        if line.len() == 11 || index + 1 == count {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&Value::Array(std::mem::take(&mut line)).to_string());
        }
    }
    batch["item_count"] = json!(count);
    batch["model_text"] = Value::String(text);
    batch["details"] = Value::Object(details);
}

fn entry(row: &mut Map<String, Value>) -> Value {
    let key = row.remove("key").unwrap_or_default();
    let text = row.remove("text").unwrap_or_default();
    let path = row.remove("path").unwrap_or_default();
    match (text, path) {
        (Value::Null, Value::Null) => key,
        (text, Value::Null) => Value::Array(vec![text, key]),
        // A path-bearing entry needs both fields even when the source is the key.
        (Value::Null, path) => Value::Array(vec![key.clone(), key, path]),
        (text, path) => Value::Array(vec![text, key, path]),
    }
}

fn summarize(guidance: &mut Value) {
    let Some(Value::Array(issues)) = guidance.get("issues") else {
        return;
    };
    let mut counts = BTreeMap::new();
    for issue in issues {
        let Some(code) = issue["code"].as_str() else {
            return;
        };
        *counts.entry(code).or_insert(0usize) += 1;
    }
    let summary = json!(counts);
    if let Some(fields) = guidance.as_object_mut() {
        fields.remove("issues");
        fields.insert("issue_counts".into(), summary);
    }
}

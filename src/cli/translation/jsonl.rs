use std::collections::BTreeMap;

use serde_json::{Value, json};
use xcstrings_mcp::XcStringsError;
use xcstrings_mcp::jobs::{Action, Row};
use xcstrings_mcp::service::parser::parse_unique_json;

fn invalid(message: impl Into<String>) -> XcStringsError {
    XcStringsError::InvalidFormat(message.into())
}

/// Remove the item payload from the summary. Each physical line carries the
/// batch identity so shuffled rows are safe and mixed exports are rejected.
pub(super) fn encode(report: &mut Value) -> Result<(String, usize), XcStringsError> {
    let Some(Value::Array(items)) = report
        .as_object_mut()
        .and_then(|object| object.shift_remove("items"))
    else {
        return Err(invalid("invalid batch items"));
    };
    let count = items.len();
    let mut rows = String::new();
    for mut item in items {
        let batch_id = report["batch_id"]
            .as_str()
            .ok_or_else(|| invalid("missing batch_id"))?;
        let fields = item
            .as_object_mut()
            .ok_or_else(|| invalid("invalid batch item"))?;
        fields.insert("batch_id".into(), batch_id.into());
        fields.insert("values".into(), json!({}));
        rows.push_str(&serde_json::to_string(&item)?);
        rows.push('\n');
    }
    Ok((rows, count))
}

pub(super) struct Batch {
    pub(super) id: String,
    items: BTreeMap<usize, (Value, Row)>,
}

pub(super) fn parse(text: &str) -> Result<Batch, XcStringsError> {
    let mut batch_id = None;
    let mut items = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        let n = index + 1;
        let (id, source, row) =
            parse_line(line).map_err(|error| invalid(format!("JSONL line {n}: {error}")))?;
        match &batch_id {
            None => batch_id = Some(id),
            Some(first) if first != &id => {
                return Err(invalid(format!("JSONL line {n}: mixed batch IDs")));
            }
            Some(_) => {}
        }
        let row_id = row.id;
        if items.insert(row_id, (source, row)).is_some() {
            return Err(invalid(format!("JSONL line {n}: duplicate row {row_id}")));
        }
    }
    let id = batch_id.ok_or_else(|| invalid("empty JSONL batch"))?;
    Ok(Batch { id, items })
}

fn parse_line(line: &str) -> Result<(String, Value, Row), XcStringsError> {
    let Value::Object(mut fields) = parse_unique_json(line)? else {
        return Err(invalid("expected object"));
    };
    let Some(Value::String(batch)) = fields.shift_remove("batch_id") else {
        return Err(invalid("missing or invalid batch_id"));
    };
    let values = serde_json::from_value(
        fields
            .shift_remove("values")
            .ok_or_else(|| invalid("missing values"))?,
    )?;
    let item = Value::Object(fields);
    let id = row_id(&item)?;
    Ok((batch, item, Row { id, values }))
}

fn row_id(item: &Value) -> Result<usize, XcStringsError> {
    item["id"]
        .as_u64()
        .and_then(|id| usize::try_from(id).ok())
        .ok_or_else(|| invalid("missing or invalid row id"))
}

impl Batch {
    /// Compare all exported guidance, including optional fields and typed paths,
    /// against the reservation. Only translations are passed to the writer.
    pub(super) fn into_apply(
        mut self,
        original: &Value,
        dry_run: bool,
    ) -> Result<Action, XcStringsError> {
        let items = original["items"]
            .as_array()
            .ok_or_else(|| invalid("missing batch items"))?;
        if original["batch_id"].as_str() != Some(&self.id) || items.len() != self.items.len() {
            return Err(invalid("JSONL must contain exactly one complete batch"));
        }
        let mut translations = Vec::with_capacity(items.len());
        for item in items {
            let id = row_id(item)?;
            let (source, row) = self
                .items
                .remove(&id)
                .ok_or_else(|| invalid(format!("missing reserved row {id}")))?;
            if source != *item {
                return Err(invalid(format!(
                    "JSONL row {id}: unknown or changed fields; edit only values"
                )));
            }
            translations.push(row);
        }
        Ok(Action::Apply {
            batch_id: self.id,
            translations,
            dry_run,
        })
    }
}

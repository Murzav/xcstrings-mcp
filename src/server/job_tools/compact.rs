//! Compact only the MCP representation. Leases and validation use full items.
use crate::jobs::Row;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) fn shorten(reply: &mut Value) {
    let Some(items) = reply.get_mut("items").and_then(Value::as_array_mut) else {
        return;
    };
    let shared = items
        .first()
        .and_then(|item| item.get("targets"))
        .filter(|targets| targets.as_array().is_some_and(|list| list.len() == 1))
        .filter(|targets| {
            items
                .iter()
                .all(|item| item.get("targets") == Some(*targets))
        })
        .cloned();
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        item.remove("examples");
        if item.get("key") == item.get("text") {
            item.remove("text");
        }
        if shared.is_some() {
            item.remove("targets");
        }
    }
    if let Some(targets) = shared {
        reply["targets"] = targets;
    }
}

// A supplied null must not count as an omitted field when choosing the form.
pub(super) fn provided<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

// Derived struct deserialization also accepts positional arrays. An unordered
// options object is required to opt into a write or defer advisory review.
pub(super) fn next_batch<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<super::NextBatch>, D::Error> {
    let value = Value::deserialize(input)?;
    if !value.is_object() {
        return Err(serde::de::Error::custom("next_batch must be an object"));
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

pub(super) fn rows(
    translations: Option<Vec<Row>>,
    locale: Option<String>,
    values_by_id: Option<BTreeMap<String, String>>,
) -> Result<Vec<Row>, String> {
    match (translations, locale, values_by_id) {
        (Some(rows), None, None) => Ok(rows),
        (None, Some(locale), Some(values))
            if locale.len().saturating_mul(values.len()) > crate::io::broker::MAX_REQUEST =>
        {
            Err("expanded translation request exceeds 64 MiB".into())
        }
        (None, Some(locale), Some(values)) => values
            .into_iter()
            .map(|(key, value)| {
                let id = key
                    .parse::<usize>()
                    .ok()
                    .filter(|id| *id != 0 && id.to_string() == key)
                    .ok_or(
                        "values_by_id requires positive decimal item IDs without leading zeros",
                    )?;
                // Each full row owns its target name, just as on the wire.
                Ok(Row {
                    id,
                    values: BTreeMap::from([(locale.clone(), value)]),
                })
            })
            .collect(),
        _ => Err("provide either translations or both locale and values_by_id".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_oversized_expansion_before_repeating_the_locale() {
        let values = (1..=1025)
            .map(|id| (id.to_string(), String::new()))
            .collect();
        let err = rows(None, Some("x".repeat(65536)), Some(values)).unwrap_err();
        assert_eq!(err, "expanded translation request exceeds 64 MiB");
    }
}

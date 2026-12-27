use serde_json::Value;

/// Project only the opt-in translation view. Do not remove source guards,
/// native states that differ from the overlay, or translation diagnostics.
pub(super) fn for_translation(response: &mut Value) {
    for unit in response["units"].as_array_mut().into_iter().flatten() {
        let Some(fields) = unit.as_object_mut() else {
            continue;
        };
        for name in ["format_specifiers", "diagnostics"] {
            if fields
                .get(name)
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                fields.remove(name);
            }
        }
        let source = fields.get("source_text").cloned();
        for leaf in fields
            .get_mut("leaves")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let Some(data) = leaf.as_object_mut() else {
                continue;
            };
            if data.get("source_text") == source.as_ref() {
                data.remove("source_text");
            }
            if data
                .get("substitutions")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                data.remove("substitutions");
            }
            if let Some(mut workflow) = data.remove("workflow")
                && let Some(native) = workflow.get_mut("native_state")
                && !native.is_null()
                && data.get("state") != Some(native)
            {
                data.insert("native_state".into(), native.take());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn projection_keeps_nested_forms_draft_state_and_guidance() {
        let mut payload = json!({"units":[{
            "source_version":"rev-7","source_freshness":"source_changed","key":"files",
            "source_text":"%d files","comment":"Selected files","format_specifiers":["%d"],
            "diagnostics":["check"],"leaves":[
              {"path":[],"workflow":{"native_state":"new","target_version":"rev-1"},"state":"new",
               "value":"","source_text":"%d files","substitutions":[],"required":true,"complete":false},
              {"path":[{"plural":"one"}],"source_text":"One file","state":"needs_review",
               "workflow":{"native_state":"translated"},"substitutions":[{"name":"FILES"}]}
            ]
        }]});
        for_translation(&mut payload);
        assert_eq!(
            payload,
            json!({"units":[{
                "source_version":"rev-7","source_freshness":"source_changed","key":"files",
                "source_text":"%d files","comment":"Selected files","format_specifiers":["%d"],
                "diagnostics":["check"],"leaves":[
                  {"path":[],"state":"new","value":"","required":true,"complete":false},
                  {"path":[{"plural":"one"}],"source_text":"One file","state":"needs_review",
                   "native_state":"translated","substitutions":[{"name":"FILES"}]}
                ]
            }]})
        );
    }
}

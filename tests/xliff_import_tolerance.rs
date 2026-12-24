//! Files from translators and other tools that import must accept without loss.

use serde_json::{Value, json};
use xcstrings_mcp::{
    model::xliff::XliffImportPlan,
    service::{coverage, parser, xliff},
};

fn unit(value: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": value}})
}

fn draft(value: &str) -> Value {
    json!({"stringUnit": {"state": "new", "value": value}})
}

fn count(specifier_position: u32, forms: Value) -> Value {
    json!({
        "argNum": specifier_position,
        "formatSpecifier": "lld",
        "variations": {"plural": forms}
    })
}

struct Import {
    source_language: &'static str,
    target_language: &'static str,
    strings: Value,
    units: String,
}

impl Import {
    fn new(strings: Value, units: &str) -> Self {
        Self {
            source_language: "en",
            target_language: "uk",
            strings,
            units: units.to_owned(),
        }
    }

    fn catalog(&self) -> xcstrings_mcp::XcStringsFile {
        parser::parse(
            &json!({"sourceLanguage": "en", "strings": self.strings, "version": "1.0"}).to_string(),
        )
        .unwrap()
    }

    fn xml(&self) -> String {
        format!(
            r#"<xliff version="1.2"><file original="L" source-language="{}" target-language="{}"><body>{}</body></file></xliff>"#,
            self.source_language, self.target_language, self.units
        )
    }

    fn plan(&self) -> XliffImportPlan {
        let document = xliff::parse_document(&self.xml()).unwrap();
        xliff::plan_import(&self.catalog(), &document, None).unwrap()
    }

    /// Localizations of key `k` after an import without rejected units.
    fn imported(&self) -> Value {
        let plan = self.plan();
        assert_eq!(plan.report.rejected, []);
        let file = serde_json::to_value(plan.candidate.unwrap()).unwrap();
        file["strings"]["k"]["localizations"].clone()
    }

    fn rejected_codes(&self) -> Vec<String> {
        let plan = self.plan();
        assert!(plan.candidate.is_none());
        plan.report
            .rejected
            .into_iter()
            .map(|issue| issue.code)
            .collect()
    }
}

fn trans_unit(id: &str, source: &str, target: &str) -> String {
    format!(
        r#"<trans-unit id="{id}"><source>{source}</source><target state="translated">{target}</target></trans-unit>"#
    )
}

fn files_source() -> Value {
    json!({"k": {"localizations": {"en": {
        "stringUnit": {"state": "translated", "value": "%#@n@"},
        "substitutions": {"n": count(1, json!({"one": unit("%arg file"), "other": unit("%arg files")}))}
    }}}})
}

#[test]
fn forms_the_file_lacks_stay_absent_and_count_as_missing() {
    let units = [
        trans_unit("k", "%1$#@n@", "%1$#@n@!"),
        trans_unit(
            "k|==|substitutions.n.plural.one",
            "%1$lld file",
            "%1$lld файл",
        ),
        trans_unit(
            "k|==|substitutions.n.plural.other",
            "%1$lld files",
            "%1$lld файлу",
        ),
    ]
    .concat();
    let import = Import::new(files_source(), &units);

    assert_eq!(
        import.imported()["uk"],
        json!({
            "stringUnit": {"state": "translated", "value": "%#@n@!"},
            "substitutions": {"n": count(1, json!({"one": unit("%arg файл"), "other": unit("%arg файлу")}))}
        })
    );
    let report = coverage::get_coverage(&import.plan().candidate.unwrap());
    let uk = report
        .locales
        .iter()
        .find(|locale| locale.locale == "uk")
        .unwrap();
    assert_eq!((uk.translated, uk.total_keys), (0, 1));
}

#[test]
fn explicitly_empty_form_is_imported_as_a_translation() {
    let import = Import::new(
        files_source(),
        &trans_unit("k|==|substitutions.n.plural.one", "%1$lld file", ""),
    );

    assert_eq!(
        import.imported()["uk"]["substitutions"]["n"]["variations"]["plural"],
        json!({"one": unit("")})
    );
}

#[test]
fn parent_without_forms_drafts_the_source_text_of_everything_it_uses() {
    let strings = json!({"k": {"localizations": {"en": {
        "stringUnit": {"state": "translated", "value": "%#@f@"},
        "substitutions": {
            "f": count(1, json!({"one": unit("%arg file in %#@d@"), "other": unit("%arg files in %#@d@")})),
            "d": count(2, json!({"one": unit("%arg dir"), "other": unit("%arg dirs")}))
        }
    }}}});
    let import = Import::new(strings, &trans_unit("k", "%1$#@f@", "Є %1$#@f@"));

    assert_eq!(
        import.imported()["uk"],
        json!({
            "stringUnit": {"state": "translated", "value": "Є %#@f@"},
            "substitutions": {
                "f": count(1, json!({"other": draft("%arg files in %#@d@")})),
                "d": count(2, json!({"other": draft("%arg dirs")}))
            }
        })
    );
}

#[test]
fn forms_without_a_parent_draft_only_the_device_strings_that_use_them() {
    let strings = json!({"k": {"localizations": {"en": {
        "variations": {"device": {"iphone": unit("Tap %#@n@"), "other": unit("Press")}},
        "substitutions": {"n": count(1, json!({"other": unit("%arg files")}))}
    }}}});
    let form = trans_unit(
        "k|==|substitutions.n.plural.other",
        "%1$lld files",
        "%1$lld файлів",
    );
    let other = trans_unit("k|==|device.other", "Press", "Натисніть");

    assert_eq!(
        Import::new(strings, &format!("{other}{form}")).imported()["uk"],
        json!({
            "variations": {"device": {"other": unit("Натисніть"), "iphone": draft("Tap %#@n@")}},
            "substitutions": {"n": count(1, json!({"other": unit("%arg файлів")}))}
        })
    );
}

#[test]
fn locale_that_differs_by_case_updates_the_existing_one() {
    let strings = json!({"k": {"localizations": {"en": unit("Hi"), "pt-BR": unit("Oi")}}});
    let mut import = Import::new(strings, &trans_unit("k", "Hi", "Olá"));
    import.target_language = "pt-br";

    assert_eq!(
        import.imported(),
        json!({"en": unit("Hi"), "pt-BR": unit("Olá")})
    );
    assert_eq!(import.plan().report.locale, "pt-BR");
}

#[test]
fn exact_locale_wins_and_ambiguous_case_is_refused() {
    let strings =
        json!({"k": {"localizations": {"en": unit("Hi"), "pt-BR": unit("A"), "pt-br": unit("B")}}});
    let mut import = Import::new(strings, &trans_unit("k", "Hi", "C"));

    import.target_language = "pt-br";
    assert_eq!(
        import.imported(),
        json!({"en": unit("Hi"), "pt-BR": unit("A"), "pt-br": unit("C")})
    );
    import.target_language = "PT-BR";
    let document = xliff::parse_document(&import.xml()).unwrap();
    assert_eq!(
        xliff::plan_import(&import.catalog(), &document, None)
            .unwrap_err()
            .to_string(),
        "XLIFF parse error: target-language 'PT-BR' matches several catalog locales that differ only by case"
    );
}

#[test]
fn source_locale_is_protected_whatever_its_case() {
    let mut import = Import::new(json!({"k": {}}), &trans_unit("k", "k", "x"));
    import.target_language = "EN";
    let document = xliff::parse_document(&import.xml()).unwrap();

    assert_eq!(
        xliff::plan_import(&import.catalog(), &document, None)
            .unwrap_err()
            .to_string(),
        "XLIFF parse error: XLIFF import cannot overwrite the source locale"
    );
}

#[test]
fn untranslatable_key_is_skipped_and_reported() {
    let strings = json!({
        "k": {"localizations": {"en": unit("Hi")}},
        "brand": {"shouldTranslate": false, "localizations": {"en": unit("Brand")}}
    });
    let units = [
        trans_unit("brand", "Brand", "Бренд"),
        trans_unit("k", "Hi", "Привіт"),
    ]
    .concat();
    let plan = Import::new(strings, &units).plan();

    assert_eq!(plan.report.rejected, []);
    assert_eq!(plan.report.accepted, 1);
    assert_eq!(plan.report.skipped.len(), 1);
    assert_eq!(plan.report.skipped[0].code, "not_translatable");
    assert_eq!(plan.report.skipped[0].unit_id, "brand");
    let file = serde_json::to_value(plan.candidate.unwrap()).unwrap();
    assert_eq!(
        file["strings"]["brand"]["localizations"],
        json!({"en": unit("Brand")})
    );
    assert_eq!(file["strings"]["k"]["localizations"]["uk"], unit("Привіт"));
}

#[test]
fn literal_line_ends_read_as_lf_and_escaped_carriage_returns_survive() {
    let strings = json!({"k": {"localizations": {"en": unit("a\nb\nc")}}});
    let units = trans_unit("k", "a\r\nb\rc", "1\r\n2\r3&#13;<![CDATA[4\r\n5]]>");

    assert_eq!(
        Import::new(strings, &units).imported()["uk"],
        unit("1\n2\n3\r4\n5")
    );
}

#[test]
fn state_qualifiers_keep_the_state_unless_they_reject_the_text() {
    let state = |attributes: &str| {
        let units = format!(
            r#"<trans-unit id="k"><source>k</source><target {attributes}>x</target></trans-unit>"#
        );
        Import::new(json!({"k": {}}), &units).imported()["uk"]["stringUnit"]["state"].clone()
    };

    for qualifier in [
        "exact-match",
        "fuzzy-match",
        "id-match",
        "leveraged-glossary",
        "leveraged-inherited",
        "leveraged-repository",
        "leveraged-tm",
        "mt-suggestion",
        "tm-suggestion",
        "x-vendor",
    ] {
        let attributes = format!(r#"state="translated" state-qualifier="{qualifier}""#);
        assert_eq!(state(&attributes), "translated", "{qualifier}");
    }
    for qualifier in [
        "rejected-grammar",
        "rejected-inaccurate",
        "rejected-length",
        "rejected-spelling",
    ] {
        let attributes = format!(r#"state="translated" state-qualifier="{qualifier}""#);
        assert_eq!(state(&attributes), "needs_review", "{qualifier}");
        let attributes = format!(r#"state="new" state-qualifier="{qualifier}""#);
        assert_eq!(state(&attributes), "new", "{qualifier}");
    }
    assert_eq!(
        state(r#"state="translated" state-qualifier="leveraged-mt""#),
        "machine_translated"
    );
    assert_eq!(
        state(r#"state="needs-review-translation" state-qualifier="leveraged-mt""#),
        "needs_review"
    );
}

#[test]
fn unknown_state_qualifier_is_still_refused() {
    let units = r#"<trans-unit id="k"><source>k</source><target state-qualifier="leveraged">x</target></trans-unit>"#;

    assert_eq!(
        Import::new(json!({"k": {}}), units).rejected_codes(),
        ["unsupported_state"]
    );
}

#[test]
fn note_may_stand_before_the_target() {
    let units = r#"<trans-unit id="k"><source>k</source><note>hint</note><target>x</target><note>more</note></trans-unit>"#;
    let import = Import::new(json!({"k": {}}), units);

    assert_eq!(import.imported()["uk"], unit("x"));
    let document = xliff::parse_document(&import.xml()).unwrap();
    let notes: Vec<&str> = document.files[0].units[0]
        .notes
        .iter()
        .map(|note| note.text.as_str())
        .collect();
    assert_eq!(notes, ["hint", "more"]);
}

#[test]
fn second_target_after_a_note_is_refused() {
    let units = r#"<trans-unit id="k"><source>k</source><note/><target>x</target><target>y</target></trans-unit>"#;

    assert_eq!(
        xliff::parse_document(&Import::new(json!({"k": {}}), units).xml())
            .unwrap_err()
            .to_string(),
        "XLIFF parse error: element <trans-unit> may contain at most one <target> child"
    );
}

#[test]
fn source_language_of_another_region_needs_every_source_text_to_match() {
    let strings = || {
        json!({
            "k": {"localizations": {"en": unit("Color")}},
            "o": {"localizations": {"en": unit("Gray")}}
        })
    };
    let good = trans_unit("k", "Color", "Колір");
    let with = |more: &str| {
        let mut import = Import::new(strings(), &format!("{good}{more}"));
        import.source_language = "en-US";
        import
    };

    assert_eq!(with("").imported()["uk"], unit("Колір"));
    assert_eq!(
        with(r#"<trans-unit id="o"><source>Grey</source></trans-unit>"#).rejected_codes(),
        ["source_text_mismatch"]
    );
    let matching = with(r#"<trans-unit id="o"><source>Gray</source></trans-unit>"#).plan();
    assert_eq!(matching.report.rejected, []);
    assert_eq!(matching.report.missing_targets, 1);
}

#[test]
fn source_language_of_another_region_needs_a_source_text() {
    let strings = json!({"k": {"localizations": {
        "en": unit("%lld files"),
        "uk": {"variations": {"plural": {"many": unit("%lld файлів")}}}
    }}});
    let units = r#"<trans-unit id="k|==|plural.many"><target>%lld шт.</target></trans-unit>"#;
    let mut import = Import::new(strings, units);

    assert_eq!(import.plan().report.accepted, 1);
    import.source_language = "en-GB";
    assert_eq!(import.rejected_codes(), ["source_language_mismatch"]);
}

#[test]
fn other_source_languages_and_scripts_are_refused() {
    for language in ["de", "en-Latn", "en-x-pirate", "not a tag"] {
        let mut import = Import::new(json!({"k": {}}), &trans_unit("k", "k", "x"));
        import.source_language = language;
        let document = xliff::parse_document(&import.xml()).unwrap();
        assert_eq!(
            xliff::plan_import(&import.catalog(), &document, None)
                .unwrap_err()
                .to_string(),
            "XLIFF parse error: selected source-language does not match catalog sourceLanguage",
            "{language}"
        );
    }
}

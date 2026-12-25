//! `migrate`: table selection (#36), argument positions (#37) and merge-mode
//! reports (#38). `migrate_mcp.rs` checks that `import_strings` agrees.

use std::fs;

use predicates::prelude::*;
use serde_json::{Value, json};

mod migrate_support;
use migrate_support::*;

const EXIT_ERROR: i32 = 1;

// ── #36: tables ──

#[test]
fn directory_with_several_tables_is_refused_without_writing() {
    let project = two_tables();

    project
        .migrate("Localizable.xcstrings", &["--directory", "."])
        .code(EXIT_ERROR)
        .stderr(predicate::str::contains("InfoPlist, Localizable"))
        .stderr(predicate::str::contains("--table"));

    assert!(!project.path("Localizable.xcstrings").exists());
}

#[test]
fn table_option_migrates_only_that_table() {
    let project = two_tables();

    let report = project.report(
        "Localizable.xcstrings",
        &["--directory", ".", "--table", "Localizable"],
    );

    assert_eq!(report["total_keys"], 1);
    assert_eq!(report["warnings"], json!([]));
    assert_eq!(
        project.catalog("Localizable.xcstrings")["strings"]["app_title"]["localizations"],
        json!({
            "en": {"stringUnit": {"state": "translated", "value": "My App"}},
            "de": {"stringUnit": {"state": "translated", "value": "Meine App"}}
        })
    );
    assert_eq!(
        keys(&project.catalog("Localizable.xcstrings")),
        ["app_title"]
    );
}

#[test]
fn unknown_table_is_refused_and_lists_available_tables() {
    let project = two_tables();

    project
        .migrate(
            "Localizable.xcstrings",
            &["--directory", ".", "--table", "Settings"],
        )
        .code(EXIT_ERROR)
        .stderr(predicate::str::contains(
            "table 'Settings' not found (available: InfoPlist, Localizable)",
        ));

    assert!(!project.path("Localizable.xcstrings").exists());
}

#[test]
fn single_table_directory_needs_no_table_option_whatever_the_output_name() {
    let project = Project::new(&[("en.lproj/Settings.strings", r#""volume" = "Volume";"#)]);

    let report = project.report("Renamed.xcstrings", &["--directory", "."]);

    assert_eq!(report["warnings"], json!([]));
    assert_eq!(keys(&project.catalog("Renamed.xcstrings")), ["volume"]);
}

#[test]
fn explicit_files_from_several_tables_are_combined_with_a_warning() {
    let project = two_tables();

    let report = project.report(
        "Combined.xcstrings",
        &[
            "--files",
            "en.lproj/Localizable.strings",
            "en.lproj/InfoPlist.strings",
        ],
    );

    assert_eq!(
        report["warnings"],
        json!(["files from 2 tables combined into one catalog: InfoPlist, Localizable"])
    );
    assert_eq!(
        keys(&project.catalog("Combined.xcstrings")),
        ["app_title", "CFBundleDisplayName"]
    );
}

// ── #38: merge-mode reports ──

#[test]
fn merge_counts_only_what_was_written() {
    let project = Project::new(&[("en.lproj/Localizable.strings", r#""greeting" = "Hello";"#)]);
    project.report("Out.xcstrings", &["--directory", "."]);
    fs::write(
        project.path("en.lproj/Localizable.strings"),
        "\"greeting\" = \"Hello\";\n\"farewell\" = \"Bye\";\n\"thanks\" = \"Thanks\";",
    )
    .unwrap();
    fs::create_dir_all(project.path("de.lproj")).unwrap();
    fs::write(
        project.path("de.lproj/Localizable.strings"),
        "\"greeting\" = \"Hallo\";\n\"farewell\" = \"Tschüss\";",
    )
    .unwrap();

    let report = project.report("Out.xcstrings", &["--directory", "."]);

    assert_eq!(
        report["locales_imported"],
        json!([{"locale": "de", "keys_count": 1}, {"locale": "en", "keys_count": 2}])
    );
    assert_eq!(report["total_keys"], 2);
    assert_eq!(
        report["warnings"],
        json!(["1 keys already exist in output, skipped"])
    );
}

#[test]
fn repeated_merge_reports_nothing_added() {
    let project = Project::new(&[
        ("en.lproj/Localizable.strings", r#""greeting" = "Hello";"#),
        (
            "de.lproj/Localizable.strings",
            "\"greeting\" = \"Hallo\";\n\"de_only\" = \"Nur\";",
        ),
    ]);

    let first = project.report("Out.xcstrings", &["--directory", "."]);
    let second = project.report("Out.xcstrings", &["--directory", "."]);

    assert_eq!(first["total_keys"], 2);
    assert_eq!(
        first["warnings"],
        json!(["key 'de_only' found in locale 'de' but not in source — adding"])
    );
    assert_eq!(second["total_keys"], 0);
    assert_eq!(
        second["locales_imported"],
        json!([{"locale": "de", "keys_count": 0}, {"locale": "en", "keys_count": 0}])
    );
    assert_eq!(
        second["warnings"],
        json!(["2 keys already exist in output, skipped"])
    );
}

// ── #37: argument positions ──

#[test]
fn each_locale_gets_explicit_positions_from_its_own_format_key() {
    let project = Project::new(&[
        (
            "en.lproj/Localizable.stringsdict",
            &songs_stringsdict("%#@songs@ in %@"),
        ),
        (
            "ja.lproj/Localizable.stringsdict",
            &songs_stringsdict("%2$@ / %1$#@songs@"),
        ),
    ]);

    project.report("Out.xcstrings", &["--directory", "."]);

    let catalog = project.catalog("Out.xcstrings");
    let localizations = &catalog["strings"]["playlist"]["localizations"];
    let summary = |locale: &str| {
        (
            localizations[locale]["stringUnit"]["value"].clone(),
            localizations[locale]["substitutions"]["songs"]["argNum"].clone(),
        )
    };
    assert_eq!(summary("en"), (json!("%#@songs@ in %2$@"), json!(1)));
    assert_eq!(summary("ja"), (json!("%2$@ / %1$#@songs@"), json!(1)));
}

#[test]
fn substitution_after_another_argument_reads_its_own_argument() {
    let project = Project::new(&[(
        "en.lproj/Localizable.stringsdict",
        &songs_stringsdict("%@ has %#@songs@"),
    )]);

    project.report("Out.xcstrings", &["--directory", "."]);

    let en =
        &project.catalog("Out.xcstrings")["strings"]["playlist"]["localizations"]["en"].clone();
    assert_eq!(en["stringUnit"]["value"], "%1$@ has %#@songs@");
    assert_eq!(en["substitutions"]["songs"]["argNum"], 2);
}

// ── Inputs and reports around the merge ──

#[test]
fn merge_into_a_catalog_with_another_source_language_is_refused() {
    let catalog = r#"{"sourceLanguage":"es","strings":{},"version":"1.0"}"#;
    let project = Project::new(&[
        ("en.lproj/Localizable.strings", r#""greeting" = "Hello";"#),
        ("Out.xcstrings", catalog),
    ]);

    project
        .migrate("Out.xcstrings", &["--directory", "."])
        .code(EXIT_ERROR)
        .stderr(predicate::str::contains(
            "output catalog has source language 'es', not 'en'",
        ));

    assert_eq!(
        fs::read_to_string(project.path("Out.xcstrings")).unwrap(),
        catalog
    );
}

#[test]
fn stringsdict_listed_twice_is_a_duplicate_not_an_override() {
    let project = Project::new(&[(
        "en.lproj/Localizable.stringsdict",
        &songs_stringsdict("%#@songs@"),
    )]);
    let file = "en.lproj/Localizable.stringsdict";

    let report = project.report("Out.xcstrings", &["--files", file, file]);

    assert_eq!(
        report["warnings"],
        json!(["duplicate key 'playlist': last value wins"])
    );
    assert_eq!(report["total_keys"], 1);
    assert_eq!(report["plural_keys"], 1);
    assert_eq!(report["locales_imported"][0]["keys_count"], 1);
}

#[test]
fn utf16_stringsdict_is_read_like_utf16_strings() {
    let project = Project::new(&[("en.lproj/Localizable.stringsdict", "")]);
    write_utf16(
        &project.path("en.lproj/Localizable.stringsdict"),
        &songs_stringsdict("%#@songs@ in %@"),
    );

    project.report("Out.xcstrings", &["--directory", "."]);

    assert_eq!(
        project.catalog("Out.xcstrings")["strings"]["playlist"]["localizations"]["en"]["stringUnit"]
            ["value"],
        "%#@songs@ in %2$@"
    );
}

#[test]
fn duplicate_keys_in_a_translation_are_reported_with_their_locale() {
    let project = Project::new(&[
        ("en.lproj/Localizable.strings", r#""greeting" = "Hello";"#),
        (
            "es.lproj/Localizable.strings",
            "\"greeting\" = \"Hola\";\n\"greeting\" = \"Buenas\";",
        ),
    ]);

    let report = project.report("Out.xcstrings", &["--directory", "."]);

    assert_eq!(
        report["warnings"],
        json!(["duplicate key 'greeting' in locale 'es': last value wins"])
    );
    assert_eq!(
        project.catalog("Out.xcstrings")["strings"]["greeting"]["localizations"]["es"]["stringUnit"]
            ["value"],
        "Buenas"
    );
}

#[test]
fn undecodable_stringsdict_is_reported_as_a_stringsdict_error() {
    let project = Project::new(&[("en.lproj/Localizable.stringsdict", "")]);
    fs::write(
        project.path("en.lproj/Localizable.stringsdict"),
        b"<plist>caf\xE9</plist>",
    )
    .unwrap();

    project
        .migrate("Out.xcstrings", &["--directory", "."])
        .code(EXIT_ERROR)
        .stderr(predicate::str::contains(
            ".stringsdict parse error: invalid encoding",
        ));
}

#[test]
fn table_without_a_source_file_is_refused_with_the_reason() {
    let project = Project::new(&[
        ("en.lproj/Localizable.strings", r#""a" = "A";"#),
        ("de.lproj/Main.strings", r#""abc.text" = "Hallo";"#),
    ]);

    project
        .migrate("Out.xcstrings", &["--directory", ".", "--table", "Main"])
        .code(EXIT_ERROR)
        .stderr(predicate::str::contains(
            "source language 'en' not found in imported files (available: de); \
             the source text must come from a file of the same table",
        ));

    assert!(!project.path("Out.xcstrings").exists());
}

#[test]
fn variables_without_a_rule_or_a_reference_are_reported() {
    let undefined = songs_stringsdict("%#@songs@ %#@albums@");
    let unused = songs_stringsdict("No songs");
    let project = Project::new(&[
        ("en.lproj/Localizable.stringsdict", &undefined),
        ("de.lproj/Localizable.stringsdict", &unused),
    ]);

    let report = project.report("Out.xcstrings", &["--directory", "."]);

    let mut warnings: Vec<&str> = report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|warning| warning.as_str().unwrap())
        .collect();
    warnings.sort_unstable();
    assert_eq!(
        warnings,
        [
            "key 'playlist' in locale 'de' never uses plural variable 'songs', left out",
            "key 'playlist' in locale 'en' refers to 'albums', which is not a plural rule",
        ]
    );
}

#[test]
fn plural_counters_cover_created_keys_of_every_locale_once() {
    let plural = songs_stringsdict("%#@songs@");
    let project = Project::new(&[
        (
            "en.lproj/Localizable.strings",
            "\"playlist\" = \"Playlist\";\n\"title\" = \"Title\";",
        ),
        ("de.lproj/Localizable.strings", r#""playlist" = "Liste";"#),
        ("de.lproj/Localizable.stringsdict", &plural),
    ]);
    let counters = |report: Value| {
        let keys = |locale: &str| {
            report["locales_imported"]
                .as_array()
                .unwrap()
                .iter()
                .find(|stats| stats["locale"] == locale)
                .unwrap()["keys_count"]
                .clone()
        };
        json!([
            report["total_keys"],
            report["plural_keys"],
            keys("en"),
            keys("de")
        ])
    };

    let first = counters(project.report("Out.xcstrings", &["--directory", "."]));
    let repeated = counters(project.report("Out.xcstrings", &["--directory", "."]));

    assert_eq!(first, json!([2, 1, 2, 1]));
    assert_eq!(repeated, json!([0, 0, 0, 0]));
}

/// Without a shared structure the translation is checked against the wrong
/// leaves, and XLIFF export cannot pair them with their source.
#[test]
fn every_locale_of_a_plural_gets_the_same_structure() {
    let counted = songs_stringsdict("%#@songs@");
    let uncounted = counted
        .replace("%d songs", "Viele Lieder")
        .replace("%d song", "Ein Lied");
    let suffixed = songs_stringsdict("%#@songs@!");
    let structure = |de: &str| {
        let project = Project::new(&[
            ("en.lproj/Localizable.stringsdict", &counted),
            ("de.lproj/Localizable.stringsdict", de),
        ]);
        project.report("Out.xcstrings", &["--directory", "."]);
        let catalog = project.catalog("Out.xcstrings");
        ["en", "de"].map(|locale| {
            let node = &catalog["strings"]["playlist"]["localizations"][locale];
            (
                node["variations"].is_object(),
                node["stringUnit"]["value"].clone(),
                node["substitutions"]["songs"]["argNum"].clone(),
            )
        })
    };

    let plain = (true, Value::Null, Value::Null);
    let substituted = |value: &str| (false, json!(value), json!(1));
    assert_eq!(structure(&counted), [plain.clone(), plain]);
    assert_eq!(
        structure(&uncounted),
        [substituted("%#@songs@"), substituted("%#@songs@")]
    );
    assert_eq!(
        structure(&suffixed),
        [substituted("%#@songs@"), substituted("%#@songs@!")]
    );
}

#[test]
fn plurals_that_expand_far_beyond_their_file_are_refused_without_writing() {
    // 300 KB of input, 256 copies of each form: 38 MB per entry, 77 MB together.
    let form = "x".repeat(150_000);
    let references = "%#@n@ ".repeat(256);
    let entry = |key: &str| {
        format!(
            "<key>{key}</key><dict>\
             <key>NSStringLocalizedFormatKey</key><string>{references}</string>\
             <key>n</key><dict>\
             <key>NSStringFormatSpecTypeKey</key><string>NSStringPluralRuleType</string>\
             <key>NSStringFormatValueTypeKey</key><string>d</string>\
             <key>other</key><string>{form}</string></dict></dict>"
        )
    };
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>{}{}</dict></plist>",
        entry("first"),
        entry("second")
    );
    let project = Project::new(&[("en.lproj/Localizable.stringsdict", plist.as_str())]);
    let output = project.path("Out.xcstrings");

    let run = assert_cmd::cargo::cargo_bin_cmd!("xcstrings-mcp")
        .args(["migrate", "--source-language", "en", "--directory"])
        .arg(project.path(""))
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();

    let stderr = String::from_utf8(run.stderr).unwrap();
    assert_eq!(run.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("expand to more than 64 MB at entry 'second'"),
        "{stderr}"
    );
    assert!(!output.exists());
}

#[test]
fn translation_with_its_own_variable_name_is_paired_with_its_source() {
    let english = songs_stringsdict("%#@songs@!");
    let german = english
        .replace("songs@", "lieder@")
        .replace("<key>songs</key>", "<key>lieder</key>");
    let project = Project::new(&[
        ("en.lproj/Localizable.stringsdict", &english),
        ("de.lproj/Localizable.stringsdict", &german),
    ]);

    project.report("Out.xcstrings", &["--directory", "."]);

    let catalog = project.catalog("Out.xcstrings");
    let localizations = &catalog["strings"]["playlist"]["localizations"];
    assert_eq!(localizations["de"]["stringUnit"]["value"], "%#@songs@!");
    assert_eq!(localizations["de"], localizations["en"]);
}

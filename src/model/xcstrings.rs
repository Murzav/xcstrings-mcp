use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod layout;
pub mod paths;
pub use layout::ObjectLayout;
pub(crate) use layout::UniqueValue;
use layout::catalog_object;

/// Semantic maps retain the catalog's insertion order.
pub type OrderedMap<K, V> = IndexMap<K, V>;

catalog_object!(XcStringsFile {
    source_language: String = String::new() => "sourceLanguage", required;
    strings: OrderedMap<String, StringEntry> = OrderedMap::new() => "strings", required_map;
    version: String = "1.0".into() => "version", required;
});

fn default_should_translate() -> bool {
    true
}

catalog_object!(StringEntry {
    extraction_state: Option<ExtractionState> = None => "extractionState", optional;
    #[schemars(default = "default_should_translate")]
    should_translate: bool = true => "shouldTranslate", default_true;
    comment: Option<String> = None => "comment", optional;
    localizations: Option<OrderedMap<String, Localization>> = None => "localizations", optional_map;
});

catalog_object!(Localization {
    string_unit: Option<StringUnit> = None => "stringUnit", optional;
    variations: Option<Variations> = None => "variations", optional;
    substitutions: Option<OrderedMap<String, Substitution>> = None => "substitutions", optional_map;
});

catalog_object!(StringUnit {
    state: TranslationState = TranslationState::New => "state", required;
    value: String = String::new() => "value", required;
});

catalog_object!(Variations {
    plural: Option<OrderedMap<String, Localization>> = None => "plural", optional_map;
    device: Option<OrderedMap<DeviceCategory, Localization>> = None => "device", optional_map;
});

catalog_object!(Substitution {
    arg_num: Option<u32> = None => "argNum", optional;
    format_specifier: Option<String> = None => "formatSpecifier", optional;
    variations: Option<Variations> = None => "variations", optional;
});

/// Branches can contain another variation axis, substitutions, or a string unit.
pub type PluralVariation = Localization;
pub type DeviceVariation = Localization;

impl XcStringsFile {
    pub fn new(source_language: impl Into<String>) -> Self {
        Self {
            source_language: source_language.into(),
            ..Self::default()
        }
    }
}

impl StringUnit {
    pub fn new(state: TranslationState, value: impl Into<String>) -> Self {
        Self {
            state,
            value: value.into(),
            ..Self::default()
        }
    }

    /// Update only the translation payload, retaining future metadata and order.
    pub fn set_translation(&mut self, state: TranslationState, value: impl Into<String>) {
        self.state = state;
        self.value = value.into();
    }
}

impl Localization {
    pub fn with_unit(unit: StringUnit) -> Self {
        Self {
            string_unit: Some(unit),
            ..Self::default()
        }
    }

    pub fn set_translation(&mut self, state: TranslationState, value: impl Into<String>) {
        let unit = self.string_unit.get_or_insert_with(StringUnit::default);
        unit.set_translation(state, value);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionState {
    Manual,
    ExtractedWithValue,
    Stale,
    Migrated,
    #[serde(untagged)]
    Unknown(String),
}

/// `extractionState` written for keys created by legacy `.strings` /
/// `.stringsdict` migration. Keys that already exist in the output catalog
/// keep their current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MigrationExtractionState {
    /// Mark keys as migrated from legacy files (the default).
    #[default]
    Migrated,
    /// Mark keys as manually managed. Xcode string symbol generation only
    /// emits symbols for manual keys, and Xcode never marks them stale.
    Manual,
}

impl From<MigrationExtractionState> for ExtractionState {
    fn from(state: MigrationExtractionState) -> Self {
        match state {
            MigrationExtractionState::Migrated => Self::Migrated,
            MigrationExtractionState::Manual => Self::Manual,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TranslationState {
    New,
    MachineTranslated,
    Translated,
    NeedsReview,
    Stale,
    #[serde(untagged)]
    Unknown(String),
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum DeviceCategory {
    #[serde(rename = "iphone")]
    IPhone,
    #[serde(rename = "ipad")]
    IPad,
    #[serde(rename = "mac")]
    Mac,
    #[serde(rename = "applewatch")]
    AppleWatch,
    #[serde(rename = "appletv")]
    AppleTv,
    #[serde(rename = "applevision")]
    AppleVision,
    #[serde(rename = "other")]
    Other,
    #[serde(untagged)]
    Unknown(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extraction_state_known_values_roundtrip() {
        let variants = [
            (ExtractionState::Manual, "\"manual\""),
            (
                ExtractionState::ExtractedWithValue,
                "\"extracted_with_value\"",
            ),
            (ExtractionState::Stale, "\"stale\""),
            (ExtractionState::Migrated, "\"migrated\""),
        ];
        for (variant, expected_json) in &variants {
            let json = serde_json::to_string(variant).unwrap();
            assert_eq!(&json, expected_json);
            let deserialized: ExtractionState = serde_json::from_str(&json).unwrap();
            assert_eq!(&deserialized, variant);
        }
    }

    #[test]
    fn extraction_state_unknown_value_roundtrip() {
        let json = "\"some_future_state\"";
        let state: ExtractionState = serde_json::from_str(json).unwrap();
        assert_eq!(
            state,
            ExtractionState::Unknown("some_future_state".to_string())
        );
        let serialized = serde_json::to_string(&state).unwrap();
        assert_eq!(serialized, json);
    }

    #[test]
    fn migration_extraction_state_wire_values_are_snake_case() {
        let accepted = ["\"migrated\"", "\"manual\""]
            .map(|json| serde_json::from_str::<MigrationExtractionState>(json).unwrap());
        let written = [
            MigrationExtractionState::Migrated,
            MigrationExtractionState::Manual,
        ]
        .map(|state| serde_json::to_string(&state).unwrap());

        assert_eq!(
            accepted,
            [
                MigrationExtractionState::Migrated,
                MigrationExtractionState::Manual
            ]
        );
        assert_eq!(written, ["\"migrated\"", "\"manual\""]);
        assert_eq!(
            MigrationExtractionState::default(),
            MigrationExtractionState::Migrated
        );
    }

    #[test]
    fn migration_extraction_state_rejects_values_outside_the_choice() {
        let errors = ["\"stale\"", "\"Manual\"", "\"\""].map(|json| {
            serde_json::from_str::<MigrationExtractionState>(json)
                .unwrap_err()
                .to_string()
        });

        assert_eq!(
            errors,
            [
                "unknown variant `stale`, expected `migrated` or `manual` at line 1 column 7",
                "unknown variant `Manual`, expected `migrated` or `manual` at line 1 column 8",
                "unknown variant ``, expected `migrated` or `manual` at line 1 column 2",
            ]
        );
    }

    #[test]
    fn migration_extraction_state_maps_to_catalog_extraction_state() {
        let mapped = [
            MigrationExtractionState::Migrated,
            MigrationExtractionState::Manual,
        ]
        .map(ExtractionState::from);

        assert_eq!(mapped, [ExtractionState::Migrated, ExtractionState::Manual]);
    }

    #[test]
    fn translation_state_known_values_roundtrip() {
        let variants = [
            (TranslationState::New, "\"new\""),
            (TranslationState::Translated, "\"translated\""),
            (TranslationState::NeedsReview, "\"needs_review\""),
            (TranslationState::Stale, "\"stale\""),
        ];
        for (variant, expected_json) in &variants {
            let json = serde_json::to_string(variant).unwrap();
            assert_eq!(&json, expected_json);
            let deserialized: TranslationState = serde_json::from_str(&json).unwrap();
            assert_eq!(&deserialized, variant);
        }
    }

    #[test]
    fn translation_state_unknown_roundtrip() {
        let json = "\"verified\"";
        let state: TranslationState = serde_json::from_str(json).unwrap();
        assert_eq!(state, TranslationState::Unknown("verified".to_string()));
        let serialized = serde_json::to_string(&state).unwrap();
        assert_eq!(serialized, json);
    }

    #[test]
    fn parse_simple_fixture() {
        let content = include_str!("../../tests/fixtures/simple.xcstrings");
        let file: XcStringsFile = serde_json::from_str(content).unwrap();

        assert_eq!(file.source_language, "en");
        assert_eq!(file.version, "1.0");
        assert_eq!(file.strings.len(), 2);

        let greeting = &file.strings["greeting"];
        assert_eq!(greeting.extraction_state, Some(ExtractionState::Manual));

        let localizations = greeting.localizations.as_ref().unwrap();
        assert_eq!(localizations.len(), 2);

        let en = localizations["en"].string_unit.as_ref().unwrap();
        assert_eq!(en.state, TranslationState::Translated);
        assert_eq!(en.value, "Hello");

        let uk = localizations["uk"].string_unit.as_ref().unwrap();
        assert_eq!(uk.state, TranslationState::Translated);
        assert_eq!(uk.value, "Привіт");
    }
}

pub mod references;

impl Substitution {
    /// Validate the argument identity and primitive format type shared by all leaves.
    pub fn validate_metadata(&self) -> Result<(u32, &str), String> {
        let position = self
            .arg_num
            .filter(|n| *n > 0)
            .ok_or("missing or invalid substitution argNum")?;
        let specifier = self
            .format_specifier
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or("missing substitution formatSpecifier")?;
        let analysis = crate::model::specifier::analyze_format(&format!("%{specifier}"));
        if analysis.arguments.len() != 1
            || !analysis.problems.is_empty()
            || analysis.arguments.first().is_none_or(|argument| {
                format!(
                    "{}{}",
                    argument.length_modifier.as_deref().unwrap_or(""),
                    argument.conversion
                ) != specifier
            })
        {
            return Err("unsupported substitution formatSpecifier".into());
        }
        Ok((position, specifier))
    }
}

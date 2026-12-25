use std::collections::BTreeMap;

#[path = "observed.rs"]
mod observed;
pub use observed::{FormatArgumentRole, ObservedFormatArgument, observed_format_arguments};

use super::{
    FormatAnalysis, FormatArgument, FormatComparison, FormatComparisonIssue, FormatScope,
    analyze_format,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum DynamicComponent {
    Fixed(String),
    Dynamic(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ArgumentSignature {
    flags: String,
    width: Option<DynamicComponent>,
    precision: Option<DynamicComponent>,
    length_modifier: Option<String>,
    conversion: char,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ArgumentType {
    Int,
    UnsignedInt,
    Long,
    UnsignedLong,
    LongLong,
    UnsignedLongLong,
    IntMax,
    UnsignedIntMax,
    SignedSize,
    Size,
    PtrDiff,
    Double,
    LongDouble,
    Object,
    CharPointer,
    Utf16Pointer,
    VoidPointer,
    CountPointer,
}

impl ArgumentType {
    /// Types a plural category can be chosen by.
    pub(super) fn is_number(self) -> bool {
        !matches!(
            self,
            Self::Object
                | Self::CharPointer
                | Self::Utf16Pointer
                | Self::VoidPointer
                | Self::CountPointer
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FormatOccurrence {
    pub(super) position: u32,
    signature: ArgumentSignature,
}

pub(super) struct LogicalFormat {
    pub(super) arguments: BTreeMap<u32, ArgumentType>,
    pub(super) occurrences: Vec<FormatOccurrence>,
}

pub fn compare_formats(source: &str, target: &str) -> FormatComparison {
    let mut comparison = compare_in_scope(source, target, FormatScope::Whole);
    report_unescaped_percent(&[source], target, &mut comparison);
    comparison
}

pub(super) fn report_unescaped_percent(
    sources: &[&str],
    target: &str,
    comparison: &mut FormatComparison,
) {
    if let Some(issue) = unescaped_percent(sources, target) {
        // The error says the same as the warning, and more.
        comparison
            .warnings
            .retain(|warning| warning.code != "ambiguous_format_sequence_mismatch");
        comparison.errors.push(issue);
    }
}

/// In a string with arguments, `% d` in "% de" takes one of them and crashes the
/// app, and so does `% P`, which C does not know. Other lone signs are not printed.
/// A sequence that a source text has too is left to the warning.
pub(super) fn unescaped_percent(sources: &[&str], target: &str) -> Option<FormatComparisonIssue> {
    let read: Vec<_> = sources.iter().map(|text| analyze_format(text)).collect();
    if read.iter().all(|source| source.arguments.is_empty()) {
        return None;
    }
    let known: Vec<&str> = sources
        .iter()
        .zip(&read)
        .flat_map(|(text, analysis)| lone_percents(text, analysis))
        .collect();
    let analysis = analyze_format(target);
    let mut lone = lone_percents(target, &analysis);
    let sequence = lone.find(|sequence| !known.contains(sequence))?;
    Some(FormatComparisonIssue {
        code: "unescaped_percent",
        message: format!(
            "translation contains {sequence:?}, which reads an argument or is not shown; write %% \
             for a percent sign"
        ),
    })
}

/// Percent signs that are neither `%%` nor part of a definite argument, each with
/// the character that decides how Foundation reads it.
fn lone_percents<'t>(
    text: &'t str,
    analysis: &'t FormatAnalysis,
) -> impl Iterator<Item = &'t str> + 't {
    let literal = analysis.literals.iter().filter(|span| span.raw == "%");
    analysis.ambiguous.iter().chain(literal).map(|span| {
        let rest = &text[span.start + 1..];
        let skipped = |ch: char| ch.is_ascii_digit() || " .+-#'$*".contains(ch);
        let deciding = rest.find(|ch| !skipped(ch));
        let end = deciding.map_or(rest.len(), |index| {
            index + rest[index..].chars().next().map_or(0, char::len_utf8)
        });
        text[span.start..span.start + 1 + end].trim_end()
    })
}

pub(super) fn compare_in_scope(source: &str, target: &str, scope: FormatScope) -> FormatComparison {
    let source_analysis = analyze_format(source);
    let target_analysis = analyze_format(target);
    let mut comparison = FormatComparison::default();
    append_analysis_problems("source", &source_analysis, &mut comparison.errors);
    append_analysis_problems("translation", &target_analysis, &mut comparison.errors);

    let source_map = logical_arguments("source", &source_analysis, &mut comparison.errors, scope);
    let target_map = logical_arguments(
        "translation",
        &target_analysis,
        &mut comparison.errors,
        scope,
    );
    if comparison.errors.is_empty() {
        compare_logical_arguments(source_map, target_map, &mut comparison.errors);
    }

    compare_ambiguous_sequences(&source_analysis, &target_analysis, &mut comparison.warnings);
    comparison
}

fn compare_logical_arguments(
    source: Option<LogicalFormat>,
    target: Option<LogicalFormat>,
    errors: &mut Vec<FormatComparisonIssue>,
) {
    let (Some(source), Some(target)) = (source, target) else {
        return;
    };
    if source.arguments.len() != target.arguments.len() {
        errors.push(FormatComparisonIssue {
            code: "format_specifier_count_mismatch",
            message: format!(
                "format specifier count mismatch: source has {} format arguments, translation has {}",
                source.arguments.len(),
                target.arguments.len()
            ),
        });
        return;
    }
    for (position, source_type) in &source.arguments {
        match target.arguments.get(position) {
            Some(target_type) if target_type == source_type => {}
            Some(_) => errors.push(FormatComparisonIssue {
                code: "format_specifier_type_mismatch",
                message: format!(
                    "format specifier type mismatch: argument {position} has an incompatible type"
                ),
            }),
            None => errors.push(FormatComparisonIssue {
                code: "format_specifier_count_mismatch",
                message: format!(
                    "format specifier count mismatch: translation is missing argument {position}"
                ),
            }),
        }
    }
    if !errors.is_empty() {
        return;
    }
    if source.occurrences.len() != target.occurrences.len() {
        errors.push(FormatComparisonIssue {
            code: "format_specifier_count_mismatch",
            message: format!(
                "format specifier count mismatch: source has {} format occurrences, translation has {}",
                source.occurrences.len(),
                target.occurrences.len()
            ),
        });
        return;
    }
    let mut source_occurrences = source.occurrences;
    let mut target_occurrences = target.occurrences;
    source_occurrences.sort_unstable();
    target_occurrences.sort_unstable();
    if source_occurrences != target_occurrences {
        errors.push(FormatComparisonIssue {
            code: "format_specifier_type_mismatch",
            message: "format specifier type mismatch: translation does not preserve each format occurrence's position, flags, width, precision, length modifier, and conversion".to_string(),
        });
    }
}

fn compare_ambiguous_sequences(
    source: &FormatAnalysis,
    target: &FormatAnalysis,
    warnings: &mut Vec<FormatComparisonIssue>,
) {
    let source_values: Vec<&str> = source
        .ambiguous
        .iter()
        .map(|value| value.raw.as_str())
        .collect();
    let target_values: Vec<&str> = target
        .ambiguous
        .iter()
        .map(|value| value.raw.as_str())
        .collect();
    if source_values != target_values {
        warnings.push(FormatComparisonIssue {
            code: "ambiguous_format_sequence_mismatch",
            message: format!(
                "ambiguous percent sequences differ: source {source_values:?}, translation {target_values:?}"
            ),
        });
    }
}

pub(super) fn append_analysis_problems(
    side: &str,
    analysis: &FormatAnalysis,
    errors: &mut Vec<FormatComparisonIssue>,
) {
    for problem in &analysis.problems {
        let (code, description) = match problem.code {
            "invalid_positional_argument" => {
                ("invalid_positional_argument", "invalid positional argument")
            }
            _ => ("invalid_format_specifier", "invalid format sequence"),
        };
        errors.push(FormatComparisonIssue {
            code,
            message: format!("{side} contains {description} {}", problem.raw),
        });
    }
}

pub(super) fn logical_arguments(
    side: &str,
    analysis: &FormatAnalysis,
    errors: &mut Vec<FormatComparisonIssue>,
    scope: FormatScope,
) -> Option<LogicalFormat> {
    let has_positional = analysis.arguments.iter().any(has_any_position);
    let has_sequential = analysis.arguments.iter().any(has_any_sequential_argument);
    if has_positional && has_sequential && !scope.mixes_numbering() {
        errors.push(FormatComparisonIssue {
            code: "mixed_positional_arguments",
            message: format!("{side} mixes positional and non-positional format arguments"),
        });
        return None;
    }

    let mut next_position = scope.first_unnumbered();
    let mut arguments = BTreeMap::new();
    let mut occurrences = Vec::with_capacity(analysis.arguments.len());
    let mut compatible = true;
    let mut incompatibility_reported = false;
    for argument in &analysis.arguments {
        let width = resolve_component(
            argument.width.as_deref(),
            argument.width_position,
            &mut next_position,
        );
        let precision = resolve_component(
            argument.precision.as_deref(),
            argument.precision_position,
            &mut next_position,
        );
        let value_position = argument
            .position
            .unwrap_or_else(|| take_position(&mut next_position));
        if let Some(DynamicComponent::Dynamic(position)) = width {
            compatible &= register_argument(
                side,
                position,
                ArgumentType::Int,
                &mut arguments,
                errors,
                &mut incompatibility_reported,
            );
        }
        if let Some(DynamicComponent::Dynamic(position)) = precision {
            compatible &= register_argument(
                side,
                position,
                ArgumentType::Int,
                &mut arguments,
                errors,
                &mut incompatibility_reported,
            );
        }
        let Some(value_type) = argument_type(argument) else {
            errors.push(FormatComparisonIssue {
                code: "invalid_format_specifier",
                message: format!(
                    "{side} contains an unsupported format argument {}",
                    argument.raw
                ),
            });
            compatible = false;
            continue;
        };
        compatible &= register_argument(
            side,
            value_position,
            value_type,
            &mut arguments,
            errors,
            &mut incompatibility_reported,
        );
        occurrences.push(FormatOccurrence {
            position: value_position,
            signature: ArgumentSignature {
                flags: argument.flags.clone(),
                width,
                precision,
                length_modifier: argument.length_modifier.clone(),
                conversion: argument.conversion,
            },
        });
    }
    validate_positions(side, &arguments, errors, scope)?;
    compatible.then_some(LogicalFormat {
        arguments,
        occurrences,
    })
}

fn validate_positions(
    side: &str,
    arguments: &BTreeMap<u32, ArgumentType>,
    errors: &mut Vec<FormatComparisonIssue>,
    scope: FormatScope,
) -> Option<()> {
    if arguments.contains_key(&0) {
        errors.push(FormatComparisonIssue {
            code: "missing_positional_argument",
            message: format!("{side} uses positional argument zero or omits a required position"),
        });
        return None;
    }
    if scope == FormatScope::Whole
        && arguments
            .keys()
            .enumerate()
            .any(|(index, position)| *position != index as u32 + 1)
    {
        errors.push(FormatComparisonIssue {
            code: "missing_positional_argument",
            message: format!("{side} has a gap in positional arguments"),
        });
        return None;
    }
    Some(())
}

fn register_argument(
    side: &str,
    position: u32,
    argument_type: ArgumentType,
    arguments: &mut BTreeMap<u32, ArgumentType>,
    errors: &mut Vec<FormatComparisonIssue>,
    incompatibility_reported: &mut bool,
) -> bool {
    if let Some(existing) = arguments.get(&position) {
        if *existing == argument_type {
            return true;
        }
        if !*incompatibility_reported {
            errors.push(FormatComparisonIssue {
                code: "incompatible_positional_argument",
                message: format!(
                    "{side} reuses positional argument {position} with incompatible argument types"
                ),
            });
            *incompatibility_reported = true;
        }
        return false;
    }
    arguments.insert(position, argument_type);
    true
}

pub(super) fn argument_type(argument: &FormatArgument) -> Option<ArgumentType> {
    use ArgumentType::{
        CharPointer, CountPointer, Double, Int, IntMax, Long, LongDouble, LongLong, Object,
        PtrDiff, SignedSize, Size, UnsignedInt, UnsignedIntMax, UnsignedLong, UnsignedLongLong,
        Utf16Pointer, VoidPointer,
    };

    // POSIX defines dynamic width/precision as `int`. Foundation's `h`/`hh`
    // integer values undergo the default integer promotions, so they consume
    // that same ABI type even for an unsigned narrow conversion.
    let argument_type = match (argument.length_modifier.as_deref(), argument.conversion) {
        (None, '@') => Object,
        (None, 'd' | 'D' | 'i' | 'c' | 'C')
        | (Some("h" | "hh"), 'd' | 'i' | 'o' | 'u' | 'x' | 'X') => Int,
        (None, 'o' | 'O' | 'u' | 'U' | 'x' | 'X') => UnsignedInt,
        (Some("l"), 'd' | 'i') => Long,
        (Some("l"), 'o' | 'u' | 'x' | 'X') => UnsignedLong,
        (Some("ll" | "q"), 'd' | 'i') => LongLong,
        (Some("ll" | "q"), 'o' | 'u' | 'x' | 'X') => UnsignedLongLong,
        (Some("j"), 'd' | 'i') => IntMax,
        (Some("j"), 'o' | 'u' | 'x' | 'X') => UnsignedIntMax,
        (Some("z"), 'd' | 'i') => SignedSize,
        (Some("z"), 'o' | 'u' | 'x' | 'X') => Size,
        (Some("t"), 'd' | 'i') => PtrDiff,
        // Apple's positional extractor fetches unsigned z/t values as the same T_SIZET role.
        (Some("t"), 'o' | 'u' | 'x' | 'X') => Size,
        (None | Some("l"), 'a' | 'A' | 'e' | 'E' | 'f' | 'F' | 'g' | 'G') => Double,
        (Some("L"), 'a' | 'A' | 'e' | 'E' | 'f' | 'F' | 'g' | 'G') => LongDouble,
        (None, 's') => CharPointer,
        (None, 'S') => Utf16Pointer,
        (None, 'p') => VoidPointer,
        (None, 'n') => CountPointer,
        _ => return None,
    };
    Some(argument_type)
}

fn resolve_component(
    component: Option<&str>,
    explicit_position: Option<u32>,
    next_position: &mut u32,
) -> Option<DynamicComponent> {
    match component {
        Some("*") => Some(DynamicComponent::Dynamic(
            explicit_position.unwrap_or_else(|| take_position(next_position)),
        )),
        Some(value) => Some(DynamicComponent::Fixed(value.to_string())),
        None => None,
    }
}

fn take_position(next: &mut u32) -> u32 {
    let position = *next;
    *next = next.saturating_add(1);
    position
}

fn has_any_position(argument: &FormatArgument) -> bool {
    argument.position.is_some()
        || argument.width_position.is_some()
        || argument.precision_position.is_some()
}

fn has_any_sequential_argument(argument: &FormatArgument) -> bool {
    argument.position.is_none()
        || (argument.width.as_deref() == Some("*") && argument.width_position.is_none())
        || (argument.precision.as_deref() == Some("*") && argument.precision_position.is_none())
}

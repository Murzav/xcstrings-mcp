//! Compare one catalog leaf, whose arguments may be shared with other leaves.

use super::comparison::{
    LogicalFormat, append_analysis_problems, compare_in_scope, logical_arguments,
};
use super::placeholders::compare_substitution_placeholders;
use super::{FormatComparison, analyze_format};

/// Where a text sits in its localization. This decides how Foundation numbers
/// its arguments and whether another leaf can use the ones it leaves out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormatScope {
    /// A complete format string.
    Whole,
    /// One of several plural or device forms.
    Variation,
    /// A string that references substitutions. Unnumbered arguments count from
    /// 1 on their own; the numbered references do not advance them.
    Parent,
    /// A form of a substitution, where unnumbered arguments start at `argNum`.
    Substitution(u32),
}

impl FormatScope {
    pub(super) fn mixes_numbering(self) -> bool {
        matches!(self, Self::Parent | Self::Substitution(_))
    }

    pub(super) fn first_unnumbered(self) -> u32 {
        match self {
            Self::Substitution(number) => number,
            _ => 1,
        }
    }
}

/// A leaf as written, and with `%arg` and `%#@name@` replaced by the numbered
/// arguments they stand for.
pub(crate) struct LeafText<'a> {
    pub raw: &'a str,
    pub expanded: String,
}

/// `other` is the source's `other` form when the leaf is another plural form.
pub(crate) fn compare_leaf_texts(
    source: &LeafText<'_>,
    other: Option<&LeafText<'_>>,
    target: &LeafText<'_>,
    scope: FormatScope,
) -> FormatComparison {
    let mut comparison = compare_in_scope(&source.expanded, &target.expanded, scope);
    if comparison.errors.is_empty() {
        return comparison;
    }
    if other.is_some_and(|other| shows_omitted_number(source, other, target, scope)) {
        comparison.errors.clear();
        return comparison;
    }
    if matches!(scope, FormatScope::Substitution(_)) {
        // Prefer a message about the text the translator sees.
        let mut raw = compare_in_scope(source.raw, target.raw, scope);
        compare_substitution_placeholders(source.raw, target.raw, &mut raw.errors);
        if !raw.errors.is_empty() {
            return raw;
        }
    }
    comparison
}

/// English writes "One file" where `one` means only 1, but Ukrainian uses `one`
/// for 21 and 31 too and has to show the number. Accept exactly that argument,
/// as the source's `other` form formats it, on top of what the source form has.
fn shows_omitted_number(
    source: &LeafText<'_>,
    other: &LeafText<'_>,
    target: &LeafText<'_>,
    scope: FormatScope,
) -> bool {
    let (Some(source), Some(other), Some(target)) = (
        logical(&source.expanded, scope),
        logical(&other.expanded, scope),
        logical(&target.expanded, scope),
    ) else {
        return false;
    };
    let number = match scope {
        FormatScope::Substitution(number) => Some(number),
        _ => other
            .arguments
            .iter()
            .find(|(_, kind)| kind.is_number())
            .map(|(position, _)| *position),
    };
    let Some((number, kind)) =
        number.and_then(|number| Some((number, *other.arguments.get(&number)?)))
    else {
        return false;
    };
    if source.arguments.get(&number) == Some(&kind) {
        return false;
    }
    if target.occurrences == other.occurrences {
        return true;
    }
    let mut remaining = target.occurrences;
    let Some(index) = remaining.iter().position(|occurrence| {
        occurrence.position == number && other.occurrences.contains(occurrence)
    }) else {
        return false;
    };
    remaining.remove(index);
    remaining == source.occurrences
}

/// Arguments of a text without format errors, with occurrences in a fixed order.
fn logical(text: &str, scope: FormatScope) -> Option<LogicalFormat> {
    let analysis = analyze_format(text);
    let mut errors = Vec::new();
    append_analysis_problems("text", &analysis, &mut errors);
    let mut logical = logical_arguments("text", &analysis, &mut errors, scope)?;
    logical.occurrences.sort_unstable();
    errors.is_empty().then_some(logical)
}

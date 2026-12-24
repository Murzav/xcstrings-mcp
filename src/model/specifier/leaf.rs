//! Compare one catalog leaf, whose arguments may be shared with other leaves.

use super::comparison::{
    ArgumentType, FormatOccurrence, LogicalFormat, append_analysis_problems, compare_in_scope,
    logical_arguments,
};
use super::placeholders::compare_substitution_placeholders;
use super::{FormatComparison, FormatComparisonIssue, analyze_format};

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
    pub substitutions: Vec<ReferencedForms>,
}

/// The forms, expanded, of a substitution that a text references.
pub(crate) struct ReferencedForms {
    pub position: u32,
    pub texts: Vec<String>,
}

/// `other` is the source's `other` form when the leaf is another plural form.
pub(crate) fn compare_leaf_texts(
    source: &LeafText<'_>,
    other: Option<&LeafText<'_>>,
    target: &LeafText<'_>,
    scope: FormatScope,
) -> FormatComparison {
    if let Some(other) = other
        && reads_number_as_another_type(source, other, scope).is_some()
    {
        return compare_with_other(other, target, scope);
    }
    let mut comparison = compare_in_scope(&source.expanded, &target.expanded, scope);
    if comparison.errors.is_empty() {
        return comparison;
    }
    // A plain source may become a substitution whose forms show the other arguments.
    if source.substitutions.is_empty()
        && scope == FormatScope::Parent
        && arguments_with_forms(source, scope)
            .is_some_and(|all| Some(all) == arguments_with_forms(target, scope))
    {
        comparison.errors.clear();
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
    let Some((number, kind)) = plural_number(&other, scope) else {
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

/// The argument that chooses the plural form, as the `other` form formats it.
fn plural_number(other: &LogicalFormat, scope: FormatScope) -> Option<(u32, ArgumentType)> {
    let number = match scope {
        FormatScope::Substitution(number) => number,
        _ => *other.arguments.iter().find(|(_, kind)| kind.is_number())?.0,
    };
    Some((number, *other.arguments.get(&number)?))
}

/// "One file for %@" next to "%lld files for %@" makes Foundation read the number
/// as an object. Returns the position of that number.
fn reads_number_as_another_type(
    form: &LeafText<'_>,
    other: &LeafText<'_>,
    scope: FormatScope,
) -> Option<u32> {
    let form = logical(&form.expanded, scope)?;
    let (number, kind) = plural_number(&logical(&other.expanded, scope)?, scope)?;
    let read_as = form.arguments.get(&number)?;
    (kind.is_number() && !read_as.is_number()).then_some(number)
}

/// The source form itself crashes, so a translation must follow the `other` form
/// instead. It may leave out the number, but nothing else.
fn compare_with_other(
    other: &LeafText<'_>,
    target: &LeafText<'_>,
    scope: FormatScope,
) -> FormatComparison {
    let mut comparison = compare_in_scope(&other.expanded, &target.expanded, scope);
    if let Some(number) = reads_number_as_another_type(target, other, scope) {
        comparison.errors = vec![FormatComparisonIssue {
            code: "plural_argument_conflict",
            message: format!(
                "argument {number} is a number in the 'other' form but not in this form, which \
                 crashes the app; a form without the number must name positions, such as %2$@"
            ),
        }];
    } else if let (Some(mut expected), Some(target)) = (
        logical(&other.expanded, scope),
        logical(&target.expanded, scope),
    ) && let Some((number, _)) = plural_number(&expected, scope)
    {
        expected
            .occurrences
            .retain(|occurrence| occurrence.position != number);
        if expected.occurrences == target.occurrences {
            comparison.errors.clear();
        }
    }
    comparison
}

/// All arguments a reader sees: those of the text itself and those that every form
/// of a referenced substitution shows besides its own number.
fn arguments_with_forms(text: &LeafText<'_>, scope: FormatScope) -> Option<Vec<FormatOccurrence>> {
    let mut all = logical(&text.expanded, scope)?.occurrences;
    for substitution in &text.substitutions {
        let scope = FormatScope::Substitution(substitution.position);
        let mut shared: Option<Vec<FormatOccurrence>> = None;
        for form in &substitution.texts {
            let mut shown = logical(form, scope)?.occurrences;
            shown.retain(|occurrence| occurrence.position != substitution.position);
            if shared.get_or_insert_with(|| shown.clone()) != &shown {
                return None;
            }
        }
        all.extend(shared.unwrap_or_default());
    }
    all.sort_unstable();
    Some(all)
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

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

/// `other` is the source's `other` form when the leaf is another plural form, and
/// `siblings` are all forms of the source's plural.
pub(crate) fn compare_leaf_texts(
    source: &LeafText<'_>,
    other: Option<&LeafText<'_>>,
    siblings: &[LeafText<'_>],
    target: &LeafText<'_>,
    scope: FormatScope,
) -> FormatComparison {
    for sibling in siblings {
        if let Some(number) = reads_number_as_another_type(source, sibling, scope) {
            return compare_with_sibling(sibling, number, target, scope);
        }
    }
    let mut comparison = compare_in_scope(&source.expanded, &target.expanded, scope);
    if comparison.errors.is_empty()
        && target.substitutions.is_empty()
        && let Some(position) = argument_shown_only_by_forms(source, target, scope)
    {
        comparison.errors.push(FormatComparisonIssue {
            code: "format_specifier_count_mismatch",
            message: format!(
                "format specifier count mismatch: translation is missing argument {position}, \
                 which the source shows in its substitution"
            ),
        });
    }
    if comparison.errors.is_empty() {
        return comparison;
    }
    // Where only one side has substitutions, their forms may show the other arguments.
    if (source.substitutions.is_empty() || target.substitutions.is_empty())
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
    sibling: &LeafText<'_>,
    scope: FormatScope,
) -> Option<u32> {
    // A plural form may skip arguments, which a complete string may not.
    let scope = match scope {
        FormatScope::Whole => FormatScope::Variation,
        _ => scope,
    };
    let form = logical(&form.expanded, scope)?;
    let sibling = logical(&sibling.expanded, scope)?;
    let mut numbers = sibling
        .arguments
        .iter()
        .filter(|(_, kind)| kind.is_number());
    numbers
        .find(|(position, _)| {
            form.arguments
                .get(position)
                .is_some_and(|read_as| !read_as.is_number())
        })
        .map(|(position, _)| *position)
}

/// The source form itself crashes, so a translation must follow the sibling form
/// that shows the number. It may leave out that number, but nothing else.
fn compare_with_sibling(
    sibling: &LeafText<'_>,
    number: u32,
    target: &LeafText<'_>,
    scope: FormatScope,
) -> FormatComparison {
    let mut comparison = compare_in_scope(&sibling.expanded, &target.expanded, scope);
    if let Some(number) = reads_number_as_another_type(target, sibling, scope) {
        comparison.errors = vec![number_conflict(number)];
    } else if let (Some(mut expected), Some(target)) = (
        logical(&sibling.expanded, scope),
        logical(&target.expanded, scope),
    ) {
        expected
            .occurrences
            .retain(|occurrence| occurrence.position != number);
        if expected.occurrences == target.occurrences {
            comparison.errors.clear();
        }
    }
    comparison
}

fn number_conflict(number: u32) -> FormatComparisonIssue {
    FormatComparisonIssue {
        code: "plural_argument_conflict",
        message: format!(
            "argument {number} is a number, but this form reads it as another type, which crashes \
             the app; name the positions of the other arguments, such as %2$@"
        ),
    }
}

/// Check a substitution form on its own: it must format the number as declared,
/// and take other arguments only from a source text that has no substitutions.
pub(crate) fn substitution_form_issue(
    form: &str,
    (number, specifier): (u32, &str),
    plain_source: Option<&str>,
) -> Option<FormatComparisonIssue> {
    let form = logical(form, FormatScope::Substitution(number))?.arguments;
    let declared = logical(&format!("%{specifier}"), FormatScope::Whole)?;
    if declared.arguments.get(&1)?.is_number()
        && form.get(&number).is_some_and(|kind| !kind.is_number())
    {
        return Some(number_conflict(number));
    }
    // The parent text may mix numbered and unnumbered arguments, so read both alike.
    let source = logical(plain_source?, FormatScope::Parent)?.arguments;
    form.iter()
        .filter(|(position, _)| **position != number)
        .find_map(|(position, kind)| match source.get(position) {
            Some(expected) if expected == kind => None,
            Some(_) => Some(FormatComparisonIssue {
                code: "format_specifier_type_mismatch",
                message: format!(
                    "format specifier type mismatch: argument {position} has an incompatible type"
                ),
            }),
            None => Some(FormatComparisonIssue {
                code: "format_specifier_count_mismatch",
                message: format!(
                    "format specifier count mismatch: the source has no argument {position}"
                ),
            }),
        })
}

/// The first argument that a plain translation loses because the source shows it
/// inside every form of a substitution instead of in its own text.
fn argument_shown_only_by_forms(
    source: &LeafText<'_>,
    target: &LeafText<'_>,
    scope: FormatScope,
) -> Option<u32> {
    let shown = logical(&target.expanded, scope)?.arguments;
    arguments_with_forms(source, scope)?
        .into_iter()
        .map(|occurrence| occurrence.position)
        .find(|position| !shown.contains_key(position))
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

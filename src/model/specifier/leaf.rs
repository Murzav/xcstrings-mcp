//! Compare one catalog leaf, whose arguments may be shared with other leaves.

use std::collections::BTreeSet;

use super::comparison::{
    ArgumentType, FormatOccurrence, LogicalFormat, append_analysis_problems, compare_in_scope,
    logical_arguments, report_unescaped_percent,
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
#[derive(Clone)]
pub(crate) struct ReferencedForms {
    pub name: String,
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
    let mut comparison = compare_arguments(source, other, siblings, target, scope);
    let mut texts = vec![source.expanded.as_str()];
    texts.extend(other.map(|other| other.expanded.as_str()));
    if comparison.errors.is_empty() {
        report_unescaped_percent(&texts, &target.expanded, &mut comparison);
    }
    if let Some(other) = other
        && may_show_the_wrong_argument(other, target, scope)
    {
        comparison.warnings.push(FormatComparisonIssue {
            code: "ambiguous_plural_argument",
            message: "this form has fewer arguments than the `other` form and takes the first of \
                      them; if it means a later one, name its position, such as %2$lld"
                .into(),
        });
    }
    comparison
}

fn compare_arguments(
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
    if scope == FormatScope::Parent {
        compare_all_arguments(source, target, &mut comparison);
    }
    if comparison.errors.is_empty() {
        return comparison;
    }
    if other.is_some_and(|other| {
        shows_omitted_number(source, other, target, scope)
            || names_the_position(source, other, target, scope)
    }) {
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

/// "One of %lld" next to "%lld of %lld" shows the first number. A translation may
/// name the argument that is meant, "%2$lld", if the `other` form has it.
fn names_the_position(
    source: &LeafText<'_>,
    other: &LeafText<'_>,
    target: &LeafText<'_>,
    scope: FormatScope,
) -> bool {
    let numbered = |text: &LeafText<'_>, expected: bool| {
        let arguments = analyze_format(text.raw).arguments;
        let mut arguments = arguments.iter();
        arguments.all(|argument| argument.position.is_some() == expected)
    };
    let (Some(shown), Some(meant), Some(all)) = (
        logical(&source.expanded, scope),
        logical(&target.expanded, scope),
        logical(&other.expanded, scope),
    ) else {
        return false;
    };
    let types = |format: &LogicalFormat| {
        let mut types: Vec<_> = format.arguments.values().copied().collect();
        types.sort_unstable();
        types
    };
    scope != FormatScope::Parent
        && numbered(source, false)
        && numbered(target, true)
        && types(&shown) == types(&meant)
        && meant
            .arguments
            .iter()
            .all(|(position, kind)| kind.is_number() || shown.arguments.get(position) == Some(kind))
        && meant
            .occurrences
            .iter()
            .all(|one| all.occurrences.contains(one))
}

/// The form counts its arguments from the first, although the `other` form has
/// more of the same type, so it may show another one than it means.
fn may_show_the_wrong_argument(
    other: &LeafText<'_>,
    form: &LeafText<'_>,
    scope: FormatScope,
) -> bool {
    let unnumbered = analyze_format(form.raw)
        .arguments
        .iter()
        .any(|argument| argument.position.is_none());
    let (Some(form), Some(other)) = (
        logical(&form.expanded, scope),
        logical(&other.expanded, scope),
    ) else {
        return false;
    };
    let last = form.arguments.iter().next_back();
    unnumbered
        && last.is_some_and(|(last, kind)| {
            let mut others = other.arguments.iter();
            others.any(|(position, other)| position > last && other == kind)
        })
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

pub(super) fn number_conflict(number: u32) -> FormatComparisonIssue {
    FormatComparisonIssue {
        code: "plural_argument_conflict",
        message: format!(
            "argument {number} is a number, but this form reads it as another type, which crashes \
             the app; name the positions of the other arguments, such as %2$@"
        ),
    }
}

/// Forms of a substitution that both sides have are compared with each other.
fn share_substitution(source: &LeafText<'_>, target: &LeafText<'_>) -> bool {
    source.substitutions.iter().any(|one| {
        let mut others = target.substitutions.iter();
        others.any(|other| one.name == other.name)
    })
}

/// Without a common substitution, one side may show an argument in its own text
/// and the other inside its forms. Only what a reader sees in total counts.
fn compare_all_arguments(
    source: &LeafText<'_>,
    target: &LeafText<'_>,
    comparison: &mut FormatComparison,
) {
    // `None` if the source forms differ from each other.
    let same = arguments_with_forms(source, FormatScope::Parent)
        .map(|all| arguments_with_forms(target, FormatScope::Parent) == Some(all));
    if same == Some(true) {
        comparison.errors.clear();
        return;
    }
    let (Some((expected, ever_source)), Some((shown, ever_target))) =
        (shown_positions(source), shown_positions(target))
    else {
        return;
    };
    // The source forms differ, so no count is right for all of them.
    if same.is_none()
        && expected.is_subset(&shown)
        && every_occurrence(source).is_some_and(|all| every_occurrence(target) == Some(all))
    {
        comparison.errors.clear();
    }
    // Forms of a common substitution are compared one by one instead.
    if comparison.errors.is_empty()
        && !share_substitution(source, target)
        && let Some(lost) = expected
            .difference(&shown)
            .next()
            .or_else(|| ever_source.difference(&ever_target).next())
    {
        comparison.errors.push(FormatComparisonIssue {
            code: "format_specifier_count_mismatch",
            message: format!(
                "format specifier count mismatch: translation is missing argument {lost}, which the \
                 source shows in its substitution"
            ),
        });
    }
}

/// Positions that a parent text shows whichever forms its substitutions take, and
/// those that it shows with some of them.
fn shown_positions(text: &LeafText<'_>) -> Option<(BTreeSet<u32>, BTreeSet<u32>)> {
    let mut shown: BTreeSet<u32> = logical(&text.expanded, FormatScope::Parent)?
        .arguments
        .into_keys()
        .collect();
    let mut ever = shown.clone();
    for substitution in &text.substitutions {
        let scope = FormatScope::Substitution(substitution.position);
        let mut common: Option<BTreeSet<u32>> = None;
        for form in &substitution.texts {
            let positions: BTreeSet<u32> = logical(form, scope)?.arguments.into_keys().collect();
            ever.extend(&positions);
            common = Some(match common {
                Some(common) => &common & &positions,
                None => positions,
            });
        }
        shown.extend(common.unwrap_or_default());
    }
    Some((shown, ever))
}

/// Positions that a reader sees beside the forms of substitution `name`: in the
/// parent text itself and in every form of its other substitutions.
pub(crate) fn shown_beside(parent: &LeafText<'_>, name: &str) -> Option<BTreeSet<u32>> {
    let others = parent.substitutions.iter().filter(|one| one.name != name);
    let rest = LeafText {
        raw: parent.raw,
        expanded: parent.expanded.clone(),
        substitutions: others.cloned().collect(),
    };
    Some(shown_positions(&rest)?.0)
}

/// Each argument, once per format, that the text or any form of it shows.
fn every_occurrence(text: &LeafText<'_>) -> Option<BTreeSet<FormatOccurrence>> {
    let mut all: BTreeSet<_> = logical(&text.expanded, FormatScope::Parent)?
        .occurrences
        .into_iter()
        .collect();
    for substitution in &text.substitutions {
        let scope = FormatScope::Substitution(substitution.position);
        for form in &substitution.texts {
            all.extend(logical(form, scope)?.occurrences);
        }
    }
    Some(all)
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
pub(super) fn logical(text: &str, scope: FormatScope) -> Option<LogicalFormat> {
    let analysis = analyze_format(text);
    let mut errors = Vec::new();
    append_analysis_problems("text", &analysis, &mut errors);
    let mut logical = logical_arguments("text", &analysis, &mut errors, scope)?;
    logical.occurrences.sort_unstable();
    errors.is_empty().then_some(logical)
}

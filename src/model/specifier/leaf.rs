//! Compare one catalog leaf, whose arguments may be shared with other leaves.

use std::collections::{BTreeMap, BTreeSet};

use super::comparison::{
    ArgumentType, FormatOccurrence, LogicalFormat, append_analysis_problems, argument_type,
    compare_in_scope, logical_arguments,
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
    for sibling in siblings {
        if let Some(number) = reads_number_as_another_type(source, sibling, scope) {
            return compare_with_sibling(sibling, number, target, scope);
        }
    }
    let mut comparison = compare_in_scope(&source.expanded, &target.expanded, scope);
    if scope == FormatScope::Parent && !share_substitution(source, target) {
        compare_all_arguments(source, target, &mut comparison);
    }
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
/// and take other arguments only from the source. `sources` are the source texts
/// in place of the parent text, or empty if the source says nothing.
pub(crate) fn substitution_form_issue(
    form: &str,
    (number, specifier): (u32, &str),
    sources: &[LeafText<'_>],
) -> Option<FormatComparisonIssue> {
    let form = logical(form, FormatScope::Substitution(number))?.arguments;
    let declared = logical(&format!("%{specifier}"), FormatScope::Whole)?;
    if declared.arguments.get(&1)?.is_number()
        && form.get(&number).is_some_and(|kind| !kind.is_number())
    {
        return Some(number_conflict(number));
    }
    if sources.is_empty() {
        return None;
    }
    let source = KnownArguments::of(sources);
    form.iter()
        .filter(|(position, _)| **position != number)
        .find_map(|(position, kind)| match source.types.get(position) {
            Some(expected) if expected == kind => None,
            None if source.may_have(*position, *kind) => None,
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
    let same = arguments_with_forms(source, FormatScope::Parent)
        .is_some_and(|all| arguments_with_forms(target, FormatScope::Parent) == Some(all));
    if same {
        comparison.errors.clear();
        return;
    }
    let (Some(expected), Some(shown)) = (always_shown(source), always_shown(target)) else {
        return;
    };
    if comparison.errors.is_empty()
        && let Some(lost) = expected.difference(&shown).next()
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

/// Positions that a parent text shows whichever forms its substitutions take.
fn always_shown(text: &LeafText<'_>) -> Option<BTreeSet<u32>> {
    let mut shown: BTreeSet<u32> = logical(&text.expanded, FormatScope::Parent)?
        .arguments
        .into_keys()
        .collect();
    for substitution in &text.substitutions {
        let scope = FormatScope::Substitution(substitution.position);
        let mut common: Option<BTreeSet<u32>> = None;
        for form in &substitution.texts {
            let positions: BTreeSet<u32> = logical(form, scope)?.arguments.into_keys().collect();
            common = Some(match common {
                Some(common) => &common & &positions,
                None => positions,
            });
        }
        shown.extend(common.unwrap_or_default());
    }
    Some(shown)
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

/// The arguments that the source shows to exist.
#[derive(Default)]
struct KnownArguments {
    types: BTreeMap<u32, ArgumentType>,
    /// Argument types of the source texts with format errors. Such a text does not
    /// tell the positions, so a translation may use any that fits.
    unclear: Vec<Vec<ArgumentType>>,
}

impl KnownArguments {
    /// Collect from the texts and all forms of their substitutions.
    fn of(texts: &[LeafText<'_>]) -> Self {
        let mut known = Self::default();
        for text in texts {
            // A parent text may mix numbered and unnumbered arguments.
            let Some(format) = logical(&text.expanded, FormatScope::Parent) else {
                known.add_unclear(&text.expanded, None);
                continue;
            };
            for (position, kind) in format.arguments {
                // Where plural forms contradict each other, the call passes the number.
                let entry = known.types.entry(position).or_insert(kind);
                if kind.is_number() {
                    *entry = kind;
                }
            }
        }
        // What the text itself says about an argument beats what a form says.
        for substitution in texts.iter().flat_map(|text| &text.substitutions) {
            let own = substitution.position;
            for form in &substitution.texts {
                match logical(form, FormatScope::Substitution(own)) {
                    Some(format) => {
                        for (position, kind) in format.arguments {
                            known.types.entry(position).or_insert(kind);
                        }
                    }
                    None => known.add_unclear(form, Some(own)),
                }
            }
        }
        known
    }

    fn add_unclear(&mut self, text: &str, own: Option<u32>) {
        let arguments = analyze_format(text).arguments;
        let others = arguments
            .iter()
            .filter(|argument| own.is_none() || argument.position != own);
        self.unclear
            .push(others.filter_map(argument_type).collect());
    }

    fn may_have(&self, position: u32, kind: ArgumentType) -> bool {
        // The number of a substitution is an argument too.
        let fits = |types: &Vec<ArgumentType>| {
            types.contains(&kind) && position as usize <= types.len() + 1
        };
        self.unclear.iter().any(fits)
    }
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

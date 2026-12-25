//! Check the form of a substitution against everything the source says about its
//! arguments, whichever names and shapes the source uses.

use std::collections::BTreeMap;

use super::comparison::{ArgumentType, argument_type, unescaped_percent};
use super::leaf::{logical, number_conflict};
use super::{FormatComparisonIssue, FormatScope, LeafText, analyze_format};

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

/// A percent sign in a form that would read an argument, unless some text of the
/// source has the same sequence.
pub(crate) fn unescaped_percent_in_form(
    form: &str,
    sources: &[LeafText<'_>],
) -> Option<FormatComparisonIssue> {
    let mut texts: Vec<&str> = Vec::new();
    for source in sources {
        texts.push(&source.expanded);
        let forms = source.substitutions.iter().flat_map(|one| &one.texts);
        texts.extend(forms.map(String::as_str));
    }
    unescaped_percent(&texts, form)
}

/// Whether a form takes the arguments of `reference` or leaves them to the parent
/// text. `reference` is the source form, or the current text of a form that only
/// the translation has; arguments that `sources` do not have may go.
pub(crate) fn form_keeps_arguments(
    reference: &str,
    form: &str,
    parent: &str,
    number: u32,
    sources: &[LeafText<'_>],
) -> bool {
    let scope = FormatScope::Substitution(number);
    let known = KnownArguments::of(sources).types;
    let (Some(form), Some(parent)) = (logical(form, scope), logical(parent, FormatScope::Parent))
    else {
        return false;
    };
    let expected = logical(reference, scope).map_or_else(|| known.clone(), |all| all.arguments);
    let by_parent = |position: &u32| *position != number && parent.arguments.contains_key(position);
    let kept = expected.iter().all(|(position, kind)| {
        known.get(position) != Some(kind)
            || form.arguments.contains_key(position)
            || by_parent(position)
    });
    // An argument that is new in the form must not stand in the parent text too.
    let mut added = form
        .arguments
        .keys()
        .filter(|position| !expected.contains_key(position));
    kept && !added.any(by_parent) && !known.is_empty()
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

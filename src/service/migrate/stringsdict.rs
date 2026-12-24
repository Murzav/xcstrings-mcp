//! Conversion of one `.stringsdict` entry into a catalog localization.
//!
//! Foundation numbers the arguments of a stringsdict format like this:
//! - a specifier without an explicit position takes the next argument;
//! - a plural variable takes one argument, `p`. Its forms are formatted with
//!   their own numbering, which starts at `p`, and the outer numbering always
//!   continues with `p + 1`, whatever the forms consumed.
//!
//! String Catalogs store that position in `argNum`, so every other specifier is
//! written with an explicit one. Mixing the two is what `xcstringstool
//! generate-symbols` rejects and what reads the wrong argument at runtime.

use std::collections::HashSet;

use indexmap::IndexSet;

use crate::error::XcStringsError;
use crate::model::specifier::{analyze_format, substitution_placeholder_ranges};
use crate::model::xcstrings::{
    Localization, OrderedMap, StringUnit, Substitution, TranslationState, Variations,
};
use crate::service::stringsdict_parser::{PluralVariable, StringsdictEntry};

/// Bounds the expansion: variables that reference each other in a cycle would
/// otherwise never stop producing placements.
const MAX_PLACEMENTS: usize = 256;

/// Bounds what one run may expand to. Every placement copies all forms of its
/// variable, so a file within the read limit could otherwise grow 256-fold.
const MAX_EXPANSION: usize = 64 * 1024 * 1024;

/// Approximate size of what the catalog writes around each text.
const TEXT_OVERHEAD: usize = 128;

/// The part of [`MAX_EXPANSION`] still unused, shared by all entries of a run.
pub(super) struct ExpansionBudget(usize);

impl ExpansionBudget {
    pub(super) const fn new() -> Self {
        Self(MAX_EXPANSION)
    }

    /// Charge every string that is copied per placement, before copying it.
    fn charge(
        &mut self,
        entry: &StringsdictEntry,
        placed: &IndexSet<(&str, u32)>,
    ) -> Result<(), XcStringsError> {
        let size = placed
            .iter()
            .filter_map(|&(name, _)| Some((name, entry.variables.get(name)?)))
            .flat_map(|(name, variable)| {
                [name, &variable.format_specifier]
                    .into_iter()
                    .chain(variable.forms.values().map(String::as_str))
            })
            .fold(0_usize, |size, text| {
                size.saturating_add(text.len())
                    .saturating_add(TEXT_OVERHEAD)
            });
        self.0 = self.0.checked_sub(size).ok_or_else(|| {
            XcStringsError::StringsdictParse(format!(
                "plural substitutions expand to more than {} MB at entry '{}'; \
                 migrate fewer files at once",
                MAX_EXPANSION / (1024 * 1024),
                entry.key
            ))
        })?;
        Ok(())
    }
}

pub(super) struct ConvertedEntry {
    pub localization: Localization,
    /// Referenced variables the entry does not define as plural rules.
    pub undefined_variables: Vec<String>,
    /// Defined variables no text refers to. They have no argument, which a
    /// catalog cannot express, and no effect, so they are left out.
    pub unused_variables: Vec<String>,
}

/// The variable of a format key that is exactly `%#@name@`, when its forms can
/// stand alone. Without a substitution `xcstringstool` infers the counter from
/// them, so they must show it: the declared specifier, as the first argument.
fn simple_plural(entry: &StringsdictEntry) -> Option<&PluralVariable> {
    let name = entry.format_key.strip_prefix("%#@")?.strip_suffix('@')?;
    if entry.variables.len() != 1 {
        return None;
    }
    let variable = entry.variables.get(name)?;
    let mut shows_counter = false;
    for form in variable.forms.values() {
        for (token, position) in numbered_tokens(form, 1) {
            let is_counter = position == 1 && token.explicit == variable.format_specifier;
            if token.variable.is_some() || !(is_counter || token.explicit == "@" && position > 1) {
                return None;
            }
            shows_counter |= is_counter;
        }
    }
    shows_counter.then_some(variable)
}

/// Whether the entry can be written as plain plural variations. One locale that
/// cannot decides for all of its key: translations are paired with their source
/// by structure.
pub(super) fn fits_plain_variations(entry: &StringsdictEntry) -> bool {
    simple_plural(entry).is_some()
}

pub(super) fn convert_entry(
    entry: &StringsdictEntry,
    plain_variations: bool,
    budget: &mut ExpansionBudget,
) -> Result<ConvertedEntry, XcStringsError> {
    if plain_variations && let Some(variable) = simple_plural(entry) {
        return Ok(ConvertedEntry {
            localization: Localization {
                variations: Some(plural_variations(&variable.forms, str::to_owned)),
                ..Default::default()
            },
            undefined_variables: Vec::new(),
            unused_variables: Vec::new(),
        });
    }

    let placements = Placements::collect(entry, budget)?;
    let substitutions: OrderedMap<String, Substitution> = placements
        .names
        .iter()
        .filter_map(|(&(variable, position), name)| {
            let variable = entry.variables.get(variable)?;
            let own = Some((position, variable.format_specifier.as_str()));
            let substitution = Substitution {
                arg_num: Some(position),
                format_specifier: Some(variable.format_specifier.clone()),
                variations: Some(plural_variations(&variable.forms, |form| {
                    placements.rewrite(form, position, own)
                })),
                ..Default::default()
            };
            Some((name.clone(), substitution))
        })
        .collect();

    let value = placements.rewrite(&entry.format_key, 1, None);
    let unused_variables = entry
        .variables
        .keys()
        .filter(|name| !placements.names.keys().any(|(placed, _)| placed == name))
        .cloned()
        .collect();
    Ok(ConvertedEntry {
        localization: Localization {
            string_unit: Some(StringUnit::new(TranslationState::Translated, value)),
            substitutions: (!substitutions.is_empty()).then_some(substitutions),
            ..Default::default()
        },
        undefined_variables: placements
            .undefined
            .into_iter()
            .map(str::to_owned)
            .collect(),
        unused_variables,
    })
}

fn plural_variations<'a>(
    forms: impl IntoIterator<Item = (&'a String, &'a String)>,
    mut convert: impl FnMut(&str) -> String,
) -> Variations {
    let plural: OrderedMap<String, Localization> = forms
        .into_iter()
        .map(|(category, value)| {
            let unit = StringUnit::new(TranslationState::Translated, convert(value));
            (category.clone(), Localization::with_unit(unit))
        })
        .collect();
    Variations {
        plural: Some(plural),
        ..Default::default()
    }
}

/// Which argument every plural variable formats, and the substitution names.
struct Placements<'a> {
    /// (variable, position) → substitution name, in declaration order. A catalog
    /// substitution has one `argNum`, so a variable used for two arguments needs
    /// two substitutions.
    names: OrderedMap<(&'a str, u32), String>,
    undefined: IndexSet<&'a str>,
}

impl<'a> Placements<'a> {
    /// Follow every reference from the format key through the plural forms.
    fn collect(
        entry: &'a StringsdictEntry,
        budget: &mut ExpansionBudget,
    ) -> Result<Self, XcStringsError> {
        let mut placed: IndexSet<(&'a str, u32)> = IndexSet::new();
        let mut undefined: IndexSet<&'a str> = IndexSet::new();
        let mut visit = |placed: &mut IndexSet<(&'a str, u32)>, text: &'a str, first: u32| {
            for (token, position) in numbered_tokens(text, first) {
                match token.variable {
                    Some(name) if entry.variables.contains_key(name) => {
                        placed.insert((name, position));
                    }
                    Some(name) => {
                        undefined.insert(name);
                    }
                    None => {}
                }
                if placed.len() > MAX_PLACEMENTS {
                    return Err(XcStringsError::StringsdictParse(format!(
                        "entry '{}' needs more than {MAX_PLACEMENTS} plural substitutions; \
                         do its variables reference each other?",
                        entry.key
                    )));
                }
            }
            Ok(())
        };

        visit(&mut placed, &entry.format_key, 1)?;
        let mut next = 0;
        while let Some(&(name, position)) = placed.get_index(next) {
            for form in entry.variables[name].forms.values() {
                visit(&mut placed, form, position)?;
            }
            next += 1;
        }

        budget.charge(entry, &placed)?;

        // Names must not depend on word order, which differs between locales:
        // the lowest argument keeps the variable's name, others get a suffix.
        placed
            .sort_by_cached_key(|&(name, position)| (entry.variables.get_index_of(name), position));
        let mut taken: HashSet<String> = placed
            .iter()
            .map(|&(name, _)| name)
            .chain(undefined.iter().copied())
            .map(str::to_owned)
            .collect();
        let mut names: OrderedMap<(&'a str, u32), String> = OrderedMap::with_capacity(placed.len());
        let mut previous = None;
        for (variable, position) in placed {
            let mut name = variable.to_owned();
            if previous == Some(variable) {
                name = format!("{variable}_{position}");
                while !taken.insert(name.clone()) {
                    name.push('_');
                }
            }
            previous = Some(variable);
            names.insert((variable, position), name);
        }
        Ok(Self { names, undefined })
    }

    /// Rewrite `text`, whose implicit numbering starts at `first`, with explicit
    /// positions. `own` is the argument and specifier `%arg` stands for.
    fn rewrite(&self, text: &str, first: u32, own: Option<(u32, &str)>) -> String {
        let mut result = String::with_capacity(text.len() + 8);
        let mut copied = 0;
        for (token, position) in numbered_tokens(text, first) {
            result.push_str(&text[copied..token.start]);
            copied = token.end;
            let Some(variable) = token.variable else {
                let explicit = &token.explicit;
                if own == Some((position, explicit)) && arg_token_ends_before(&text[token.end..]) {
                    result.push_str("%arg");
                } else {
                    result.push_str(&format!("%{position}${explicit}"));
                }
                continue;
            };
            let name = self
                .names
                .get(&(variable, position))
                .map_or(variable, String::as_str);
            match token.position {
                Some(position) => result.push_str(&format!("%{position}$#@{name}@")),
                None => result.push_str(&format!("%#@{name}@")),
            }
        }
        result.push_str(&text[copied..]);
        result
    }
}

/// `%arg` directly before a word character would read as a longer word, and a
/// combining mark or joiner would attach to its `g`.
fn arg_token_ends_before(rest: &str) -> bool {
    let Some(next) = rest.chars().next() else {
        return true;
    };
    if !next.is_ascii() && !next.is_alphanumeric() {
        return false;
    }
    !substitution_placeholder_ranges(&format!("%arg{next}")).is_empty()
}

/// Tokens of `text` with the argument each one formats; implicit numbering
/// starts at `first`. `*` widths and precisions take their arguments, which
/// become explicit too, before the value does: `%*d` → `*1$d` for argument 2.
fn numbered_tokens(text: &str, first: u32) -> Vec<(Token<'_>, u32)> {
    let mut next = first;
    let mut take = || {
        let position = next;
        next = next.saturating_add(1);
        position
    };
    tokens(text)
        .into_iter()
        .map(|mut token| {
            if token.variable.is_none() {
                let body = std::mem::take(&mut token.explicit);
                let mut rest = body.as_str();
                while let Some((before, after)) = rest.split_once('*') {
                    token.explicit.push_str(before);
                    token.explicit.push('*');
                    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                    if !after[digits..].starts_with('$') {
                        token.explicit.push_str(&format!("{}$", take()));
                    }
                    rest = after;
                }
                token.explicit.push_str(rest);
            }
            let position = token.position.unwrap_or_else(&mut take);
            (token, position)
        })
        .collect()
}

struct Token<'t> {
    start: usize,
    end: usize,
    position: Option<u32>,
    /// Set for `%#@name@` references.
    variable: Option<&'t str>,
    /// The specifier without `%` and value position.
    explicit: String,
}

/// Everything in `text` that consumes an argument, in order of appearance.
///
/// Legacy values are format strings by definition, so sequences the analyzer
/// calls ambiguous in prose (`%dkm`) count, as do C pairs it does not know (`%li`).
fn tokens(text: &str) -> Vec<Token<'_>> {
    let analysis = analyze_format(text);
    let mut spans: Vec<(usize, usize)> = analysis
        .arguments
        .iter()
        .map(|argument| (argument.start, argument.end))
        .chain(analysis.ambiguous.iter().map(|span| (span.start, span.end)))
        .chain(
            analysis
                .problems
                .iter()
                .filter(|problem| problem.code == "invalid_modifier_conversion")
                .map(|problem| (problem.start, problem.end)),
        )
        .collect();
    spans.sort_unstable();
    spans
        .into_iter()
        .map(|(start, end)| {
            let raw = &text[start..end];
            let digits = raw[1..].bytes().take_while(u8::is_ascii_digit).count();
            let position = raw[1 + digits..]
                .starts_with('$')
                .then(|| raw[1..=digits].parse().ok())
                .flatten();
            let variable = raw
                .ends_with("#@")
                .then(|| text[end..].split_once('@'))
                .flatten()
                .map(|(name, _)| name)
                .filter(|name| !name.is_empty() && !name.contains('%'));
            Token {
                start,
                end: variable.map_or(end, |name| end + name.len() + 1),
                position,
                variable,
                explicit: match position {
                    Some(_) => raw[digits + 2..].to_owned(),
                    None => raw[1..].to_owned(),
                },
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "stringsdict_tests.rs"]
mod tests;

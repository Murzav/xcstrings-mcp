use crate::model::specifier::{
    FormatComparison, FormatComparisonIssue, FormatScope, LeafText, ReferencedForms,
    compare_leaf_texts, dropped_argument, form_keeps_arguments, omitted_number,
    substitution_form_issue, substitution_placeholder_ranges, unescaped_percent_in_form,
};
use crate::model::xcstrings::{
    DeviceCategory, Localization, Substitution, Variations, paths::LeafStep,
    references::substitution_references,
};

/// The texts and substitution metadata one leaf is checked against.
pub(crate) struct LeafCheck<'a, S, T> {
    pub path: &'a [LeafStep],
    pub source: &'a str,
    /// The source's `other` form next to a leaf of another plural category.
    pub source_other: Option<&'a str>,
    /// All forms of the source's plural.
    pub source_forms: Vec<&'a str>,
    /// The source texts in place of the one around a substitution form.
    pub source_roots: Vec<&'a str>,
    /// The translation of the text around a substitution form.
    pub target_root: Option<&'a str>,
    /// The present translation of a leaf without a source counterpart.
    pub current: Option<&'a str>,
    pub target: &'a str,
    /// Each side has its own metadata: names and argument numbers may differ.
    pub source_metadata: S,
    pub target_metadata: T,
}

impl<'a, S, T> LeafCheck<'a, S, T>
where
    S: Fn(&str) -> Option<&'a Substitution>,
    T: Fn(&str) -> Option<&'a Substitution>,
{
    pub(crate) fn compare(&self) -> FormatComparison {
        self.compare_expanded()
            .unwrap_or_else(|message| FormatComparison {
                errors: vec![FormatComparisonIssue {
                    code: "substitution_reference_mismatch",
                    message,
                }],
                ..Default::default()
            })
    }

    /// A name shared with the source must format the same argument; otherwise two
    /// arguments of one type trade places without any specifier mismatch.
    fn traded_argument(&self) -> Result<Option<String>, String> {
        for reference in substitution_references(self.target)? {
            let name = &reference.name;
            let expected = (self.source_metadata)(name).and_then(|metadata| metadata.arg_num);
            let actual = (self.target_metadata)(name).and_then(|metadata| metadata.arg_num);
            if let (Some(expected), Some(actual)) = (expected, actual)
                && expected != actual
            {
                return Ok(Some(format!(
                    "substitution '{name}' uses argument {actual}, but the source uses argument {expected}"
                )));
            }
        }
        Ok(None)
    }

    fn compare_expanded(&self) -> Result<FormatComparison, String> {
        // `%arg` is the same argument on both sides even if a translation numbers
        // its substitutions differently; the parent string is what compares those.
        let own = self
            .path
            .iter()
            .find_map(|step| match step {
                LeafStep::Substitution(name) => Some(number(name, &self.target_metadata)),
                _ => None,
            })
            .transpose()?;
        let fallback = LeafStep::Device(DeviceCategory::Other);
        if self.path.contains(&fallback) && !substitution_references(self.target)?.is_empty() {
            return Err("the Apple compiler refuses a substitution in `device.other`".into());
        }
        if own.is_none()
            && let Some(message) = self.traded_argument()?
        {
            return Ok(FormatComparison {
                errors: vec![FormatComparisonIssue {
                    code: "substitution_argument_mismatch",
                    message,
                }],
                ..Default::default()
            });
        }
        let source = expand(self.source, own, &self.source_metadata)?;
        let target = expand(self.target, own, &self.target_metadata)?;
        let mut moved = false;
        let mut percent = None;
        let mut omitted = None;
        if let Some(own) = own {
            let roots = self
                .source_roots
                .iter()
                .map(|text| expand(text, None, &self.source_metadata))
                .collect::<Result<Vec<_>, _>>()?;
            if let Some(issue) = substitution_form_issue(&target.expanded, own, &roots) {
                return Ok(FormatComparison {
                    errors: vec![issue],
                    ..Default::default()
                });
            }
            percent = unescaped_percent_in_form(&target.expanded, &roots);
            if let Some(parent) = self.target_root {
                let parent = expand(parent, None, &self.target_metadata)?;
                let is_other =
                    matches!(self.path.last(), Some(LeafStep::Plural(form)) if form == "other");
                let current = self.current.filter(|text| !text.is_empty());
                let current = current
                    .map(|text| expand(text, Some(own), &self.target_metadata))
                    .transpose()?;
                let (form, parent_text) = (&target.expanded, &parent.expanded);
                omitted = current
                    .and_then(|current| {
                        dropped_argument(&current.expanded, form, parent_text, own.0, &roots)
                    })
                    .or_else(|| {
                        let source = roots.last().filter(|_| is_other)?;
                        omitted_number(form, parent_text, own.0, source)
                    });
                moved = form_keeps_arguments(
                    &source.expanded,
                    &target.expanded,
                    &parent.expanded,
                    own,
                    &roots,
                );
            }
        }
        let siblings = self
            .source_forms
            .iter()
            .map(|text| expand(text, own, &self.source_metadata))
            .collect::<Result<Vec<_>, _>>()?;
        let other = self
            .source_other
            .map(|text| expand(text, own, &self.source_metadata))
            .transpose()?;
        let scope = if let Some((position, _)) = own {
            FormatScope::Substitution(position)
        } else if !substitution_references(self.source)?.is_empty()
            || !substitution_references(self.target)?.is_empty()
        {
            FormatScope::Parent
        } else if self.path.is_empty() {
            FormatScope::Whole
        } else {
            FormatScope::Variation
        };
        let mut comparison = compare_leaf_texts(&source, other.as_ref(), &siblings, &target, scope);
        if moved {
            comparison
                .errors
                .retain(|issue| issue.code == "unescaped_percent");
        }
        if comparison.errors.is_empty() {
            comparison.errors.extend(percent.or(omitted));
        }
        Ok(comparison)
    }
}

pub(super) fn node<'a>(root: &'a Localization, path: &[LeafStep]) -> Option<&'a Localization> {
    let Some((step, rest)) = path.split_first() else {
        return Some(root);
    };
    let branch = match step {
        LeafStep::Device(category) => root.variations.as_ref()?.device.as_ref()?.get(category)?,
        LeafStep::Plural(category) => root.variations.as_ref()?.plural.as_ref()?.get(category)?,
        LeafStep::Substitution(_) => return None,
    };
    node(branch, rest)
}

/// The sibling path of the plural form that carries the number in every
/// language, unless the leaf already is that form.
pub(crate) fn other_form(path: &[LeafStep]) -> Option<Vec<LeafStep>> {
    let (last, parent) = path.split_last()?;
    matches!(last, LeafStep::Plural(category) if category != "other").then(|| {
        let mut other = parent.to_vec();
        other.push(LeafStep::Plural("other".into()));
        other
    })
}

/// The paths of all forms of the plural that the leaf belongs to, or that stand
/// in its place where only the source is a plural.
pub(crate) fn plural_forms(path: &[LeafStep]) -> Vec<Vec<LeafStep>> {
    let parent = match path.split_last() {
        Some((LeafStep::Plural(_), parent)) => parent,
        _ => path,
    };
    ["zero", "one", "two", "few", "many", "other"]
        .map(|category| [parent, &[LeafStep::Plural(category.into())]].concat())
        .to_vec()
}

/// For a form of a substitution, the paths of all plural forms that may stand in
/// place of the text that references it.
pub(crate) fn parent_forms(path: &[LeafStep]) -> Vec<Vec<LeafStep>> {
    path.iter()
        .position(|step| matches!(step, LeafStep::Substitution(_)))
        .map(|index| plural_forms(&path[..index]))
        .unwrap_or_default()
}

/// The current text around the substitution that a leaf is a form of.
pub(crate) fn current_parent<'a>(
    target: Option<&'a Localization>,
    path: &[LeafStep],
) -> Option<&'a str> {
    let index = path
        .iter()
        .position(|step| matches!(step, LeafStep::Substitution(_)))?;
    let unit = node(target?, &path[..index])?.string_unit.as_ref()?;
    Some(unit.value.as_str())
}

fn number<'a>(
    name: &str,
    metadata: &impl Fn(&str) -> Option<&'a Substitution>,
) -> Result<(u32, &'a str), String> {
    metadata(name)
        .ok_or_else(|| format!("undefined substitution '{name}'"))?
        .validate_metadata()
}

/// Write the arguments a leaf takes through `%arg` and `%#@name@` explicitly.
fn expand<'t, 'a>(
    text: &'t str,
    own: Option<(u32, &str)>,
    metadata: &impl Fn(&str) -> Option<&'a Substitution>,
) -> Result<LeafText<'t>, String> {
    let mut replacements = Vec::new();
    let mut substitutions = Vec::new();
    for reference in substitution_references(text)? {
        let (position, specifier) = number(&reference.name, metadata)?;
        if reference.position.is_some_and(|actual| actual != position) {
            return Err(format!(
                "substitution '{}' argument position disagrees with metadata",
                reference.name
            ));
        }
        replacements.push((
            reference.start..reference.end,
            format!("%{position}${specifier}"),
        ));
        if own.is_none() {
            let variations = metadata(&reference.name).and_then(|sub| sub.variations.as_ref());
            let mut forms = Vec::new();
            for form in variations.map(form_texts).unwrap_or_default() {
                forms.push(expand(form, Some((position, specifier)), metadata)?.expanded);
            }
            substitutions.push(ReferencedForms {
                name: reference.name.clone(),
                position,
                texts: forms,
            });
        }
    }
    if let Some((position, specifier)) = own {
        for range in substitution_placeholder_ranges(text) {
            replacements.push((range, format!("%{position}${specifier}")));
        }
    }
    replacements.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut expanded = text.to_owned();
    for (range, value) in replacements {
        expanded.replace_range(range, &value);
    }
    Ok(LeafText {
        raw: text,
        expanded,
        substitutions,
    })
}

fn form_texts(variations: &Variations) -> Vec<&str> {
    let plural = variations.plural.iter().flat_map(|forms| forms.values());
    let device = variations.device.iter().flat_map(|forms| forms.values());
    plural
        .chain(device)
        .flat_map(|node| {
            let nested = node.variations.as_ref().map(form_texts).unwrap_or_default();
            let own = node.string_unit.as_ref().map(|unit| unit.value.as_str());
            own.into_iter().chain(nested)
        })
        // A blank form is not translated yet.
        .filter(|text| !text.is_empty())
        .collect()
}

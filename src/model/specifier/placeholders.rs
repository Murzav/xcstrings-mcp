use unicode_segmentation::UnicodeSegmentation;

use super::FormatComparisonIssue;

/// Report a translation that does not keep the number of `%arg` tokens.
pub(super) fn compare_substitution_placeholders(
    source: &str,
    target: &str,
    errors: &mut Vec<FormatComparisonIssue>,
) {
    let source_count = substitution_placeholder_ranges(source).len();
    let target_count = substitution_placeholder_ranges(target).len();
    if source_count != target_count {
        errors.push(FormatComparisonIssue {
            code: "substitution_placeholder_mismatch",
            message: format!(
                "substitution placeholder mismatch: source has {source_count}, translation has {target_count}"
            ),
        });
    }
}

/// Unescaped `%arg` tokens, wherever `xcstringstool compile` replaces them. A
/// following letter does not matter (`%argkm` becomes `%1$lldkm`), but a mark
/// or joiner does, because it belongs to the same character as the `g`.
pub fn substitution_placeholder_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut cursor = 0;
    let mut ranges = Vec::new();
    while let Some(relative) = text[cursor..].find('%') {
        let run_start = cursor + relative;
        let run_length = text[run_start..]
            .bytes()
            .take_while(|byte| *byte == b'%')
            .count();
        cursor = run_start + run_length;
        let start = cursor - 1;
        let end = start + "%arg".len();
        if run_length % 2 == 1
            && text[start..].starts_with("%arg")
            && text[end - 1..].graphemes(true).next() == Some("g")
        {
            ranges.push(start..end);
            cursor = end;
        }
    }
    ranges
}

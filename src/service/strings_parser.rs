use std::path::{Path, PathBuf};

use crate::error::XcStringsError;

mod syntax;
pub use syntax::parse_strings;

#[derive(Debug)]
pub struct StringsEntry {
    pub key: String,
    pub value: String,
    pub comment: Option<String>,
}

#[derive(Debug)]
pub struct DiscoveredStringsFile {
    pub path: PathBuf,
    pub locale: String,
    pub table_name: String,
    pub file_type: StringsFileType,
}

#[derive(Debug)]
pub enum StringsFileType {
    Strings,
    Stringsdict,
}

fn parse_err(line: usize, message: impl Into<String>) -> XcStringsError {
    XcStringsError::StringsParse {
        line,
        message: message.into(),
    }
}

/// Decode raw bytes detecting BOM: UTF-16LE/BE, UTF-8, with UTF-16LE fallback.
pub fn decode_strings_content(raw: &[u8]) -> Result<String, XcStringsError> {
    if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        return decode_utf16(raw, 2, u16::from_le_bytes);
    }
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        return decode_utf16(raw, 2, u16::from_be_bytes);
    }
    if raw.len() >= 3 && raw[0] == 0xEF && raw[1] == 0xBB && raw[2] == 0xBF {
        return String::from_utf8(raw[3..].to_vec())
            .map_err(|e| parse_err(0, format!("invalid UTF-8 after BOM: {e}")));
    }
    // Heuristic: UTF-16LE without BOM has null bytes at odd positions for ASCII content.
    // String::from_utf8 accepts null bytes, so check for the pattern first.
    if raw.len() >= 2 && raw.len().is_multiple_of(2) && looks_like_utf16le(raw) {
        return decode_utf16(raw, 0, u16::from_le_bytes);
    }
    String::from_utf8(raw.to_vec()).map_err(|e| parse_err(0, format!("invalid encoding: {e}")))
}

/// Check if raw bytes look like UTF-16LE: ASCII chars at even positions, null at odd positions.
fn looks_like_utf16le(raw: &[u8]) -> bool {
    // Sample the first few byte pairs
    let sample = raw.len().min(20);
    if sample < 2 {
        return false;
    }
    let mut null_at_odd = 0;
    let mut pairs = 0;
    for chunk in raw[..sample].as_chunks::<2>().0 {
        pairs += 1;
        if chunk[1] == 0 && chunk[0] != 0 {
            null_at_odd += 1;
        }
    }
    // If most odd bytes are null, it's likely UTF-16LE
    pairs > 0 && null_at_odd * 2 >= pairs
}

fn decode_utf16(
    raw: &[u8],
    skip: usize,
    conv: fn([u8; 2]) -> u16,
) -> Result<String, XcStringsError> {
    let data = &raw[skip..];
    if !data.len().is_multiple_of(2) {
        return Err(parse_err(0, "odd byte count for UTF-16 data"));
    }
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| conv([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).map_err(|e| parse_err(0, format!("invalid UTF-16: {e}")))
}

/// Extract locale from `.lproj` parent directory in path.
pub fn extract_locale_from_path(path: &Path) -> Result<String, XcStringsError> {
    for comp in path.components().rev() {
        if let std::path::Component::Normal(name) = comp
            && let Some(locale) = name.to_string_lossy().strip_suffix(".lproj")
        {
            return Ok(locale.to_owned());
        }
    }
    Err(parse_err(
        0,
        format!("no .lproj directory found in path: {}", path.display()),
    ))
}

/// Pick the `.strings` and `.stringsdict` files out of `.lproj` contents,
/// ordered by table and locale. Other files are ignored.
pub fn legacy_files(paths: Vec<PathBuf>) -> Vec<DiscoveredStringsFile> {
    let mut files: Vec<_> = paths.into_iter().filter_map(legacy_file).collect();
    files.sort_by(|a, b| {
        a.table_name
            .cmp(&b.table_name)
            .then(a.locale.cmp(&b.locale))
    });
    files
}

fn legacy_file(path: PathBuf) -> Option<DiscoveredStringsFile> {
    let file_type = match path.extension()?.to_str()? {
        "strings" => StringsFileType::Strings,
        "stringsdict" => StringsFileType::Stringsdict,
        _ => return None,
    };
    Some(DiscoveredStringsFile {
        locale: extract_locale_from_path(&path).ok()?,
        table_name: path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Unknown")
            .to_owned(),
        path,
        file_type,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_utf8_no_bom() {
        assert_eq!(
            decode_strings_content(b"\"k\" = \"v\";").unwrap(),
            "\"k\" = \"v\";"
        );
    }
    #[test]
    fn decode_utf8_with_bom() {
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice(b"\"k\"=\"v\";");
        assert_eq!(decode_strings_content(&b).unwrap(), "\"k\"=\"v\";");
    }
    #[test]
    fn decode_utf16le_with_bom() {
        let t = "\"k\" = \"v\";";
        let mut b = vec![0xFF, 0xFE];
        for u in t.encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_strings_content(&b).unwrap(), t);
    }
    #[test]
    fn decode_utf16be_with_bom() {
        let t = "\"k\" = \"v\";";
        let mut b = vec![0xFE, 0xFF];
        for u in t.encode_utf16() {
            b.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(decode_strings_content(&b).unwrap(), t);
    }
    #[test]
    fn decode_utf16le_no_bom_fallback() {
        let t = "\"k\" = \"v\";";
        let mut b = Vec::new();
        for u in t.encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_strings_content(&b).unwrap(), t);
    }
    #[test]
    fn decode_invalid_encoding() {
        assert!(decode_strings_content(&[0xFF, 0xFF, 0xFF]).is_err());
    }

    #[test]
    fn parse_basic_key_value() {
        let e = parse_strings("\"hello\" = \"world\";").unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].key, "hello");
        assert_eq!(e[0].value, "world");
        assert!(e[0].comment.is_none());
    }
    #[test]
    fn parse_block_comment_attached() {
        let e = parse_strings("/* A greeting */\n\"hello\" = \"world\";").unwrap();
        assert_eq!(e[0].comment.as_deref(), Some("A greeting"));
    }
    #[test]
    fn parse_line_comment_attached() {
        let e = parse_strings("// A greeting\n\"hello\" = \"world\";").unwrap();
        assert_eq!(e[0].comment.as_deref(), Some("A greeting"));
    }
    #[test]
    fn parse_mark_comment_not_attached() {
        let e = parse_strings("// MARK: Section\n\"hello\" = \"world\";").unwrap();
        assert!(e[0].comment.is_none());
    }
    #[test]
    fn parse_escape_sequences() {
        let e = parse_strings(r#""key" = "a\"b\\c\nd\te\rf";"#).unwrap();
        assert_eq!(e[0].value, "a\"b\\c\nd\te\rf");
    }
    #[test]
    fn parse_unicode_escape() {
        let e = parse_strings(r#""key" = "\U00E9";"#).unwrap();
        assert_eq!(e[0].value, "é");
    }
    #[test]
    fn parse_unicode_surrogate_pair() {
        let e = parse_strings(r#""key" = "\UD83D\UDE00";"#).unwrap();
        assert_eq!(e[0].value, "\u{1F600}");
    }
    #[test]
    fn parse_empty_value() {
        assert_eq!(parse_strings("\"key\" = \"\";").unwrap()[0].value, "");
    }
    #[test]
    fn parse_multiple_entries_mixed_comments() {
        let e =
            parse_strings("/* First */\n\"a\" = \"1\";\n// Second\n\"b\" = \"2\";\n\"c\" = \"3\";")
                .unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].comment.as_deref(), Some("First"));
        assert_eq!(e[1].comment.as_deref(), Some("Second"));
        assert!(e[2].comment.is_none());
    }
    #[test]
    fn parse_duplicate_keys() {
        let e = parse_strings("\"key\" = \"first\";\n\"key\" = \"second\";").unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].value, "first");
        assert_eq!(e[1].value, "second");
    }
    #[test]
    fn parse_missing_semicolon() {
        assert!(parse_strings("\"key\" = \"value\"").is_err());
    }
    #[test]
    fn parse_empty_input() {
        assert!(parse_strings("").unwrap().is_empty());
    }
    #[test]
    fn parse_unquoted_key() {
        let e = parse_strings("myKey = \"value\";").unwrap();
        assert_eq!(e[0].key, "myKey");
        assert_eq!(e[0].value, "value");
    }
    #[test]
    fn parse_unquoted_key_with_dots() {
        assert_eq!(
            parse_strings("my.key.name = \"value\";").unwrap()[0].key,
            "my.key.name"
        );
    }

    #[test]
    fn extract_locale_valid() {
        assert_eq!(
            extract_locale_from_path(Path::new("/p/en.lproj/L.strings")).unwrap(),
            "en"
        );
    }
    #[test]
    fn extract_locale_invalid() {
        assert!(extract_locale_from_path(Path::new("/p/Resources/L.strings")).is_err());
    }

    #[test]
    fn legacy_files_are_ordered_by_table_then_locale_and_typed() {
        let files = legacy_files(
            [
                "App/es.lproj/Localizable.strings",
                "App/es.lproj/Main.storyboard",
                "App/en.lproj/Localizable.stringsdict",
                "Kit/uk.lproj/InfoPlist.strings",
                "App/en.lproj/README",
            ]
            .map(PathBuf::from)
            .to_vec(),
        );
        let seen: Vec<_> = files
            .iter()
            .map(|file| {
                (
                    file.table_name.as_str(),
                    file.locale.as_str(),
                    matches!(file.file_type, StringsFileType::Stringsdict),
                    file.path.to_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("InfoPlist", "uk", false, "Kit/uk.lproj/InfoPlist.strings"),
                (
                    "Localizable",
                    "en",
                    true,
                    "App/en.lproj/Localizable.stringsdict"
                ),
                (
                    "Localizable",
                    "es",
                    false,
                    "App/es.lproj/Localizable.strings"
                ),
            ]
        );
    }

    #[test]
    fn empty_block_comment_produces_none() {
        let e = parse_strings("/**/\n\"hello\" = \"world\";").unwrap();
        assert_eq!(e.len(), 1);
        assert!(
            e[0].comment.is_none(),
            "empty block comment should not attach as comment"
        );
    }

    #[test]
    fn whitespace_only_block_comment_produces_none() {
        let e = parse_strings("/*   */\n\"hello\" = \"world\";").unwrap();
        assert_eq!(e.len(), 1);
        assert!(
            e[0].comment.is_none(),
            "whitespace-only block comment should not attach as comment"
        );
    }

    #[test]
    fn unknown_escape_drops_the_backslash() {
        let e = parse_strings(r#""key" = "hello\pworld";"#).unwrap();
        assert_eq!(e[0].value, "hellopworld");
    }

    #[test]
    fn escape_error_reports_correct_line() {
        // \U escape without a hex digit on line 3
        let input = "\"a\" = \"ok\";\n\"b\" = \"ok\";\n\"c\" = \"\\UG\";";
        let err = match parse_strings(input) {
            Err(e) => e,
            Ok(_) => panic!("expected error on invalid \\U escape"),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("line 3"),
            "expected error on line 3, got: {msg}"
        );
    }
}

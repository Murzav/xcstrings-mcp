use std::path::PathBuf;

/// Errors returned by xcstrings-mcp library operations.
///
/// Downstream matches must include a wildcard arm so new error variants remain
/// source-compatible:
///
/// ```
/// use xcstrings_mcp::XcStringsError;
///
/// fn category(error: XcStringsError) -> &'static str {
///     match error {
///         XcStringsError::FileNotFound { .. } => "missing",
///         XcStringsError::InvalidFormat(_) => "invalid",
///         _ => "other",
///     }
/// }
/// ```
///
/// An exhaustive downstream match is intentionally rejected:
///
/// ```compile_fail
/// use xcstrings_mcp::XcStringsError;
///
/// fn category(error: XcStringsError) -> &'static str {
///     match error {
///         XcStringsError::FileNotFound { .. }
///         | XcStringsError::InvalidPath { .. }
///         | XcStringsError::NotXcStrings { .. }
///         | XcStringsError::InvalidFormat(_)
///         | XcStringsError::JsonParse(_)
///         | XcStringsError::LocaleNotFound(_)
///         | XcStringsError::LocaleAlreadyExists(_)
///         | XcStringsError::NoActiveFile
///         | XcStringsError::InvalidBatchSize(_)
///         | XcStringsError::FileTooLarge { .. }
///         | XcStringsError::WriteTooLarge { .. }
///         | XcStringsError::FileLocked { .. }
///         | XcStringsError::ReadOnlyFile { .. }
///         | XcStringsError::ConditionalWriteUnsupported { .. }
///         | XcStringsError::ConditionalWriteConflict { .. }
///         | XcStringsError::MergeExpectedFingerprintsRequired
///         | XcStringsError::StaleMergeFingerprint { .. }
///         | XcStringsError::MergeConflicts { .. }
///         | XcStringsError::MergeIntroducedValidation { .. }
///         | XcStringsError::CannotRemoveSourceLocale(_)
///         | XcStringsError::GlossaryError(_)
///         | XcStringsError::StringsParse { .. }
///         | XcStringsError::StringsdictParse(_)
///         | XcStringsError::XliffParse(_)
///         | XcStringsError::XliffFormat(_)
///         | XcStringsError::FileAlreadyExists { .. }
///         | XcStringsError::KeyNotFound(_)
///         | XcStringsError::KeyAlreadyExists(_)
///         | XcStringsError::Io(_)
///         | XcStringsError::Serde(_) => "known",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum XcStringsError {
    #[error("file not found: {path}")]
    FileNotFound { path: PathBuf },

    #[error("invalid path {path}: {reason}")]
    InvalidPath { path: PathBuf, reason: String },

    #[error("not an .xcstrings file: {path}")]
    NotXcStrings { path: PathBuf },

    #[error("invalid format: {0}")]
    InvalidFormat(String),

    #[error("JSON parse error: {0}")]
    JsonParse(String),

    #[error("locale not found: {0}")]
    LocaleNotFound(String),

    #[error("locale already exists: {0}")]
    LocaleAlreadyExists(String),

    #[error("no active file — call parse_xcstrings first")]
    NoActiveFile,

    #[error("invalid batch size: {0}")]
    InvalidBatchSize(String),

    #[error("file too large: {size_mb}MB (max {max_mb}MB)")]
    FileTooLarge { size_mb: u64, max_mb: u64 },

    #[error(
        "nothing was written: {path} would be {size_bytes} bytes, over the {max_bytes} byte limit for reading it back; raise XCSTRINGS_MAX_FILE_SIZE_MB to allow it"
    )]
    WriteTooLarge {
        path: PathBuf,
        size_bytes: u64,
        max_bytes: u64,
    },

    #[error("file is locked by another process (likely Xcode): {path}")]
    FileLocked { path: PathBuf },

    #[error("file is read-only and was not changed: {path}; make it writable and retry")]
    ReadOnlyFile { path: PathBuf },

    #[error("conditional writes are unsupported by this file store: {path}")]
    ConditionalWriteUnsupported { path: PathBuf },

    #[error(
        "conditional write conflict: {path} changed after it was read and was not overwritten; read it again and retry (expected_exists={expected_exists}, actual_exists={actual_exists})"
    )]
    ConditionalWriteConflict {
        path: PathBuf,
        expected_exists: bool,
        actual_exists: bool,
    },

    #[error("apply requires expected_fingerprints from a fresh dry-run")]
    MergeExpectedFingerprintsRequired,

    #[error("stale merge fingerprint: {input}")]
    StaleMergeFingerprint { input: String },

    #[error("merge has {count} unresolved conflict(s)")]
    MergeConflicts { count: usize },

    #[error("merge introduces {count} blocking validation issue(s)")]
    MergeIntroducedValidation { count: usize },

    #[error("cannot remove source locale: {0}")]
    CannotRemoveSourceLocale(String),

    #[error("glossary error: {0}")]
    GlossaryError(String),

    #[error(".strings parse error at line {line}: {message}")]
    StringsParse { line: usize, message: String },

    #[error(".stringsdict parse error: {0}")]
    StringsdictParse(String),

    #[error("XLIFF parse error: {0}")]
    XliffParse(String),

    #[error("XLIFF format error: {0}")]
    XliffFormat(String),

    #[error("file already exists: {path}")]
    FileAlreadyExists { path: PathBuf },

    #[error("key not found: {0}")]
    KeyNotFound(String),

    #[error("key already exists: {0}")]
    KeyAlreadyExists(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Serde(#[from] serde_json::Error),
}

impl From<XcStringsError> for rmcp::model::ErrorData {
    fn from(e: XcStringsError) -> Self {
        rmcp::model::ErrorData::new(rmcp::model::ErrorCode::INTERNAL_ERROR, e.to_string(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_converts_to_mcp_error() {
        let err = XcStringsError::NoActiveFile;
        let mcp_err: rmcp::model::ErrorData = err.into();
        assert!(mcp_err.message.contains("no active file"));
    }

    #[test]
    fn error_display() {
        let err = XcStringsError::FileNotFound {
            path: PathBuf::from("/test.xcstrings"),
        };
        assert!(err.to_string().contains("/test.xcstrings"));

        let err = XcStringsError::FileTooLarge {
            size_mb: 100,
            max_mb: 50,
        };
        assert!(err.to_string().contains("100"));
        assert!(err.to_string().contains("50"));
    }

    #[test]
    fn strings_parse_display_includes_line_and_message() {
        let err = XcStringsError::StringsParse {
            line: 42,
            message: "unexpected token".into(),
        };
        let display = err.to_string();
        assert!(
            display.contains("42"),
            "should contain line number: {display}"
        );
        assert!(
            display.contains("unexpected token"),
            "should contain message: {display}"
        );
    }

    #[test]
    fn key_not_found_display() {
        let err = XcStringsError::KeyNotFound("test_key".into());
        assert!(err.to_string().contains("test_key"));
    }

    #[test]
    fn key_already_exists_display() {
        let err = XcStringsError::KeyAlreadyExists("test_key".into());
        assert!(err.to_string().contains("test_key"));
    }

    #[test]
    fn stringsdict_parse_display_includes_message() {
        let err = XcStringsError::StringsdictParse("missing required key".into());
        let display = err.to_string();
        assert!(
            display.contains("missing required key"),
            "should contain message: {display}"
        );
    }
}

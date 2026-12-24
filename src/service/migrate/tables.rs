//! Which `.strings` table a migration reads: one catalog holds one table.

use std::collections::BTreeSet;

use crate::error::XcStringsError;
use crate::service::strings_parser::DiscoveredStringsFile;

/// How the input files were chosen, which decides what several tables mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSelection {
    /// Found by scanning a directory: several tables are refused.
    Scanned,
    /// Listed one by one: combining tables is the caller's choice.
    Explicit,
}

#[derive(Debug)]
pub struct SelectedTables {
    pub files: Vec<DiscoveredStringsFile>,
    pub warning: Option<String>,
}

/// Keep the files of `table`, or all of them when they share one table.
pub fn select_tables(
    mut files: Vec<DiscoveredStringsFile>,
    table: Option<&str>,
    selection: FileSelection,
) -> Result<SelectedTables, XcStringsError> {
    let names: BTreeSet<&str> = files.iter().map(|file| file.table_name.as_str()).collect();
    let count = names.len();
    let listed = names.into_iter().collect::<Vec<_>>().join(", ");

    if let Some(table) = table {
        files.retain(|file| file.table_name == table);
        if files.is_empty() {
            return Err(XcStringsError::InvalidFormat(format!(
                "table '{table}' not found (available: {listed})"
            )));
        }
        return Ok(SelectedTables {
            files,
            warning: None,
        });
    }

    let warning = match selection {
        _ if count <= 1 => None,
        FileSelection::Scanned => {
            return Err(XcStringsError::InvalidFormat(format!(
                "directory holds {count} tables ({listed}), but a catalog holds one: run once per \
                 table with `table` (CLI: --table) and its own output file"
            )));
        }
        FileSelection::Explicit => Some(format!(
            "files from {count} tables combined into one catalog: {listed}"
        )),
    };
    Ok(SelectedTables { files, warning })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::service::strings_parser::StringsFileType;

    fn file(locale: &str, table: &str) -> DiscoveredStringsFile {
        DiscoveredStringsFile {
            path: PathBuf::from(format!("/app/{locale}.lproj/{table}.strings")),
            locale: locale.to_owned(),
            table_name: table.to_owned(),
            file_type: StringsFileType::Strings,
        }
    }

    fn paths(selected: &SelectedTables) -> Vec<&str> {
        selected
            .files
            .iter()
            .map(|file| file.path.to_str().unwrap())
            .collect()
    }

    #[test]
    fn requested_table_keeps_every_locale_of_that_table_only() {
        let files = vec![
            file("en", "InfoPlist"),
            file("de", "Localizable"),
            file("en", "Localizable"),
        ];

        let selected = select_tables(files, Some("Localizable"), FileSelection::Scanned).unwrap();

        assert_eq!(
            paths(&selected),
            [
                "/app/de.lproj/Localizable.strings",
                "/app/en.lproj/Localizable.strings"
            ]
        );
        assert_eq!(selected.warning, None);
    }

    #[test]
    fn table_names_are_case_sensitive() {
        let error = select_tables(
            vec![file("en", "Localizable")],
            Some("localizable"),
            FileSelection::Explicit,
        )
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "invalid format: table 'localizable' not found (available: Localizable)"
        );
    }

    #[test]
    fn scanned_directory_with_two_tables_names_each_once_in_the_refusal() {
        let files = vec![
            file("en", "Main"),
            file("de", "Localizable"),
            file("en", "Localizable"),
        ];

        let error = select_tables(files, None, FileSelection::Scanned).unwrap_err();

        assert_eq!(
            error.to_string(),
            "invalid format: directory holds 2 tables (Localizable, Main), but a catalog holds \
             one: run once per table with `table` (CLI: --table) and its own output file"
        );
    }

    #[test]
    fn one_table_in_several_locales_needs_no_choice() {
        let files = vec![file("en", "Localizable"), file("de", "Localizable")];

        let selected = select_tables(files, None, FileSelection::Scanned).unwrap();

        assert_eq!(selected.files.len(), 2);
        assert_eq!(selected.warning, None);
    }
}

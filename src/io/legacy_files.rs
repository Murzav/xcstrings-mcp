//! Finds the files inside `.lproj` directories of a project tree.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::XcStringsError;

/// Deep nesting is not expected in iOS projects.
const MAX_DEPTH: usize = 20;

/// List the files directly inside every `.lproj` directory below `root`, except
/// `Base.lproj`. Symlinked directories are followed, but each real directory is
/// scanned once: a link to a parent would otherwise multiply the tree per level.
///
/// The walk is breadth-first so that the shortest path to a directory wins.
/// `.lproj` directories are exempt from the check, because `pt-BR.lproj` linked
/// to `pt.lproj` is a locale of its own and nothing below them is scanned.
pub(super) fn lproj_files(root: &Path) -> Result<Vec<PathBuf>, XcStringsError> {
    let mut files = Vec::new();
    let mut scanned = HashSet::new();
    let mut queue = VecDeque::from([(root.to_path_buf(), 0)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if !scanned.insert(fs::canonicalize(&dir)?) {
            continue;
        }
        for path in sorted_entries(&dir)? {
            if !path.is_dir() {
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name == "Base.lproj" {
                continue;
            }
            if name.ends_with(".lproj") {
                files.extend(sorted_entries(&path)?.into_iter().filter(|p| p.is_file()));
            } else if depth < MAX_DEPTH {
                queue.push_back((path, depth + 1));
            }
        }
    }
    Ok(files)
}

fn sorted_entries(dir: &Path) -> Result<Vec<PathBuf>, XcStringsError> {
    let mut paths = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn relative(root: &Path) -> Vec<String> {
        lproj_files(root)
            .unwrap()
            .iter()
            .map(|path| {
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    fn add(root: &Path, file: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    #[test]
    fn links_to_parents_end_the_walk_instead_of_multiplying_it() {
        let tmp = tempfile::tempdir().unwrap();
        // Three links per level: without the check, 3^20 directories to read.
        for dir in ["a", "b", "c"] {
            add(tmp.path(), &format!("{dir}/en.lproj/{dir}.strings"));
            symlink(tmp.path(), tmp.path().join(dir).join("up")).unwrap();
        }

        assert_eq!(
            relative(tmp.path()),
            [
                "a/en.lproj/a.strings",
                "b/en.lproj/b.strings",
                "c/en.lproj/c.strings"
            ]
        );
    }

    #[test]
    fn linked_directory_outside_the_tree_is_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tempfile::tempdir().unwrap();
        add(shared.path(), "Resources/en.lproj/Shared.strings");
        symlink(shared.path(), tmp.path().join("Shared")).unwrap();

        assert_eq!(
            relative(tmp.path()),
            ["Shared/Resources/en.lproj/Shared.strings"]
        );
    }

    #[test]
    fn directory_reachable_twice_is_reported_by_its_shortest_path() {
        let tmp = tempfile::tempdir().unwrap();
        add(tmp.path(), "z/en.lproj/L.strings");
        fs::create_dir_all(tmp.path().join("a/b")).unwrap();
        symlink(tmp.path().join("z"), tmp.path().join("a/b/link")).unwrap();

        assert_eq!(relative(tmp.path()), ["z/en.lproj/L.strings"]);
    }

    #[test]
    fn linked_lproj_is_a_locale_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        add(tmp.path(), "pt.lproj/L.strings");
        symlink(tmp.path().join("pt.lproj"), tmp.path().join("pt-BR.lproj")).unwrap();

        assert_eq!(
            relative(tmp.path()),
            ["pt-BR.lproj/L.strings", "pt.lproj/L.strings"]
        );
    }

    #[test]
    fn dangling_link_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        add(tmp.path(), "en.lproj/L.strings");
        symlink(tmp.path().join("gone"), tmp.path().join("dangling")).unwrap();

        assert_eq!(relative(tmp.path()), ["en.lproj/L.strings"]);
    }

    #[test]
    fn lproj_is_found_up_to_twenty_directories_deep() {
        for (levels, expected) in [(19, 1), (20, 1), (21, 0)] {
            let tmp = tempfile::tempdir().unwrap();
            add(
                tmp.path(),
                &format!("{}en.lproj/L.strings", "d/".repeat(levels)),
            );
            assert_eq!(relative(tmp.path()).len(), expected, "{levels} levels");
        }
    }

    #[test]
    fn only_files_directly_inside_localized_lproj_directories_are_listed() {
        let tmp = tempfile::tempdir().unwrap();
        for file in [
            "Base.lproj/Main.strings",
            "Loose.strings",
            "Resources/en.lproj/L.stringsdict",
            "Resources/en.lproj/nested/Deep.strings",
        ] {
            add(tmp.path(), file);
        }

        assert_eq!(relative(tmp.path()), ["Resources/en.lproj/L.stringsdict"]);
    }

    #[test]
    fn missing_root_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let error = lproj_files(&tmp.path().join("gone")).unwrap_err();
        assert!(matches!(error, XcStringsError::Io(_)), "{error}");
    }
}

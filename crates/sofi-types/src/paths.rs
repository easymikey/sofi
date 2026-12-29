//! Paths compared by one rule everywhere: lexically normal, and case-folded
//! for overlaps, whatever the file system.
use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

/// `path` without its `.` components and with each `..` resolved against the
/// component before it; a `..` that has none stays.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::paths::normal;
///
/// assert_eq!(normal(Path::new("./out/../src/./ui.rs")), Path::new("src/ui.rs"));
/// assert_eq!(normal(Path::new("../up.rs")), Path::new("../up.rs"));
/// ```
#[must_use]
pub fn normal(path: &Path) -> PathBuf {
    // A parent cancels the nearest normal component to its left. Flush
    // excess parents before a root or drive prefix, or at the relative start.
    let reversed: Vec<_> = path
        .components()
        .rev()
        .map(Some)
        .chain([None])
        .scan(0_usize, |pending, part| Some(cancel_parent(pending, part)))
        .flat_map(|(part, parents)| core::iter::repeat_n(Component::ParentDir, parents).chain(part))
        .collect();
    // Appending to a verbatim Windows path re-normalizes the entire buffer.
    // Build the suffix separately so the prefix is joined only once.
    if let Some((Component::Prefix(prefix), tail @ [_, ..])) = reversed.split_last() {
        return Path::new(prefix.as_os_str()).join(tail.iter().rev().collect::<PathBuf>());
    }
    reversed.into_iter().rev().collect()
}

fn cancel_parent<'a>(
    pending: &mut usize,
    part: Option<Component<'a>>,
) -> (Option<Component<'a>>, usize) {
    match part {
        Some(Component::ParentDir) => {
            *pending = pending.saturating_add(1);
            (None, 0)
        }
        Some(Component::Normal(_)) if *pending > 0 => {
            *pending -= 1;
            (None, 0)
        }
        Some(Component::Normal(_)) => (part, 0),
        Some(Component::CurDir) => (None, 0),
        Some(Component::RootDir | Component::Prefix(_)) | None => (part, core::mem::take(pending)),
    }
}

/// Whether `path` is the `root` or inside it, comparing normal forms without regard
/// to case.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::paths::inside;
///
/// assert!(inside(Path::new("./src/Kit/a.rs"), Path::new("src/kit")));
/// assert!(!inside(Path::new("src"), Path::new("src/kit")));
/// ```
#[must_use]
pub fn inside(path: &Path, root: &Path) -> bool {
    case_folded(path).starts_with(case_folded(root))
}

/// Whether one of `a` and `b` is the other or inside it, as [`inside`] says.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::paths::overlap;
///
/// assert!(overlap(Path::new("out/../src/ui.rs"), Path::new("./src/UI.rs")));
/// assert!(!overlap(Path::new("src/a.rs"), Path::new("src/b.rs")));
/// ```
#[must_use]
pub fn overlap(a: &Path, b: &Path) -> bool {
    inside(a, b) || inside(b, a)
}

/// Returns the normalized comparison key used by [`inside`] and [`overlap`].
///
/// UTF-8 components are lowercased; other components keep their original bytes.
/// Keep the original path for file access.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use sofi_types::paths::case_folded;
///
/// let root = case_folded(Path::new("dist/Icons"));
/// assert!(case_folded(Path::new("src/../DIST/icons/a.svg")).starts_with(&root));
/// assert!(!case_folded(Path::new("dist/icons-old/a.svg")).starts_with(&root));
/// ```
#[must_use]
pub fn case_folded(path: &Path) -> PathBuf {
    normal(path)
        .components()
        .map(|part| {
            let name = part.as_os_str();
            name.to_str()
                .map(|text| OsString::from(text.to_lowercase()))
                .unwrap_or_else(|| name.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    #[cfg(unix)]
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    use rstest::rstest;

    use crate::paths::{normal, overlap};

    #[rstest]
    #[case::plain("a/b", "a/b")]
    #[case::leading_dot("./a/b", "a/b")]
    #[case::inner_dot("a/./b", "a/b")]
    #[case::parent("out/../a", "a")]
    #[case::leading_parent("../a", "../a")]
    #[case::unmatched_parents("../../a", "../../a")]
    #[case::parent_of_parent("a/../../b", "../b")]
    #[case::only_dot(".", "")]
    #[case::root_with_excess_parents("/a/../../../b", "/../../b")]
    #[case::nested_cancellations("a/b/c/../../d/../e", "a/e")]
    #[case::absolute("/a/./b", "/a/b")]
    fn normalizes_lexical_path_components(#[case] path: &str, #[case] want: &str) {
        assert_eq!(normal(Path::new(path)), Path::new(want));
    }

    #[cfg(windows)]
    #[rstest]
    #[case::drive_relative(r"C:..\..\a", r"C:..\..\a")]
    #[case::drive_only(r"C:dir\..", "C:")]
    #[case::verbatim(r"\\?\C:\a\..\..\b", r"\\?\C:\b")]
    #[case::drive_root(r"C:\a\..\..\b", r"C:\..\b")]
    #[case::unc(r"\\host\share\a\..\b", r"\\host\share\b")]
    fn preserves_windows_path_prefixes(#[case] path: &str, #[case] want: &str) {
        assert_eq!(normal(Path::new(path)), Path::new(want));
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_path_components() {
        let name = Path::new(OsStr::from_bytes(b"dir-\xff"));

        assert_eq!(normal(&name.join("out/../src")), name.join("src"));
    }

    #[rstest]
    #[case::plain("a/b")]
    #[case::leading_dot("./a/b")]
    #[case::inner_dot("a/./b")]
    #[case::parent("out/../a")]
    #[case::leading_parent("../../a")]
    #[case::parent_of_parent("a/../../b")]
    #[case::root("/a/../b")]
    #[case::root_parent("/../a")]
    #[case::only_dot(".")]
    #[case::empty("")]
    fn normalizes_paths_idempotently(#[case] path: &str) {
        let once = normal(Path::new(path));

        assert_eq!(normal(&once), once);
    }

    #[rstest]
    #[case::deep(1_000)]
    #[case::very_deep(16_000)]
    fn normalizes_deep_paths_with_parents(#[case] depth: usize) {
        let deep: PathBuf = (0..depth).flat_map(|_| ["a", "b", ".."]).collect();
        let expected: PathBuf = core::iter::repeat_n("a", depth).collect();
        let parents: PathBuf = core::iter::repeat_n("..", depth).collect();

        let normalized = normal(&deep);

        assert_eq!(normalized, expected);
        assert_eq!(normal(&normalized), normalized);
        assert_eq!(normal(&deep.join(parents).join("../end")), Path::new("../end"));
    }

    #[rstest]
    #[case::same("src/ui.rs", "src/ui.rs", true)]
    #[case::dot("./src/ui.rs", "src/ui.rs", true)]
    #[case::parent("out/../src/ui.rs", "src/ui.rs", true)]
    #[case::case("src/UI.rs", "src/ui.rs", true)]
    #[case::inside("src/kit/a.rs", "src/KIT", true)]
    #[case::apart("src/a.rs", "src/b.rs", false)]
    #[case::prefix_of_name("src/kit", "src/kitten", false)]
    fn detects_case_folded_path_overlaps(#[case] a: &str, #[case] b: &str, #[case] want: bool) {
        assert_eq!(overlap(Path::new(a), Path::new(b)), want);
    }
}

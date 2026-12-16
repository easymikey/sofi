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
    path.components().fold(Vec::new(), step).into_iter().collect()
}

#[expect(
    clippy::disallowed_methods,
    reason = "linear in-place component stack avoids quadratic Vec rebuilds"
)]
fn step<'a>(mut kept: Vec<Component<'a>>, part: Component<'a>) -> Vec<Component<'a>> {
    match part {
        Component::CurDir => {}
        Component::ParentDir if matches!(kept.last(), Some(Component::Normal(_))) => {
            kept.pop();
        }
        Component::ParentDir | Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
            kept.push(part);
        }
    }
    kept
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
    folded(path).starts_with(folded(root))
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

/// The normal form of `path`, each component lower-cased; a component that is
/// not UTF-8 stays as it is.
fn folded(path: &Path) -> PathBuf {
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
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::plain("a/b", "a/b")]
    #[case::leading_dot("./a/b", "a/b")]
    #[case::inner_dot("a/./b", "a/b")]
    #[case::parent("out/../a", "a")]
    #[case::leading_parent("../a", "../a")]
    #[case::unmatched_parents("../../a", "../../a")]
    #[case::parent_of_parent("a/../../b", "../b")]
    #[case::only_dot(".", "")]
    #[case::absolute("/a/./b", "/a/b")]
    fn normal_forms(#[case] path: &str, #[case] want: &str) {
        assert_eq!(normal(Path::new(path)), Path::new(want));
    }

    #[cfg(windows)]
    #[test]
    fn normal_preserves_drive_relative_parents() {
        let path = Path::new(r"C:..\..\a");
        assert_eq!(normal(path), path);
    }

    #[cfg(unix)]
    #[test]
    fn normal_preserves_non_utf8_components() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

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
    fn normal_is_idempotent(#[case] path: &str) {
        let once = normal(Path::new(path));
        assert_eq!(normal(&once), once);
    }

    #[test]
    #[expect(clippy::disallowed_types, reason = "test checks linear time complexity")]
    fn normal_scales_linearly_on_deep_paths() {
        let deep: PathBuf = (0..1_000).flat_map(|_| ["a", "b", ".."]).collect();
        let expected: PathBuf = core::iter::repeat_n("a", 1_000).collect();

        let started = std::time::Instant::now();
        let normalized = normal(&deep);
        let elapsed = started.elapsed();

        assert_eq!(normalized, expected);
        assert_eq!(normal(&normalized), normalized);
        assert!(elapsed < core::time::Duration::from_secs(2), "took {elapsed:?}");
    }

    #[rstest]
    #[case::same("src/ui.rs", "src/ui.rs", true)]
    #[case::dot("./src/ui.rs", "src/ui.rs", true)]
    #[case::parent("out/../src/ui.rs", "src/ui.rs", true)]
    #[case::case("src/UI.rs", "src/ui.rs", true)]
    #[case::inside("src/kit/a.rs", "src/KIT", true)]
    #[case::apart("src/a.rs", "src/b.rs", false)]
    #[case::prefix_of_name("src/kit", "src/kitten", false)]
    fn overlaps(#[case] a: &str, #[case] b: &str, #[case] want: bool) {
        assert_eq!(overlap(Path::new(a), Path::new(b)), want);
    }
}

//! Paths compared by one rule everywhere: lexically normal, and case-folded
//! for overlaps, whatever the file system.
use std::{
    ffi::OsString,
    iter::once,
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

fn step<'a>(kept: Vec<Component<'a>>, part: Component<'a>) -> Vec<Component<'a>> {
    match (part, kept.split_last()) {
        (Component::CurDir, _) => kept,
        (Component::ParentDir, Some((Component::Normal(_), rest))) => rest.to_vec(),
        (part, _) => kept.into_iter().chain(once(part)).collect(),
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
    #[case::parent_of_parent("a/../../b", "../b")]
    #[case::only_dot(".", "")]
    #[case::absolute("/a/./b", "/a/b")]
    fn normal_forms(#[case] path: &str, #[case] want: &str) {
        assert_eq!(normal(Path::new(path)), Path::new(want));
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

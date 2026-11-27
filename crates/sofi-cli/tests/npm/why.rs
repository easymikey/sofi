use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::{ICONS, KIT, MiniRegistry, stderr, stdout};

/// `sofi why <args>` in `dir` with an empty home.
fn why(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("why")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::text(&["lit"], "@acme/ui-kit > lit\n")]
    #[case::json(
        &["lit", "--format", "json"],
        "{\"kind\":\"chain\",\"package\":\"lit\",\"chain\":[\"@acme/ui-kit\",\"lit\"]}\n"
    )]
    fn a_package_of_the_tree_is_explained_by_the_chain_from_its_entry(
        #[case] args: &[&str],
        #[case] expected: &str,
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[KIT], None).unwrap();

        let explained = why(added.project.path(), args).unwrap();

        assert!(added.status.success(), "{}", stderr(&added));
        assert!(explained.status.success(), "{}", stderr(&explained));
        assert_eq!(stdout(&explained), expected);
    }

    #[test]
    fn a_package_nothing_needs_fails_naming_the_entries() {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[ICONS, KIT], None).unwrap();

        let asked = why(added.project.path(), &["nope"]).unwrap();

        let text = stderr(&asked);
        assert_eq!(asked.status.code(), Some(2), "{text}");
        assert!(text.contains("needs nope"), "{text}");
        assert!(text.contains(ICONS) && text.contains(KIT), "{text}");
    }
}

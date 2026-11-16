//! `sofi why` on the built binary against a local registry: the chain from an
//! entry to a package, and what it says of a package nothing needs.

use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::{ICONS, KIT, MiniRegistry};

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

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
    use super::*;

    #[test]
    fn a_package_of_the_tree_is_explained_by_the_chain_from_its_entry() {
        // given the kit added, which asks for lit
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[KIT], None).unwrap();
        let dir = added.project.path();

        // when asked why lit is there, in text and as JSON
        let text = why(dir, &["lit"]).unwrap();
        let json = why(dir, &["lit", "--format", "json"]).unwrap();

        // then the chain starts at the kit
        assert!(added.status.success(), "{}", stderr(&added));
        assert!(text.status.success(), "{}", stderr(&text));
        assert_eq!(stdout(&text), "@acme/ui-kit > lit\n");
        assert_eq!(stdout(&json), "{\"package\":\"lit\",\"chain\":[\"@acme/ui-kit\",\"lit\"]}\n");
    }

    #[test]
    fn a_package_nothing_needs_fails_naming_the_entries() {
        // given the icons and the kit added
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[ICONS, KIT], None).unwrap();
        let dir = added.project.path();

        // when asked why a package that is not in the tree is there
        let asked = why(dir, &["nope"]).unwrap();

        // then it fails with the entries named
        let text = stderr(&asked);
        assert_eq!(asked.status.code(), Some(2), "{text}");
        assert!(text.contains("needs nope"), "{text}");
        assert!(text.contains(ICONS) && text.contains(KIT), "{text}");
    }
}

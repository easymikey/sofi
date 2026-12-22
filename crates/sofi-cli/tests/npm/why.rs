use std::{
    io,
    path::Path,
    process::{Command, Output},
};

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
    use std::{io, path::Path};

    use rstest::rstest;

    use crate::{
        npm::why::why,
        support::{ICONS, KIT, MiniRegistry, stderr, stdout},
    };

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

    fn path_library(dir: &Path, dependency: &str, version: &str) -> io::Result<()> {
        std::fs::create_dir(dir)?;
        let manifest = serde_json::json!({"dependencies": { (dependency): version }});
        std::fs::write(dir.join("package.json"), manifest.to_string())
    }

    #[test]
    fn path_libraries_keep_their_own_chains_in_config_order() {
        let registry = MiniRegistry::start(None).unwrap();
        let project = tempfile::tempdir().unwrap();
        let dir = project.path();
        std::fs::write(dir.join(".npmrc"), format!("registry={}\n", registry.url)).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\nz-ui = { path = 'first' }\nlit = '^3'\na-ui = { path = 'second' }\n",
        )
        .unwrap();
        path_library(&dir.join("first"), "lit", "^3").unwrap();
        path_library(&dir.join("second"), KIT, "^1").unwrap();

        let explained = why(dir, &["lit"]).unwrap();
        assert!(explained.status.success(), "{}", stderr(&explained));
        assert_eq!(stdout(&explained), "lit\nz-ui > lit\na-ui > @acme/ui-kit > lit\n");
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

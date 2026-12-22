use std::{
    io,
    path::Path,
    process::{Command, Output},
};

/// `sofi pins <args>` in `dir` with an empty home.
fn pins(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("pins")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::{
        npm::pins::pins,
        support::{ICONS, KIT, MiniRegistry, stderr, stdout},
    };

    #[rstest]
    #[case::text(&[], "@acme/icons 1.2.0\n@acme/ui-kit 1.1.0\nlit 3.3.1\n")]
    #[case::json(
        &["--format", "json"],
        concat!(
            r#"{"kind":"pin","name":"@acme/icons","version":"1.2.0"}"#,
            "\n",
            r#"{"kind":"pin","name":"@acme/ui-kit","version":"1.1.0"}"#,
            "\n",
            r#"{"kind":"pin","name":"lit","version":"3.3.1"}"#,
            "\n",
        )
    )]
    fn pins_lists_each_pin_by_name_and_writes_nothing(
        #[case] args: &[&str],
        #[case] expected: &str,
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[ICONS, KIT], None).unwrap();
        let dir = added.project.path();
        let before = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        std::fs::write(dir.join(".npmrc"), "registry=http://127.0.0.1:9/\n").unwrap();

        let listed = pins(dir, args).unwrap();

        assert!(added.status.success(), "{}", stderr(&added));
        assert!(listed.status.success(), "{}", stderr(&listed));
        assert_eq!(stdout(&listed), expected);
        assert_eq!(std::fs::read_to_string(dir.join("sofi.toml")).unwrap(), before);
    }

    #[test]
    fn pins_reads_the_metadata_of_a_cargo_toml() {
        // given a Cargo.toml that holds the config and no sofi.toml
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"app\"\n\n[package.metadata.sofi.pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-bAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n",
        )
        .unwrap();

        // when the pins are listed
        let run = pins(dir.path(), &[]).unwrap();

        // then the pin of the metadata is the line
        assert!(run.status.success(), "{}", stderr(&run));
        assert_eq!(stdout(&run), "lit 3.3.1\n");
    }

    #[test]
    fn pins_with_the_config_in_both_files_fails_naming_both() {
        // given a sofi.toml and a Cargo.toml with the table
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sofi.toml"), "[dependencies]\n").unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package.metadata.sofi.dependencies]\n")
            .unwrap();

        // when the pins are listed
        let run = pins(dir.path(), &[]).unwrap();

        // then it fails naming the two files
        let text = stderr(&run);
        assert_eq!(run.status.code(), Some(2), "{text}");
        assert!(text.contains("the config is in both sofi.toml and Cargo.toml"), "{text}");
    }

    #[test]
    fn pins_without_a_config_fails() {
        let dir = tempfile::tempdir().unwrap();

        let run = pins(dir.path(), &[]).unwrap();

        let text = stderr(&run);
        assert_eq!(run.status.code(), Some(2), "{text}");
        assert!(text.contains("sofi.toml does not exist"), "{text}");
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, process::Command};

    use crate::support::{stderr, stdout};

    fn sofi(args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_sofi")).args(args).output().unwrap()
    }

    fn write(path: &Path, text: &str) -> String {
        std::fs::write(path, text).unwrap();
        text.to_owned()
    }

    fn matches_file(path: &Path, expected: &str) {
        let found = std::env::var_os("SOFI_BLESS")
            .map(|_| write(path, expected))
            .unwrap_or_else(|| std::fs::read_to_string(path).unwrap());
        assert!(
            found == expected,
            "{} is stale: run `just cli-docs` to generate it from the clap definitions",
            path.display()
        );
    }

    #[test]
    fn the_cli_reference_is_generated_from_clap() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli.md");
        matches_file(&path, &sofi_core::cli::reference());
    }

    #[rstest::rstest]
    #[case::flag_without_a_value("- `-q, --quiet`: ")]
    #[case::flag_with_a_value("- `-o, --output <OUTPUT>`: ")]
    fn the_cli_reference_names_a_value_only_where_there_is_one(#[case] item: &str) {
        assert!(sofi_core::cli::reference().contains(item));
    }

    #[rstest::rstest]
    #[case::bash("bash", "_sofi")]
    #[case::zsh("zsh", "#compdef sofi")]
    #[case::fish("fish", "complete -c sofi")]
    #[case::elvish("elvish", "edit:completion")]
    #[case::powershell("powershell", "Register-ArgumentCompleter")]
    fn completions_print_a_script_per_shell(#[case] shell: &str, #[case] marker: &str) {
        let output = sofi(&["completions", shell]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert!(stdout(&output).contains(marker), "{}", stdout(&output));
    }

    #[rstest::rstest]
    #[case::top(&["man"], ".TH sofi 1")]
    #[case::generate_page(&["man", "gen"], ".TH sofi-gen 1")]
    #[case::generate_alias(&["man", "generate"], ".TH sofi-gen 1")]
    fn man_prints_roff(#[case] args: &[&str], #[case] title: &str) {
        let output = sofi(args);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert!(stdout(&output).contains(title), "{}", stdout(&output));
    }

    #[test]
    fn man_dir_writes_a_page_per_visible_command() {
        use clap::CommandFactory as _;
        let top = sofi_core::Cli::command();
        let expected: std::collections::BTreeSet<String> =
            ["sofi.1", "sofi-registry-add.1", "sofi-registry-default.1", "sofi-registry-set.1"]
                .into_iter()
                .map(str::to_owned)
                .chain(
                    top.get_subcommands()
                        .filter(|command| !command.is_hide_set())
                        .map(|command| format!("sofi-{}.1", command.get_name())),
                )
                .collect();
        let dir = tempfile::tempdir().unwrap();
        let output = sofi(&["man", "--dir", dir.path().to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let written: std::collections::BTreeSet<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(written, expected);
    }

    #[test]
    fn man_dir_conflicts_with_a_command() {
        let output = sofi(&["man", "gen", "--dir", "somewhere"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("cannot be used with"), "{}", stderr(&output));
    }

    #[test]
    fn man_of_an_unknown_command_is_an_error() {
        let output = sofi(&["man", "nope"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("no command `nope`"), "{}", stderr(&output));
    }
}

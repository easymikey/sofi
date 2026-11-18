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
            .map_or_else(|| std::fs::read_to_string(path).unwrap(), |_| write(path, expected));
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
    fn man_of_an_unknown_command_is_an_error() {
        let output = sofi(&["man", "nope"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("no command `nope`"), "{}", stderr(&output));
    }
}

#![cfg(test)]
use std::{collections::BTreeSet, fmt::Write as _, path::Path};

use sofi_core::diagnostics::{Entry, entries, lookup};

fn matches_file(path: &Path, expected: &str) {
    if std::env::var_os("SOFI_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, expected).unwrap();
    }
    let found = std::fs::read_to_string(path).unwrap_or_else(|error| {
        panic!("{}: {error}; run `just cli-docs` to regenerate it", path.display())
    });
    assert!(found == expected, "{} is stale: run `just cli-docs` to regenerate it", path.display());
}

fn prose(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn diagnostic_index() -> String {
    let mut rows = String::new();
    for entry in entries() {
        let code = entry.code;
        let title = prose(entry.title).replace('|', r"\|");
        writeln!(rows, "| [{code}]({code}.md) | {title} |").unwrap();
    }
    format!("# Diagnostic codes

Select a code to see why sofi reported it and how to fix it. For an offline explanation, run `sofi explain CODE` (for example, `sofi explain SOFI0001`). Run `sofi explain --list` to see all codes in your installed version.

For process exit codes and JSON records, see [Exit codes and JSON output](../reference/errors.md).

| Code | Diagnostic |
| --- | --- |
{rows}")
}

fn diagnostic_page(entry: &Entry) -> String {
    let mut links = String::new();
    for code in entry.related {
        let title = prose(lookup(code).unwrap().title);
        writeln!(links, "- [{code}]({code}.md): {title}").unwrap();
    }
    format!(
        "# {code}: {title}

## Why this happens

{explanation}

## How to fix it

{help}

### Incorrect

```text
{incorrect}
```

### Correct

```text
{correct}
```

## Related diagnostics

{links}- [All diagnostic codes](index.md)

To read this explanation offline, run `sofi explain {code}`.
",
        code = entry.code,
        title = prose(entry.title),
        explanation = prose(entry.explanation),
        help = prose(entry.help),
        incorrect = entry.incorrect,
        correct = entry.correct
    )
}

fn matches_diagnostic_pages(dir: &Path) {
    matches_file(&dir.join("index.md"), &diagnostic_index());
    for entry in entries() {
        matches_file(&dir.join(format!("{}.md", entry.code)), &diagnostic_page(entry));
    }
    let expected: BTreeSet<_> = entries()
        .map(|entry| format!("{}.md", entry.code))
        .chain([String::from("index.md")])
        .collect();
    assert_eq!(file_names(dir), expected, "remove obsolete pages from {}", dir.display());
}

fn example_commands(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| line.starts_with("sofi "))
        .map(|line| line.split_once("  #").map(|(command, _)| command).unwrap_or(line))
}

fn check_related_links(entry: &Entry, page: &str) {
    for related in entry.related {
        assert!(
            page.contains(&format!("[{related}]({related}.md)")),
            "{}: missing link to {related}",
            entry.code
        );
    }
}

fn check_diagnostic_links_and_examples(dir: &Path) {
    let index = std::fs::read_to_string(dir.join("index.md")).unwrap();
    for entry in entries() {
        let code = entry.code;
        let page = std::fs::read_to_string(dir.join(format!("{code}.md"))).unwrap();
        assert!(index.contains(&format!("[{code}]({code}.md)")), "index: missing {code}");
        assert!(page.starts_with(&format!("# {code}:")), "{code}: wrong heading");
        assert!(page.contains(&format!("`sofi explain {code}`")), "{code}: wrong command");
        check_related_links(entry, &page);

        let expected = example_commands(entry.incorrect).chain(example_commands(entry.correct));
        let examples = page.split("```").skip(1).step_by(2).flat_map(example_commands);
        assert_eq!(examples.collect::<Vec<_>>(), expected.collect::<Vec<_>>(), "{code}");
    }
}

fn file_names(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, path::Path, process::Command};

    use crate::{
        cli_docs::{
            check_diagnostic_links_and_examples, file_names, matches_diagnostic_pages, matches_file,
        },
        support::{stderr, stdout},
    };

    fn sofi(args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_sofi")).args(args).output().unwrap()
    }

    #[test]
    fn the_cli_reference_covers_exactly_the_registered_diagnostics() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/diagnostics");
        matches_diagnostic_pages(&dir);
        check_diagnostic_links_and_examples(&dir);
    }

    #[test]
    fn the_cli_reference_is_generated_from_clap() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli.md");
        let reference = sofi_cli::cli::reference();
        matches_file(&path, &reference);
        assert!(reference.contains("/docs/reference/cli.md"));
        assert!(reference.contains("/docs/reference/errors.md#json-output"));
        let errors = std::fs::read_to_string(path.with_file_name("errors.md")).unwrap();
        assert!(errors.lines().any(|line| line == "## JSON output"));
        assert!(errors.contains("(../diagnostics/index.md)"));
    }

    #[rstest::rstest]
    #[case::flag_without_a_value("- `-q, --quiet`: ")]
    #[case::flag_with_a_value("- `-o, --output <OUTPUT>`: ")]
    fn the_cli_reference_names_a_value_only_where_there_is_one(#[case] item: &str) {
        assert!(sofi_cli::cli::reference().contains(item));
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
        let top = sofi_cli::cli::binary_command();
        let expected: BTreeSet<String> =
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
        assert_eq!(file_names(dir.path()), expected);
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

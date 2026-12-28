//! CLI reference generated from clap definitions.

use std::collections::BTreeMap;

use clap::{Arg, Command};

use crate::cli::parse::binary_command;

/// The markdown of `docs/reference/cli.md`: one section per command, with its
/// description, usage, arguments, options and examples, all read from the clap
/// definitions of [`crate::cli::binary_command`]. It prints nothing and reads nothing.
///
/// # Examples
///
/// ```
/// let page = sofi_cli::cli::reference();
/// assert!(page.contains("## `sofi gen`"));
/// assert!(page.contains("$ sofi gen --manifest custom-elements.json -o src/elements.rs"));
/// ```
#[must_use]
pub fn reference() -> String {
    let mut top = binary_command(); // mut: `build` takes `&mut self`
    top.build();
    format!(
        "{}\n",
        [INTRO.to_owned()].into_iter().chain(sections(&top)).collect::<Vec<_>>().join("\n\n")
    )
}

const INTRO: &str = "\
# CLI

This page is generated from the clap definitions of `sofi`; `just cli-docs` writes it again and `sofi <command> --help` shows the same text. See [sofi.toml](sofi-toml.md) for `[dependencies]` keys, [exit codes and JSON output](errors.md) for command results, and [diagnostic codes](../diagnostics/index.md) for troubleshooting.";

/// The subcommands of `command` in the order `--help` lists them, without `help`.
fn ordered(command: &Command) -> Vec<&Command> {
    command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .map(|sub| ((sub.get_display_order(), sub.get_name()), sub))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

/// Each command's section followed by its visible subcommands' sections.
fn sections(command: &Command) -> Vec<String> {
    core::iter::once(section(command))
        .chain(ordered(command).into_iter().flat_map(sections))
        .collect()
}

/// The section of one command.
fn section(command: &Command) -> String {
    let name = command.get_bin_name().unwrap_or_else(|| command.get_name());
    let about = command.get_long_about().or_else(|| command.get_about()).map(ToString::to_string);
    let usage = command.clone().render_usage().to_string();
    let commands = ordered(command)
        .into_iter()
        .map(|sub| {
            format!(
                "- [`{} {}`](#{}-{}): {}",
                name,
                sub.get_name(),
                name.replace(' ', "-"),
                sub.get_name(),
                sub.get_about().map(ToString::to_string).unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    let after = command
        .get_after_long_help()
        .or_else(|| command.get_after_help())
        .map(|text| format!("```text\n{text}\n```"));
    [
        Some(format!("## `{name}`")),
        about.map(|text| escape(&text)),
        Some(format!("```text\n{usage}\n```")),
        list("Commands", &commands),
        list("Arguments", &arguments(command, ArgKind::Positional).map(bullet).collect::<Vec<_>>()),
    ]
    .into_iter()
    .chain(headed(command).into_iter().map(|(heading, items)| list(heading, &items)))
    .chain([after])
    .flatten()
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// A heading over `items`, or nothing when there are none.
fn list(heading: &str, items: &[String]) -> Option<String> {
    (!items.is_empty()).then(|| format!("**{heading}**\n\n{}", items.join("\n")))
}

/// The flags and options of `command` under their `help_heading`, in the order
/// `--help` shows them: the ungrouped ones as `Options` first.
fn headed(command: &Command) -> Vec<(&str, Vec<String>)> {
    let all = arguments(command, ArgKind::NamedOption).map(heading).collect::<Vec<_>>();
    all.iter()
        .enumerate()
        .filter(|(at, name)| !all.iter().take(*at).any(|seen| seen == *name))
        .map(|(_, name)| {
            let items = arguments(command, ArgKind::NamedOption)
                .filter(|arg| heading(arg) == *name)
                .map(bullet);
            (*name, items.collect())
        })
        .collect()
}

/// The `help_heading` of `arg`, `Options` when it has none.
fn heading(arg: &Arg) -> &str {
    arg.get_help_heading().unwrap_or("Options")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgKind {
    Positional,
    NamedOption,
}

/// The positional arguments of `command`, or its flags and options, not the
/// global ones of the top command and not help and version.
fn arguments(command: &Command, kind: ArgKind) -> impl Iterator<Item = &Arg> {
    let want_positional = kind == ArgKind::Positional;
    command
        .get_arguments()
        .filter(move |arg| arg.is_positional() == want_positional)
        .filter(move |arg| !arg.is_global_set() || command.has_subcommands())
        .filter(|arg| !arg.is_hide_set() && !matches!(arg.get_id().as_str(), "help" | "version"))
}

/// The item of one argument: its form, its help, its default and its values.
fn bullet(arg: &Arg) -> String {
    let help =
        arg.get_long_help().or_else(|| arg.get_help()).map(ToString::to_string).unwrap_or_default();
    let defaults = arg
        .get_default_values()
        .iter()
        .filter_map(|value| value.to_str())
        .collect::<Vec<_>>()
        .join(", ");
    let default = (!defaults.is_empty() && arg.get_action().takes_values())
        .then(|| format!("Default: `{defaults}`."));
    let values = arg
        .get_possible_values()
        .iter()
        .filter(|value| !value.is_hide_set())
        .map(|value| {
            format!(
                "  - `{}`: {}",
                value.get_name(),
                value.get_help().map(ToString::to_string).unwrap_or_default()
            )
            .trim_end()
            .to_owned()
        })
        .collect::<Vec<_>>();
    let text = [Some(help).filter(|help| !help.is_empty()), default]
        .into_iter()
        .flatten()
        .map(|text| escape(&text))
        .collect::<Vec<_>>()
        .join(" ");
    let first = format!("- `{}`: {text}", label(arg)).trim_end().to_owned();
    core::iter::once(first).chain(values).collect::<Vec<_>>().join("\n")
}

/// The form of `arg` as it is typed: `-o, --output <OUTPUT>`, or `<SPEC>`.
fn label(arg: &Arg) -> String {
    if arg.is_positional() {
        return arg.to_string();
    }
    let flags = [
        arg.get_short().map(|short| format!("-{short}")),
        arg.get_long().map(|long| format!("--{long}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    let values = arg
        .get_value_names()
        .filter(|_| arg.get_action().takes_values())
        .unwrap_or_default()
        .iter()
        .map(|name| format!("<{name}>"))
        .collect::<Vec<_>>();
    [flags].into_iter().chain(values).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// `text` with the `<` outside code spans escaped, so a placeholder is not read as HTML.
fn escape(text: &str) -> String {
    text.split('`')
        .enumerate()
        .map(
            |(index, part)| if index % 2 == 0 { part.replace('<', "\\<") } else { part.to_owned() },
        )
        .collect::<Vec<_>>()
        .join("`")
}

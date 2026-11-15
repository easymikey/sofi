//! The one place that turns an error into what the user sees: an `error:`
//! line, a `cause:` line per error of its `source()` chain and a `help:` line
//! when the user can act, or one JSON object with the same parts.

use crate::{Outcome, commands::generate::report::Format};

/// An error the binary prints: its `source()` chain gives the causes,
/// [`Advice::help`] the next step.
pub(crate) trait Advice: std::error::Error + 'static {
    /// The next step that fixes the error, when the user can take one.
    fn help(&self) -> Option<Help>;

    /// The errors to print for this one, each as its own block: itself,
    /// unless it gathers several errors or is one the user needs no word on.
    fn blocks(&self) -> Vec<&dyn Advice>
    where
        Self: Sized,
    {
        vec![self]
    }
}

/// A next step the user can take, printed on the `help:` line.
// Derives `Error` only for a `Display` written in the attributes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Help {
    /// The globs of `--only` and `--except` leave no element.
    #[error("check --only and --except")]
    CheckSelection,
    /// A script was given flags for the code it has none of.
    #[error("drop --backend and --output to vendor it")]
    DropCodeFlags,
    /// A script entry keeps the output of the library it was.
    #[error(
        "remove `output` from its entry in the config file to vendor it, or add the old version that has customElements"
    )]
    RemoveOutput,
    /// `--registry` was given with a library folder.
    #[error("drop --registry to add a library folder")]
    DropRegistry,
    /// `--registry` was given with an unscoped package.
    #[error("give a scoped name such as @scope/name")]
    ScopedName,
    /// Something that cannot happen did.
    #[error("this is a bug of sofi; please report it")]
    ReportBug,
    /// A `${NAME}` of `.npmrc` names a variable that is not set.
    #[error("set {name}, or remove the .npmrc line that uses it")]
    SetVariable { name: String },
    /// A registry URL has no scheme.
    #[error("start the URL with https, as in https://npm.acme.dev")]
    Https,
    /// A registry URL is plain http to another machine.
    #[error("use https, or http only for localhost, 127.0.0.1 or [::1]")]
    LocalHttp,
    /// A registry URL carries a user name and password.
    #[error("remove the user name and password, and put a token in .npmrc")]
    TokenInNpmrc,
    /// The config file has no `[dependencies]` yet.
    #[error("run sofi add <package> to add a library")]
    RunAdd,
    /// Two entries write the same output.
    #[error("give each entry its own output")]
    OwnOutput,
    /// A generation flag was given where the entries of `config` decide.
    #[error("set it per entry in {}, or name the manifests", config.display())]
    PerEntry { config: std::path::PathBuf },
    /// The pins do not fit the entries.
    #[error("run sofi update")]
    RunUpdate,
    /// No cache directory can be found.
    #[error("set XDG_CACHE_HOME or HOME")]
    SetCache,
    /// The registry served a pinned version with another integrity.
    #[error("check the new tarball, then rerun with --accept-tarball-change")]
    AcceptTarball,
    /// A pinned package is not fetched yet.
    #[error("run sofi fetch")]
    RunFetch,
    /// An entry has no source.
    #[error("set path to a library folder or version to an npm range")]
    SetSource,
    /// An entry has two sources.
    #[error("keep path for a library folder or version for an npm package")]
    OneSource,
    /// A table entry without an output.
    #[error("set output to generate code, or keep only version to pin a script")]
    SetOutput,
    /// A registry refused a request without a token; `key` is the
    /// `//host/path/` of the `.npmrc` token line.
    #[error("add the line {key}:_authToken=${{NPM_TOKEN}} to .npmrc")]
    TokenLine { key: String },
    /// The default registry does not know a package of an unrouted scope.
    #[error("if {scope} is private, add the line {scope}:registry=<URL> to .npmrc")]
    ScopeLine { scope: String },
    /// A registry did not answer.
    #[error("check the network and run again")]
    Network,
    /// The pins could not be pruned because an entry is broken.
    #[error("fix the entry, then run sofi update")]
    FixEntryThenUpdate,
    /// A name was given that is none of the entries `names`.
    #[error("the entries are {}", names.join(", "))]
    Entries { names: Vec<String> },
    /// `build.rs` was asked for a registry package.
    #[error("run sofi init {name} --commit")]
    UseCommit { name: crate::dependencies::types::PackageName },
    /// `sofi init` got no package and has no terminal to ask.
    #[error("run sofi init <package>, or run it in a terminal")]
    GiveSpec,
}

impl Advice for sofi_core::Error {
    fn help(&self) -> Option<Help> {
        None
    }
}

/// The lines of `error`: in text an `error:` line, one `cause:` line per
/// error of its chain and a `help:` line when there is one; in JSON one
/// object with `message`, `causes` and `help`.
pub(crate) fn render(error: &dyn Advice, format: Format) -> Vec<String> {
    let (causes, help) = parts(error);
    match format {
        Format::Text => text("error", error, &causes, help.as_deref()),
        Format::Json => vec![
            serde_json::json!({
                "kind": "error",
                "message": error.to_string(),
                "causes": causes,
                "help": help,
            })
            .to_string(),
        ],
    }
}

/// The text lines of `warning`, shaped as an error with a `warning:` head: a
/// note that something was left undone, where the run did not fail.
pub(crate) fn warn(warning: &dyn Advice) -> Vec<String> {
    let (causes, help) = parts(warning);
    text("warning", warning, &causes, help.as_deref())
}

/// The texts of the `source()` chain of `error`, and its help.
fn parts(error: &dyn Advice) -> (Vec<String>, Option<String>) {
    let causes = std::iter::successors(error.source(), |cause| cause.source())
        .map(ToString::to_string)
        .collect();
    (causes, error.help().map(|help| help.to_string()))
}

/// The lines under the head `label`: the error, its causes, its help.
fn text(label: &str, error: &dyn Advice, causes: &[String], help: Option<&str>) -> Vec<String> {
    labelled("", label, &error.to_string())
        .into_iter()
        .chain(causes.iter().flat_map(|cause| labelled("  ", "cause", cause)))
        .chain(help.iter().flat_map(|help| labelled("  ", "help", help)))
        .collect()
}

/// Writes the lines of each of `errors` to `stderr`; the run failed.
pub(crate) fn fail(
    stderr: &mut impl std::io::Write,
    errors: impl IntoIterator<Item = impl Advice>,
    format: Format,
) -> Outcome {
    // A closed stderr loses the lines, not the failure.
    errors
        .into_iter()
        .flat_map(|error| {
            error.blocks().into_iter().flat_map(|block| render(block, format)).collect::<Vec<_>>()
        })
        .for_each(|line| drop(writeln!(stderr, "{line}")));
    Outcome::Failed
}

/// `indent label: text`, the further lines of `text` aligned under its
/// first; blank lines and control characters dropped.
fn labelled(indent: &str, label: &str, text: &str) -> Vec<String> {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let under = " ".repeat(indent.len() + label.len() + 2);
    std::iter::once(format!("{indent}{label}: {first}"))
        .chain(
            rest.lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| format!("{under}{line}")),
        )
        .map(|line| printable(line.trim_end()))
        .collect()
}

/// `text` without control characters, so a message cannot move the cursor
/// or recolour the terminal.
pub(crate) fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// An error with a head, an optional help and an optional cause.
#[cfg(test)]
#[derive(Debug, thiserror::Error)]
#[error("{head}")]
struct Case {
    head: &'static str,
    help: Option<Help>,
    #[source]
    source: Option<Box<Case>>,
}

#[cfg(test)]
impl Advice for Case {
    fn help(&self) -> Option<Help> {
        self.help.clone()
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{Case, Format, Help, render, warn};

    fn case(head: &'static str, help: Option<Help>, source: Option<Case>) -> Case {
        Case { head, help, source: source.map(Box::new) }
    }

    #[rstest]
    #[case::alone(
        case("OUT_DIR is not set", None, None),
        &["error: OUT_DIR is not set"],
        r#"{"kind":"error","message":"OUT_DIR is not set","causes":[],"help":null}"#
    )]
    #[case::two_causes(
        case(
            "cannot download @acme/ui 1.0.0",
            None,
            Some(case(
                "the request to https://npm.acme.dev failed",
                None,
                Some(case("connection refused", None, None)),
            )),
        ),
        &[
            "error: cannot download @acme/ui 1.0.0",
            "  cause: the request to https://npm.acme.dev failed",
            "  cause: connection refused",
        ],
        r#"{"kind":"error","message":"cannot download @acme/ui 1.0.0","causes":["the request to https://npm.acme.dev failed","connection refused"],"help":null}"#
    )]
    #[case::help(
        case("no element of a.json or b.json is kept", Some(Help::CheckSelection), None),
        &["error: no element of a.json or b.json is kept", "  help: check --only and --except"],
        r#"{"kind":"error","message":"no element of a.json or b.json is kept","causes":[],"help":"check --only and --except"}"#
    )]
    #[case::cause_of_several_lines(
        case(
            "cannot read sofi.toml",
            None,
            Some(case("TOML parse error at line 1, column 4\n  |\n1 | a =\u{1b}[31m\n  |    ^\n\n", None, None)),
        ),
        &[
            "error: cannot read sofi.toml",
            "  cause: TOML parse error at line 1, column 4",
            "           |",
            "         1 | a =[31m",
            "           |    ^",
        ],
        r#"{"kind":"error","message":"cannot read sofi.toml","causes":["TOML parse error at line 1, column 4\n  |\n1 | a =\u001b[31m\n  |    ^\n\n"],"help":null}"#
    )]
    fn an_error_renders_as_text_and_json(
        #[case] error: Case,
        #[case] text: &[&str],
        #[case] json: &str,
    ) {
        assert_eq!(render(&error, Format::Text), text);
        assert_eq!(render(&error, Format::Json), [json]);
    }

    #[test]
    fn a_warning_has_the_shape_of_an_error_under_another_head() {
        let warning = case(
            "cannot prune the pins",
            Some(Help::RunUpdate),
            Some(case("the registry did not answer", None, None)),
        );
        assert_eq!(
            warn(&warning),
            [
                "warning: cannot prune the pins",
                "  cause: the registry did not answer",
                "  help: run sofi update",
            ]
        );
    }
}

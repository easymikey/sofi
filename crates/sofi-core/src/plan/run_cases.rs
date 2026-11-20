//! Whole runs of a plan over answers built by hand: the pure core without a
//! shell, as `run` sees it.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Command, Plan, Project, Resolvable, answer::Read};
use crate::{
    cli::{failed, reported, requested, run, sofi_toml_only},
    config::Config,
    event::Verbosity,
    exchange::{Registry, Request, Responses},
    file::{File, Paths},
    npmrc::Registries,
    package_name::PackageName,
    registry_url::RegistryUrl,
    report::{Report, Write},
    resolve::{Preferences, Requirements},
    secret::Text,
};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const CONFIG: &str = "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\" }\n";
const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

/// A report that says `lines` and writes `out.txt`.
fn saying(lines: Vec<String>) -> Report {
    let files = [(PathBuf::from("out.txt"), (vec![1], None))].into_iter().collect();
    Report { files, lines, ..Report::default() }
}

/// The report of a round, as its lines and how many files it writes.
fn lines_of(command: impl Command, responses: &Responses) -> Option<(Vec<String>, usize)> {
    reported(run(command, responses, Verbosity::Normal))
        .map(|report| (report.lines, report.files.len()))
}

/// The answers of a project whose `path` is `text`.
fn file(path: &str, text: &str) -> Responses {
    let found = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
    Responses { read: sofi_toml_only([(path.into(), Ok(found))]), ..app_npmrc() }
}

/// The answers of a project whose `app/.npmrc` is empty.
fn app_npmrc() -> Responses {
    let npmrc = [("app".into(), Ok(Text::new(String::new())))].into_iter().collect();
    Responses { npmrc, ..Responses::default() }
}

struct Wanted;

impl Paths for Wanted {
    fn paths(&self) -> Vec<PathBuf> {
        vec![PathBuf::from("a.txt")]
    }
}

fn bytes_of(read: Read<Wanted>) -> Report {
    let bytes: usize = read.into_parts().1.into_iter().map(|file| file.or_empty().1.len()).sum();
    saying(vec![bytes.to_string()])
}

/// Reads `a.txt` and tells how many bytes it has.
struct Count {
    dry_run: bool,
}

impl Command for Count {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.ready(Wanted).read().map(bytes_of).report()
    }

    fn write(&self) -> Write {
        Write::from(self.dry_run)
    }
}

fn roots_of(config: &Config) -> Report {
    saying(vec![config.requirements().len().to_string()])
}

/// Reads the config, or an empty one when it is not there.
struct Counted;

impl Command for Counted {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .config(Path::new("app/sofi.toml"))
            .or_default()
            .map(|config| roots_of(&config))
            .report()
    }
}

/// Reads the config and says nothing of a file that is not there.
struct Strict;

impl Command for Strict {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.config(Path::new("app/sofi.toml")).map(|config| roots_of(&config)).report()
    }
}

/// A config searched from its own entries.
struct Roots(Config);

impl Resolvable for Roots {
    fn requirements(&self) -> Requirements {
        self.0.requirements().to_vec()
    }

    fn kept_preferences(&self) -> Preferences {
        self.0.pins().clone()
    }

    fn registries(&self) -> &Registries {
        self.0.registries()
    }
}

fn pins_of(resolved: super::answer::Resolved<Roots>) -> Report {
    let pins = crate::pin::Pins::from(&resolved.into_parts().1);
    saying(pins.into_iter().map(|(name, pin)| format!("{name} {}", pin.version)).collect())
}

/// Reads the config and resolves it: the lines are the pins.
struct Pinned;

impl Command for Pinned {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.config(Path::new("app/sofi.toml")).map(Roots).resolve().map(pins_of).report()
    }
}

#[test]
fn a_plan_stops_at_what_the_shell_has_not_brought_and_goes_on_when_it_has() {
    let before = run(Count { dry_run: false }, &Responses::default(), Verbosity::Verbose);
    assert_eq!(requested(before), Some((Request::Reads(vec!["a.txt".into()]), 1)));
    let responses = file("a.txt", "abc");
    assert_eq!(lines_of(Count { dry_run: false }, &responses), Some((vec!["3".to_owned()], 1)));
}

#[test]
fn a_dry_run_reads_as_ever_and_writes_nothing() {
    let responses = file("a.txt", "abc");
    let preview = vec!["would write out.txt".to_owned(), "3".to_owned()];
    assert_eq!(lines_of(Count { dry_run: true }, &responses), Some((preview, 0)));
}

#[test]
fn a_file_that_is_not_there_reads_as_empty() {
    let missing = File::Missing { path: "a.txt".into() };
    let read = [("a.txt".into(), Ok(missing))].into_iter().collect();
    let responses = Responses { read, ..Responses::default() };
    assert_eq!(lines_of(Count { dry_run: false }, &responses), Some((vec!["0".to_owned()], 1)));
}

#[test]
fn a_config_that_is_not_there_is_empty_after_or_default_and_a_failure_without() {
    let missing = File::Missing { path: "app/sofi.toml".into() };
    let read = sofi_toml_only([("app/sofi.toml".into(), Ok(missing))]);
    let responses = Responses { read, ..app_npmrc() };
    assert_eq!(lines_of(Counted, &responses), Some((vec!["0".to_owned()], 1)));
    let failure = failed(run(Strict, &responses, Verbosity::Normal));
    assert_eq!(
        failure.map(|error| error.to_string()),
        Some("cannot use the files of the project".to_owned())
    );
}

#[test]
fn a_config_that_is_there_is_read_for_its_roots() {
    assert_eq!(lines_of(Counted, &file("app/sofi.toml", CONFIG)), Some((vec!["1".to_owned()], 1)));
}

#[test]
fn a_search_asks_for_one_packument_at_a_time_and_ends_with_the_pins() -> TestResult {
    let routed = file("app/sofi.toml", CONFIG);
    let lit = "lit".parse::<PackageName>()?;
    let registry = Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
    let before = requested(run(Pinned, &routed, Verbosity::Normal));
    assert_eq!(
        before.map(|(request, _)| request),
        Some(Request::Packument { name: lit.clone(), registry: registry.clone() })
    );
    let packument: BTreeMap<_, _> = [((lit, registry), Ok(LIT.to_owned()))].into_iter().collect();
    let responses = Responses { packument, ..routed };
    assert_eq!(lines_of(Pinned, &responses), Some((vec!["lit 3.0.0".to_owned()], 1)));
    Ok(())
}

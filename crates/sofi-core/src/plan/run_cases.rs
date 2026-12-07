//! Whole runs of a plan over answers built by hand: the pure core without a
//! shell, as `run` sees it.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Command, Plan, Project, Resolvable, answer::Read};
use crate::{
    cli::{pending_request, round_error, round_report, run, sofi_toml_only},
    config::Config,
    event::Verbosity,
    exchange::{Registry, Request, Responses},
    file::{File, Paths},
    npmrc::Registries,
    package_name::PackageName,
    registry_url::RegistryUrl,
    report::{EffectPlan, Report, Write},
    resolve::{PreferredVersions, Requirements},
    secret::Text,
};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const CONFIG: &str = "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\" }\n";
const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

/// A report that says `lines` and writes `out.txt`.
fn output_report(lines: Vec<String>) -> Report {
    let effects = EffectPlan::new().with_generated_write("out.txt".into(), vec![1], None);
    Report { effects, lines, ..Report::default() }
}

/// The report of a round, as its lines and how many files it writes.
fn report_output(command: impl Command, responses: &Responses) -> Option<(Vec<String>, usize)> {
    round_report(run(command, responses, Verbosity::Normal))
        .map(|report| (report.lines, report.effects.len()))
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

struct InputFile;

impl Paths for InputFile {
    fn paths(&self) -> Vec<PathBuf> {
        vec![PathBuf::from("a.txt")]
    }
}

fn byte_count(read: Read<InputFile>) -> Report {
    let bytes: usize =
        read.into_parts().1.into_iter().map(|file| file.into_bytes_or_empty().1.len()).sum();
    output_report(vec![bytes.to_string()])
}

/// Reads `a.txt` and tells how many bytes it has.
struct CountBytes {
    dry_run: bool,
}

impl Command for CountBytes {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.ready(InputFile).read().map(byte_count).report()
    }

    fn write(&self) -> Write {
        Write::from(self.dry_run)
    }
}

fn root_count(config: &Config) -> Report {
    output_report(vec![config.requirements().len().to_string()])
}

/// Reads the config, or an empty one when it is not there.
struct CountOptionalRoots;

impl Command for CountOptionalRoots {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .config(Path::new("app/sofi.toml"))
            .or_default()
            .map(|config| root_count(&config))
            .report()
    }
}

/// Reads the config and says nothing of a file that is not there.
struct CountRequiredRoots;

impl Command for CountRequiredRoots {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.config(Path::new("app/sofi.toml")).map(|config| root_count(&config)).report()
    }
}

/// A config searched from its own entries.
struct Roots(Config);

impl Resolvable for Roots {
    fn requirements(&self) -> Requirements {
        self.0.requirements().to_vec()
    }

    fn preferred_versions(&self) -> PreferredVersions {
        self.0.preferred_versions().clone()
    }

    fn registries(&self) -> &Registries {
        self.0.registries()
    }
}

fn pin_lines(resolved: super::answer::Resolved<Roots>) -> Report {
    let pins = crate::pin::Pins::from(&resolved.into_parts().1);
    output_report(pins.into_iter().map(|(name, pin)| format!("{name} {}", pin.version)).collect())
}

/// Reads the config and resolves it: the lines are the pins.
struct ListResolvedPins;

impl Command for ListResolvedPins {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.config(Path::new("app/sofi.toml")).map(Roots).resolve().map(pin_lines).report()
    }
}

#[test]
fn a_plan_stops_at_what_the_shell_has_not_brought_and_goes_on_when_it_has() {
    let before = run(CountBytes { dry_run: false }, &Responses::default(), Verbosity::Verbose);
    assert_eq!(pending_request(before), Some((Request::Reads(vec!["a.txt".into()]), 1)));
    let responses = file("a.txt", "abc");
    assert_eq!(
        report_output(CountBytes { dry_run: false }, &responses),
        Some((vec!["3".to_owned()], 1))
    );
}

#[test]
fn a_dry_run_reads_as_ever_and_writes_nothing() {
    let responses = file("a.txt", "abc");
    let preview = vec!["would write out.txt".to_owned(), "3".to_owned()];
    assert_eq!(report_output(CountBytes { dry_run: true }, &responses), Some((preview, 0)));
}

#[test]
fn a_file_that_is_not_there_reads_as_empty() {
    let missing = File::Missing { path: "a.txt".into() };
    let read = [("a.txt".into(), Ok(missing))].into_iter().collect();
    let responses = Responses { read, ..Responses::default() };
    assert_eq!(
        report_output(CountBytes { dry_run: false }, &responses),
        Some((vec!["0".to_owned()], 1))
    );
}

#[test]
fn a_config_that_is_not_there_is_empty_after_or_default_and_a_failure_without() {
    let missing = File::Missing { path: "app/sofi.toml".into() };
    let read = sofi_toml_only([("app/sofi.toml".into(), Ok(missing))]);
    let responses = Responses { read, ..app_npmrc() };
    assert_eq!(report_output(CountOptionalRoots, &responses), Some((vec!["0".to_owned()], 1)));
    let failure = round_error(run(CountRequiredRoots, &responses, Verbosity::Normal));
    assert_eq!(
        failure.map(|error| error.to_string()),
        Some("cannot use the files of the project".to_owned())
    );
}

#[test]
fn a_config_that_is_there_is_read_for_its_roots() {
    assert_eq!(
        report_output(CountOptionalRoots, &file("app/sofi.toml", CONFIG)),
        Some((vec!["1".to_owned()], 1))
    );
}

#[test]
fn a_search_asks_for_one_packument_at_a_time_and_ends_with_the_pins() -> TestResult {
    let routed = file("app/sofi.toml", CONFIG);
    let lit = "lit".parse::<PackageName>()?;
    let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
    let before = pending_request(run(ListResolvedPins, &routed, Verbosity::Normal));
    assert_eq!(
        before.map(|(request, _)| request),
        Some(Request::Packument { name: lit.clone(), registry: registry.clone() })
    );
    let packument: BTreeMap<_, _> = [((lit, registry), Ok(LIT.to_owned()))].into_iter().collect();
    let responses = Responses { packument, ..routed };
    assert_eq!(
        report_output(ListResolvedPins, &responses),
        Some((vec!["lit 3.0.0".to_owned()], 1))
    );
    Ok(())
}

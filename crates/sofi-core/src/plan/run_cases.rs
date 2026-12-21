//! Whole runs of a plan over answers built by hand: the pure core without a
//! shell, as `run` sees it.

use alloc::{collections::BTreeMap, sync::Arc};
use std::path::{Path, PathBuf};

use rstest::rstest;

use crate::plan::{Command, Plan, Project, Resolvable, answer::Read};
use crate::{
    cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
    command::audit::Audit,
    config::Config,
    event::{Event, Verbosity},
    exchange::{CacheKeys, PackumentMap, Registry, Request, Requests, Responses},
    file::{File, Paths},
    npmrc::Registries,
    package_name::{PackageId, PackageName},
    range::Version,
    registry_url::RegistryUrl,
    report::{FileChanges, Format, Report, Write},
    resolve::{PreferredVersions, Requirements},
    secret::Text,
};

type TestResult = Result<(), Box<dyn core::error::Error>>;

struct ReplayTrace {
    report: Report,
    events: Vec<Event>,
    streamed: Vec<Event>,
    rounds: usize,
}

const CONFIG: &str = "[dependencies]\nlit = { version = \"^3\", output = \"lit.rs\" }\n";
const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

/// A report that says `lines` and writes `out.txt`.
fn output_report(lines: Vec<String>) -> Report {
    let changes = FileChanges::new().with_generated_write("out.txt".into(), vec![1], None);
    Report { changes, lines, ..Report::default() }
}

/// The report of a round, as its lines and how many files it writes.
fn report_output(command: impl Command, responses: &Responses) -> Option<(Vec<String>, usize)> {
    round_report(run(command, responses, Verbosity::Normal))
        .map(|report| (report.lines, report.changes.len()))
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

fn pin_lines(resolved: crate::plan::answer::Resolved<Roots>) -> Report {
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
    assert_eq!(
        pending_requests(before),
        Some((Requests::from([Request::Read("a.txt".into())]), 1))
    );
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
    let before = pending_requests(run(ListResolvedPins, &routed, Verbosity::Normal));
    assert_eq!(
        before.map(|(requests, _)| requests),
        Some(Requests::from([Request::Packument {
            name: lit.clone(),
            registry: registry.clone(),
        }]))
    );
    let packument: BTreeMap<_, _> = [((lit, registry), Ok(LIT.into()))].into_iter().collect();
    let responses = Responses { packument, ..routed };
    assert_eq!(
        report_output(ListResolvedPins, &responses),
        Some((vec!["lit 3.0.0".to_owned()], 1))
    );
    Ok(())
}

#[rstest]
#[case::corrupt_then_recovered("{", LIT)]
#[case::valid_then_corrupt(LIT, "{")]
fn replay_uses_the_current_packument_text(#[case] first: &str, #[case] second: &str) {
    let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
    let project = file("app/sofi.toml", CONFIG);
    for text in [first, second] {
        let key = ("lit".parse().unwrap(), registry.clone());
        let responses = Responses { packument: [(key, Ok(text.into()))].into(), ..project.clone() };
        let result = run(ListResolvedPins, &responses, Verbosity::Normal);
        if text == LIT {
            assert_eq!(round_report(result).unwrap().lines, ["lit 3.0.0"]);
        } else {
            assert!(matches!(round_error(result), Some(crate::error::Error::Packument(_))));
        }
    }
}

fn packument_json(deps: &[(&str, &str)]) -> String {
    let deps_map: BTreeMap<_, _> = deps.iter().copied().collect();
    serde_json::json!({
        "versions": {
            "1.0.0": {
                "dist": {
                    "tarball": "https://r/p.tgz",
                    "integrity": "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
                },
                "dependencies": deps_map
            }
        }
    })
    .to_string()
}

fn tree_packuments(registry: &Registry) -> Result<PackumentMap, Box<dyn core::error::Error>> {
    [
        ("root", packument_json(&[("dep-a", "^1"), ("dep-b", "^1"), ("dep-c", "^1")])),
        ("dep-a", packument_json(&[("leaf", "^1")])),
        ("dep-b", packument_json(&[])),
        ("dep-c", packument_json(&[])),
        ("leaf", packument_json(&[])),
    ]
    .into_iter()
    .map(|(name, json)| {
        Ok(((name.parse::<PackageName>()?, registry.clone()), Ok(json.as_str().into())))
    })
    .collect()
}

fn tree_responses() -> Result<(Registry, Responses), Box<dyn core::error::Error>> {
    let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
    let config = "[dependencies]\nroot = { version = \"^1\", output = \"root.rs\" }\n";
    let base = file("app/sofi.toml", config);
    let responses = Responses { packument: tree_packuments(&registry)?, ..base };
    Ok((registry, responses))
}

#[test]
fn root_with_three_dependencies_resolves_all_three_in_one_wavefront_round() -> TestResult {
    let (registry, full) = tree_responses()?;
    let routed = file(
        "app/sofi.toml",
        "[dependencies]\nroot = { version = \"^1\", output = \"root.rs\" }\n",
    );
    let root_name = "root".parse::<PackageName>()?;
    let root_only = Responses {
        packument: [(
            (root_name.clone(), registry.clone()),
            full.packument.get(&(root_name, registry.clone())).cloned().ok_or("missing root")?,
        )]
        .into_iter()
        .collect(),
        ..routed
    };

    let wave = pending_requests(run(ListResolvedPins, &root_only, Verbosity::Normal))
        .ok_or("expected wavefront")?
        .0;
    let expected: Requests = ["dep-a", "dep-b", "dep-c"]
        .into_iter()
        .map(|name| Ok(Request::Packument { name: name.parse()?, registry: registry.clone() }))
        .collect::<Result<_, crate::range::ParseError>>()?;
    assert_eq!(wave, expected);
    Ok(())
}

#[test]
fn replay_shares_parsed_packuments_across_rounds() -> TestResult {
    let (registry, full) = tree_responses()?;
    let pack = |name: &str| -> Result<_, Box<dyn core::error::Error>> {
        let pkg = name.parse::<PackageName>()?;
        let val = full.packument.get(&(pkg.clone(), registry.clone())).cloned().ok_or("missing")?;
        Ok(((pkg, registry.clone()), val))
    };

    let root = |responses: &Responses| -> Result<_, Box<dyn core::error::Error>> {
        let response = responses
            .packument
            .get(&("root".parse()?, registry.clone()))
            .ok_or("missing root")?
            .as_ref()
            .map_err(Clone::clone)?;
        response.parsed().map_err(|error| error.to_string().into())
    };
    // Round 1: only root present, asks for dep-a, dep-b, dep-c.
    let r1 = Responses {
        packument: [pack("root")?].into_iter().collect(),
        ..file(
            "app/sofi.toml",
            "[dependencies]\nroot = { version = \"^1\", output = \"root.rs\" }\n",
        )
    };
    assert!(pending_requests(run(ListResolvedPins, &r1, Verbosity::Normal)).is_some());
    let root_ptr = root(&r1)?;

    // Round 2: add dep-a, dep-b, dep-c, asks for leaf.
    let wave2: BTreeMap<_, _> =
        ["root", "dep-a", "dep-b", "dep-c"].into_iter().map(pack).collect::<Result<_, _>>()?;
    let r2 = Responses { packument: wave2, ..r1 };
    assert!(pending_requests(run(ListResolvedPins, &r2, Verbosity::Normal)).is_some());
    assert!(Arc::ptr_eq(&root_ptr, &root(&r2)?));

    // Round 3: add leaf and finish.
    let r3 = Responses { packument: full.packument, ..r2 };
    assert_eq!(
        report_output(ListResolvedPins, &r3),
        Some((
            vec![
                "dep-a 1.0.0".to_owned(),
                "dep-b 1.0.0".to_owned(),
                "dep-c 1.0.0".to_owned(),
                "leaf 1.0.0".to_owned(),
                "root 1.0.0".to_owned(),
            ],
            1
        ))
    );
    assert!(Arc::ptr_eq(&root_ptr, &root(&r3)?));

    // Round 4: replay does zero additional parses.
    assert!(round_report(run(ListResolvedPins, &r3, Verbosity::Normal)).is_some());
    assert!(Arc::ptr_eq(&root_ptr, &root(&r3)?));
    Ok(())
}

fn fulfil_from_pool(
    requests: Requests,
    limit: usize,
    pool: &Responses,
    current: Responses,
) -> Responses {
    requests.into_iter().take(limit).fold(current, |acc, request| match request {
        Request::Read(path) => {
            let entry = pool.read.get(&path).cloned().map(|val| (path, val)).into_iter();
            Responses { read: acc.read.into_iter().chain(entry).collect(), ..acc }
        }
        Request::Npmrc(dir) => {
            let entry = pool.npmrc.get(&dir).cloned().map(|val| (dir, val)).into_iter();
            Responses { npmrc: acc.npmrc.into_iter().chain(entry).collect(), ..acc }
        }
        Request::Packument { name, registry } => {
            let key = (name, registry);
            let entry = pool.packument.get(&key).cloned().map(|val| (key, val)).into_iter();
            Responses { packument: acc.packument.into_iter().chain(entry).collect(), ..acc }
        }
        Request::Advisories { id, registry } => {
            let key = (id, registry);
            let entry = pool.advisories.get(&key).cloned().map(|val| (key, val)).into_iter();
            Responses { advisories: acc.advisories.into_iter().chain(entry).collect(), ..acc }
        }
        Request::SofiVersion
        | Request::CopyCheck(_)
        | Request::List(_)
        | Request::Fetch { .. }
        | Request::Cached(_)
        | Request::CompareManifests(_)
        | Request::Lint(_)
        | Request::Generate(_)
        | Request::Vendor(_) => acc,
    })
}

fn report_key(
    report: Report,
) -> (FileChanges, Vec<String>, Vec<String>, usize, crate::report::ExitStatus) {
    (report.changes, report.lines, report.stderr, report.errors.len(), report.status)
}

fn check_and_append_events(
    prev: &[Event],
    curr: &[Event],
    streamed: Vec<Event>,
    kind: &str,
) -> Vec<Event> {
    assert!(
        curr.starts_with(prev),
        "{kind} events are not prefix-monotonic:\nprev: {prev:?}\ncurr: {curr:?}"
    );
    streamed.into_iter().chain(curr.iter().skip(prev.len()).cloned()).collect()
}

struct DriveState {
    responses: Responses,
    prev_events: Vec<Event>,
    streamed: Vec<Event>,
    rounds: usize,
}

fn drive_round<C: Command>(
    make: &impl Fn() -> C,
    pool: &Responses,
    batch_size: usize,
    state: DriveState,
) -> Result<ReplayTrace, Box<dyn core::error::Error>> {
    match run(make(), &state.responses, Verbosity::Verbose) {
        crate::Round::Requests { requests, events } => drive_round(
            make,
            pool,
            batch_size,
            DriveState {
                responses: fulfil_from_pool(requests, batch_size, pool, state.responses),
                streamed: check_and_append_events(
                    &state.prev_events,
                    &events,
                    state.streamed,
                    "round",
                ),
                prev_events: events,
                rounds: state.rounds + 1,
            },
        ),
        crate::Round::Done { result, events, .. } => Ok(ReplayTrace {
            streamed: check_and_append_events(&state.prev_events, &events, state.streamed, "final"),
            report: result?,
            events,
            rounds: state.rounds + 1,
        }),
    }
}

fn drive_command<C: Command>(
    make: impl Fn() -> C,
    pool: &Responses,
    batch_size: usize,
) -> Result<ReplayTrace, Box<dyn core::error::Error>> {
    let init = DriveState {
        responses: Responses::default(),
        prev_events: Vec::new(),
        streamed: Vec::new(),
        rounds: 0,
    };
    drive_round(&make, pool, batch_size, init)
}

type AdvisoryEntry = (
    (PackageId, Registry),
    Result<Vec<crate::advisory::AdvisoryRecord>, crate::fetch::RegistryError>,
);

fn advisory_entry(
    name: &str,
    v1: &Version,
    registry: &Registry,
) -> Result<AdvisoryEntry, crate::range::ParseError> {
    let id = PackageId { name: name.parse()?, version: v1.clone() };
    let recs = if name == "dep-b" {
        vec![crate::advisory::AdvisoryRecord { id: "GHSA-1".into(), title: "test".into() }]
    } else {
        Vec::new()
    };
    Ok(((id, registry.clone()), Ok(recs)))
}

fn audit_pool() -> Result<Responses, Box<dyn core::error::Error>> {
    let (registry, mut pool) = tree_responses()?;
    let config = "[dependencies]\nroot = \"^1\"\n";
    pool.read = sofi_toml_only([(
        "sofi.toml".into(),
        Ok(File::Found { path: "sofi.toml".into(), bytes: config.as_bytes().to_vec(), mode: None }),
    )]);
    pool.npmrc = [("".into(), Ok(Text::new(String::new())))].into_iter().collect();
    let v1 = Version::parse("1.0.0")?;
    pool.advisories = ["root", "dep-a", "dep-b", "dep-c", "leaf"]
        .into_iter()
        .map(|name| advisory_entry(name, &v1, &registry))
        .collect::<Result<_, crate::range::ParseError>>()?;
    Ok(pool)
}

#[rstest]
#[case::single_item_partial(1)]
#[case::pair_partial(2)]
fn replay_invariance_holds_across_partial_vs_full_wavefront_responses(
    #[case] partial_batch: usize,
) -> TestResult {
    let (_, resolve_pool) = tree_responses()?;
    let full = drive_command(|| ListResolvedPins, &resolve_pool, usize::MAX)?;
    let part = drive_command(|| ListResolvedPins, &resolve_pool, partial_batch)?;
    assert_eq!(report_key(part.report), report_key(full.report));
    assert_eq!(part.events, full.events);
    assert_eq!(part.streamed, full.events);
    assert_eq!(full.streamed, full.events);
    assert!(
        full.rounds < part.rounds,
        "expected full ({}) < partial ({})",
        full.rounds,
        part.rounds
    );

    let audit_answers = audit_pool()?;
    let audit_cmd = || Audit { config: "sofi.toml".into(), format: Format::Text };
    let audit_full = drive_command(audit_cmd, &audit_answers, usize::MAX)?;
    let audit_part = drive_command(audit_cmd, &audit_answers, partial_batch)?;
    assert_eq!(report_key(audit_part.report), report_key(audit_full.report));
    assert_eq!(audit_part.events, audit_full.events);
    assert_eq!(audit_part.streamed, audit_full.events);
    assert_eq!(audit_full.streamed, audit_full.events);
    assert!(
        audit_full.rounds < audit_part.rounds,
        "expected audit full ({}) < partial ({})",
        audit_full.rounds,
        audit_part.rounds
    );
    Ok(())
}

struct MultiBatch;

impl Paths for MultiBatch {
    fn paths(&self) -> Vec<PathBuf> {
        vec!["extra-b.txt".into(), "extra-a.txt".into(), "extra-b.txt".into()]
    }

    fn config(&self) -> Option<&Path> {
        Some(Path::new("app/sofi.toml"))
    }

    fn npmrc(&self) -> Option<PathBuf> {
        Some(PathBuf::from("app"))
    }
}

impl crate::file::Dirs for MultiBatch {
    fn dirs(&self) -> Vec<crate::file::Dir> {
        vec![crate::file::Dir::Folder("dir-b".into()), crate::file::Dir::Folder("dir-a".into())]
    }
}

impl CacheKeys for MultiBatch {
    fn cache_keys(&self) -> Vec<crate::integrity::Integrity> {
        [
            "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-eQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ]
        .into_iter()
        .filter_map(|s| s.parse().ok())
        .collect()
    }
}

fn test_package(
    name: &str,
    integrity: crate::integrity::Integrity,
    v1: Option<&Version>,
    reg: &Registry,
) -> Option<crate::fetch::Package> {
    Some(crate::fetch::Package {
        id: PackageId { name: name.parse().ok()?, version: v1?.clone() },
        registry: reg.clone(),
        integrity,
    })
}

impl crate::fetch::Packages for MultiBatch {
    fn packages(&self) -> Vec<crate::fetch::Package> {
        let reg = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let v1 = Version::parse("1.0.0").ok();
        let keys = self.cache_keys();
        ["pkg-a", "pkg-b"]
            .into_iter()
            .zip(keys)
            .filter_map(|(name, integrity)| test_package(name, integrity, v1.as_ref(), &reg))
            .collect()
    }
}

impl crate::elements::ManifestComparisons for MultiBatch {
    fn comparisons(&self) -> Vec<crate::elements::ManifestComparison> {
        ["one", "two"]
            .into_iter()
            .map(|name| crate::elements::ManifestComparison {
                after: crate::elements::Manifest::File(format!("{name}-new.json").into()),
                before: Box::new(crate::elements::Manifest::File(
                    format!("{name}-old.json").into(),
                )),
                selection: Box::default(),
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
enum BatchKind {
    Read,
    List,
    Cached,
    Fetch,
    Compare,
}

struct BatchStep(BatchKind);

fn batch_read_report(read: Read<MultiBatch>) -> Report {
    let (_, cfg, files, _) = read.into_config_parts();
    output_report(vec![format!("{}:{}", cfg.is_some(), files.len())])
}

fn empty_report<T>(_: T) -> Report {
    Report::default()
}

fn batch_plan(kind: BatchKind, project: Project<'_>) -> Plan<'_, Report> {
    let step = project.ready(MultiBatch);
    match kind {
        BatchKind::Read => step.read().map(batch_read_report).report(),
        BatchKind::List => step.list().map(empty_report).report(),
        BatchKind::Cached => step.cached().map(empty_report).report(),
        BatchKind::Fetch => step.fetch().map(empty_report).report(),
        BatchKind::Compare => step.compare_manifests().map(empty_report).report(),
    }
}

impl Command for BatchStep {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        batch_plan(self.0, project)
    }
}

#[rstest]
#[case::read(BatchKind::Read, 5, 5)]
#[case::list(BatchKind::List, 2, 2)]
#[case::cached(BatchKind::Cached, 2, 0)]
#[case::fetch(BatchKind::Fetch, 2, 0)]
#[case::compare(BatchKind::Compare, 2, 2)]
fn effect_steps_batch_all_missing_queries_into_one_wavefront(
    #[case] kind: BatchKind,
    #[case] expected_requests: usize,
    #[case] expected_events: usize,
) {
    let round = run(BatchStep(kind), &Responses::default(), Verbosity::Verbose);
    let (requests, events) = pending_requests(round).unwrap();
    assert_eq!((requests.len(), events), (expected_requests, expected_events));
}

#[test]
fn read_all_keeps_config_disjoint_from_extra_paths_and_deduplicates_events() {
    let read = sofi_toml_only([
        (
            "app/sofi.toml".into(),
            Ok(File::Found { path: "app/sofi.toml".into(), bytes: b"".to_vec(), mode: None }),
        ),
        (
            "extra-a.txt".into(),
            Ok(File::Found { path: "extra-a.txt".into(), bytes: b"a".to_vec(), mode: None }),
        ),
        (
            "extra-b.txt".into(),
            Ok(File::Found { path: "extra-b.txt".into(), bytes: b"b".to_vec(), mode: None }),
        ),
    ]);
    let responses = Responses { read, ..app_npmrc() };
    assert_eq!(
        report_output(BatchStep(BatchKind::Read), &responses),
        Some((vec!["true:3".to_owned()], 1))
    );
    let crate::Round::Done { events, .. } =
        run(BatchStep(BatchKind::Read), &responses, Verbosity::Verbose)
    else {
        panic!("expected done");
    };
    assert_eq!(
        events,
        vec![
            Event::Reading("app/sofi.toml".into()),
            Event::Reading("app/Cargo.toml".into()),
            Event::Reading("extra-a.txt".into()),
            Event::Reading("extra-b.txt".into()),
            Event::Npmrc("app".into()),
        ]
    );
}

#[rstest]
#[case::failure_before_install(0, Verbosity::Normal, false)]
#[case::failure_after_install(1, Verbosity::Normal, true)]
#[case::quiet_install(1, Verbosity::Quiet, false)]
fn only_downloads_before_the_first_failure_emit_events(
    #[case] failure: usize,
    #[case] verbosity: Verbosity,
    #[case] visible: bool,
) {
    use crate::fetch::{Error, FetchOutcome, FetchStatus, PackageKind, Packages};
    let packages = MultiBatch.packages();
    let expected = visible.then(|| Event::Installed(packages[0].id.clone()));
    let fetched = FetchOutcome { status: FetchStatus::Downloaded, kind: PackageKind::Library };
    let fetch = packages
        .into_iter()
        .enumerate()
        .map(|(index, package)| {
            let result = if index == failure { Err(Error::NoCache) } else { Ok(fetched) };
            ((package, MultiBatch.tarball_change_policy()), result)
        })
        .collect();
    let responses = Responses { fetch, ..Responses::default() };
    let crate::Round::Done { events, result: Err(_), .. } =
        run(BatchStep(BatchKind::Fetch), &responses, verbosity)
    else {
        panic!("expected a fetch error")
    };
    assert_eq!(events, expected.into_iter().collect::<Vec<_>>());
}

#[test]
fn update_tree_of_wave_batches_multiple_selected_packages() -> TestResult {
    let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
    let config = "[dependencies]\ndep-a = \"^1\"\ndep-b = \"^1\"\n\n[pins]\ndep-a = { version = \"1.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\ndep-b = { version = \"1.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
    let responses = Responses {
        read: sofi_toml_only([(
            "sofi.toml".into(),
            Ok(File::Found {
                path: "sofi.toml".into(),
                bytes: config.as_bytes().to_vec(),
                mode: None,
            }),
        )]),
        npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
        ..Responses::default()
    };
    let cmd = crate::command::update::Update {
        names: vec!["dep-a".into(), "dep-b".into()],
        config: "sofi.toml".into(),
        format: Format::Text,
        accept_tarball_change: false,
        cache: None,
    };
    let (wave, _) =
        pending_requests(run(cmd, &responses, Verbosity::Normal)).ok_or("expected wave")?;
    let expected = Requests::from([
        Request::Packument { name: "dep-a".parse()?, registry: registry.clone() },
        Request::Packument { name: "dep-b".parse()?, registry },
    ]);
    assert_eq!(wave, expected);
    Ok(())
}

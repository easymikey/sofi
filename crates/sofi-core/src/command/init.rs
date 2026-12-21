//! `sofi init`: the flags and defaults of what to add and how to use it, then `sofi add`.

use std::path::{Path, PathBuf};

use crate::{
    codegen::Backend,
    command::{
        Command,
        add::{self, Add, GenerationMode, InitInstructions, Spec, parse_spec},
    },
    config::default_output,
    error,
    file::{self, File, Paths},
    package_name::PackageName,
    plan::{
        Plan, Project,
        answer::Read,
        stage::{Settled, Stage},
    },
    registry_url::RegistryUrl,
    report::{Format, Report},
};

/// Adds what the arguments name with the flags' choices, or their defaults.
#[derive(Debug, Clone, clap::Args)]
pub struct Init {
    /// `name`, `name@range` or a library folder
    #[arg(value_parser = parse_spec)]
    pub spec: Spec,
    /// What the generated code plugs into [default: html]
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// Where the generated code is written.
    #[arg(
        long,
        value_name = "PATH",
        value_hint = clap::ValueHint::AnyPath,
        conflicts_with = "build_rs",
        help = "A `.rs` file, or a directory [default: src/<package name>.rs]"
    )]
    pub output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file
    #[arg(long, value_name = "URL", value_parser = crate::cli::RegistryValueParser)]
    pub registry: Option<RegistryUrl>,
    /// Let build.rs regenerate the code.
    #[arg(long, help = "Let build.rs regenerate the code [default: commit the generated file]")]
    pub build_rs: bool,
    /// Configure `[vendor]` directory in `sofi.toml`
    #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    pub vendor: Option<PathBuf>,
    /// The config file to write; created when missing
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

/// Why `sofi init` cannot go on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The existing Cargo manifest is not TOML.
    #[error("cannot scaffold build.rs: invalid TOML in Cargo.toml")]
    #[diagnostic(code(SOFI0913))]
    Manifest(#[source] Box<toml_edit::TomlError>),
    /// A scalar or array blocks the build dependencies table.
    #[error("cannot scaffold build.rs: build-dependencies is not a table")]
    #[diagnostic(code(SOFI0914))]
    BuildDependencies,
    /// The build dependency is neither a string nor a table.
    #[error("cannot scaffold build.rs: build-dependencies.sofi is not a dependency")]
    #[diagnostic(code(SOFI0915))]
    Dependency,
    /// Another package uses the name required by the generated build script.
    #[error("cannot scaffold build.rs: build-dependencies.sofi names another package")]
    #[diagnostic(code(SOFI0916))]
    Alias,
    /// The build feature cannot be appended to the existing settings.
    #[error("cannot scaffold build.rs: dependency features is not an array")]
    #[diagnostic(code(SOFI0917))]
    Features,
    /// The generated build script would not discover this configuration.
    #[error("cannot scaffold build.rs: use Cargo.toml or sofi.toml beside build.rs")]
    #[diagnostic(code(SOFI0918))]
    ConfigName,
}

/// What `sofi init` says last: the command that follows.
const VENDOR: &str =
    "Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.";
const SYNC_HINT: &str =
    "Run `sofi sync` to generate code and copy the scripts where the server serves them.";

impl Init {
    /// The directory of the config file.
    fn dir(&self) -> &Path {
        self.config.parent().unwrap_or_else(|| Path::new(""))
    }
}

impl Command for Init {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        plan_add(
            project
                .ready(self) //                pure:   the flags
                .map(InitSpec::from_flags), // pure:   the spec
        )
    }
}

/// What to add is settled.
#[derive(Debug)]
struct InitSpec {
    init: Init,
    spec: Spec,
}

impl InitSpec {
    fn from_flags(init: Init) -> Self {
        Self { spec: init.spec.clone(), init }
    }
}

/// The package.json of a library folder is read for its name.
impl Paths for InitSpec {
    fn paths(&self) -> Vec<PathBuf> {
        self.spec.package_json(self.init.dir()).into_iter().collect()
    }
}

/// The plan from the library to the report: how it is used and where the
/// code goes from the flags or their defaults, then `sofi add` with the lines
/// for that use.
fn plan_add<S>(plan: Plan<'_, InitSpec, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.read() //                               effect: the folder's package.json
        .try_map(LibraryOrigin::from_package) // pure:   its name
        .map(GenerationSetup::with_backend) //   pure:   the backend of the flag, or html
        .and_then(plan_generation)
}

fn plan_generation<S>(setup: GenerationSetup, plan: Plan<'_, (), S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    if setup.origin.request.init.build_rs {
        plan_build_script(setup, plan)
    } else {
        plan_committed_module(plan.map(|()| setup))
    }
}

/// The name of the library to add.
#[derive(Debug)]
struct LibraryOrigin {
    request: InitSpec,
    name: PackageName,
}

impl LibraryOrigin {
    fn from_package(read: Read<InitSpec>) -> Result<Self, error::Error> {
        let (request, files) = read.into_parts();
        let name = library_name(&request, files.into_iter().next())?;
        Ok(Self { request, name })
    }
}

/// The name of what `request` adds; `file` is the package.json
/// it may name, and a bare name is a folder when it is one, as for `sofi add`.
fn library_name(request: &InitSpec, file: Option<File>) -> Result<PackageName, error::Error> {
    match (&request.spec, file) {
        (Spec::Path(dir), file) => library(dir, file),
        (Spec::Registry(name, None), Some(file)) if matches!(file, File::Found { .. }) => {
            library(name.as_str(), Some(file))
        }
        (Spec::Registry(name, _), _) => Ok(name.clone()),
    }
}

/// Validates the local manifest target before requesting any project edits.
fn library(dir: &str, file: Option<File>) -> Result<PackageName, error::Error> {
    let missing = File::Missing { path: Path::new(dir).join("package.json") };
    let (path, text) = file.unwrap_or(missing).into_text()?;
    let package = add::package_json(&path, &text)?;
    let name = add::manifest_library_name(&path, &package)?.clone();
    package.custom_elements_target().ok_or(add::Error::NoCustomElements { path })?;
    Ok(name)
}

/// The library and the backend it generates for.
#[derive(Debug)]
struct GenerationSetup {
    origin: LibraryOrigin,
    backend: Backend,
}

impl GenerationSetup {
    fn with_backend(origin: LibraryOrigin) -> Self {
        let backend = origin.request.init.backend.unwrap_or_default();
        Self { origin, backend }
    }

    /// `sofi add` with the flags as given, which decides the defaults, and what
    /// `instructions` adds to the report for the chosen use.
    fn add(self, instructions: InitInstructions) -> Add {
        let InitSpec { init, spec } = self.origin.request;
        Add {
            spec,
            backend: init.backend,
            output: init.output,
            registry: init.registry,
            config: init.config,
            format: Format::Text,
            accept_tarball_change: false,
            cache: init.cache,
            vendor: init.vendor,
            instructions,
        }
    }

    /// `sofi add` for a committed file: the lines say what runs next.
    fn for_committed_module(self) -> Add {
        let output = self
            .origin
            .request
            .init
            .output
            .clone()
            .unwrap_or_else(|| default_output(&self.origin.name));
        let instructions = committed_module_instructions(
            &output,
            self.backend,
            self.origin.request.init.vendor.is_some(),
        );
        self.add(instructions)
    }

    /// `sofi add` for build.rs: written when the project has none, else
    /// the lines to add to it; `read` holds the build.rs of the project.
    fn for_build_script(read: Read<Self>, sofi_version: &'static str) -> Result<Add, error::Error> {
        let (setup, files) = read.into_parts();
        let mut files = files.into_iter();
        let build_rs = files.next().ok_or_else(|| setup.build_rs_missing())?;
        let init = &setup.origin.request.init;
        matches!(
            init.config.file_name().and_then(|n| n.to_str()),
            Some("sofi.toml" | "Cargo.toml")
        )
        .then_some(())
        .ok_or(Error::ConfigName)?;
        let cargo = match files.next() {
            Some(file @ File::Found { .. }) => Some(file.into_text()?),
            Some(File::Missing { .. }) | None => None,
        };
        let snippet = include_str!("init/build.rs");
        let (steps, build_script) = match build_rs {
            File::Found { path, .. } => (build_script_instructions(&path, snippet), None),
            File::Missing { path } => new_build_script(path, snippet.to_owned()),
        };
        Ok(setup.add(InitInstructions {
            library: steps,
            script: Vec::new(),
            build_script,
            cargo,
            generation: GenerationMode::BuildScript(sofi_version),
        }))
    }

    fn build_rs_missing(&self) -> file::Error {
        file::Error::Missing { path: self.origin.request.init.dir().join("build.rs") }
    }
}

pub(in crate::command) fn build_script_hints(
    steps: Vec<String>,
    name: &str,
    backend: Backend,
    suggested_version: Option<&str>,
) -> Vec<String> {
    let include = r#"Put `include!(concat!(env!("OUT_DIR"), "/ui.rs"));` in mod ui. Place `ui::bundle_head_markup()` in the head."#;
    let serve = "Serve ui::ASSETS_DIR or enable the axum build feature and merge ui::assets_router(). Daily builds need only Cargo.";
    let binding = (backend == Backend::Maud).then(|| typed_binding_hint(name));
    steps
        .into_iter()
        .chain(suggested_version.map(|version| missing_manifest_hint(backend, version)))
        .chain([include.to_owned()])
        .chain(binding)
        .chain([serve.to_owned()])
        .collect()
}

fn typed_binding_hint(name: &str) -> String {
    let name = name.trim_start_matches('@');
    let module = crate::config::rust_name(&format!("lib_{name}"));
    format!(
        "For typed Maud templates, enable `maud` on `sofi` in [build-dependencies]. \
         In [dependencies], use `sofi` from the same source with `default-features = false, features = [\"maud-macro\"]` \
         and add `maud = \"0.27\"`. Inside mod ui add \
         `sofi::bind_maud!(crate::ui::{module});`, then render with `ui::html!`."
    )
}

fn missing_manifest_hint(backend: Backend, version: &str) -> String {
    let features = crate::command::scaffold::build_features(backend).collect::<toml_edit::Array>();
    format!(
        "When creating Cargo.toml, add to [build-dependencies]: sofi = {{ version = \"{version}\", features = {features} }}"
    )
}

/// Read both scaffold targets so existing project settings can be preserved.
impl Paths for GenerationSetup {
    fn paths(&self) -> Vec<PathBuf> {
        ["build.rs", "Cargo.toml"].map(|p| self.origin.request.init.dir().join(p)).to_vec()
    }
}

/// Instructions for `sofi add` / `sofi init` when generating a committed module.
fn committed_module_instructions(
    output: &Path,
    backend: Backend,
    has_vendor: bool,
) -> InitInstructions {
    let tail = if has_vendor { SYNC_HINT } else { VENDOR };
    let library = (!has_vendor)
        .then(|| format!("Run `sofi gen` to write {}.", output.display()))
        .into_iter()
        .chain([import_map_instruction(backend), tail.to_owned()])
        .collect();
    InitInstructions {
        library,
        script: vec![tail.to_owned()],
        build_script: None,
        cargo: None,
        generation: GenerationMode::CommittedModule,
    }
}

/// `path` as the lines of `sofi init` show it.
fn display_path(path: &Path) -> String {
    path.display().to_string().trim_start_matches("./").to_owned()
}

/// No line, and the file: the shell tells each file it writes.
fn new_build_script(path: PathBuf, snippet: String) -> (Vec<String>, Option<(PathBuf, Vec<u8>)>) {
    (Vec::new(), Some((path, snippet.into_bytes())))
}

/// The lines that put `snippet` into the build.rs at `path`.
fn build_script_instructions(path: &Path, snippet: &str) -> Vec<String> {
    core::iter::once(format!("Add to {}:", display_path(path)))
        .chain(snippet.lines().map(|line| format!("    {line}")))
        .collect()
}

/// The line about the import map of the backend.
fn import_map_instruction(backend: Backend) -> String {
    let call = match backend {
        Backend::Maud | Backend::Askama => "import_map_markup()",
        Backend::Html | Backend::Dioxus | Backend::Leptos => "import_map()",
    };
    format!("Put `{call}` in the page head, before the module scripts.")
}

/// The library goes into the config as a committed file.
fn plan_committed_module<S>(plan: Plan<'_, GenerationSetup, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.map(GenerationSetup::for_committed_module) //                         pure:   GenerationSetup -> Add
        .then::<Add>() //                                  the plan of `sofi add`, to its report
}

/// The library goes into the config for build.rs, which is written or told.
fn plan_build_script<S>(setup: GenerationSetup, plan: Plan<'_, (), S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.sofi_version()
        .and_then(|version, rest| {
            rest.map(|()| setup)
                .read()
                .try_map(|read| GenerationSetup::for_build_script(read, version))
        })
        .then::<Add>()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::command::init::*;
    use crate::{
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Responses},
        fetch::{FetchOutcome, FetchStatus, Package, PackageKind, TarballChangePolicy},
        package_name::PackageId,
        range::{ParseError, Version},
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

    #[test]
    fn build_script_hint_keeps_an_already_prefixed_module_valid() {
        assert!(typed_binding_hint("type").contains("crate::ui::lib_type"));
    }

    fn init(spec: &str) -> Result<Init, ParseError> {
        Ok(Init {
            spec: parse_spec(spec)?,
            backend: None,
            output: None,
            registry: None,
            build_rs: false,
            vendor: None,
            config: "sofi.toml".into(),
            cache: None,
        })
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The answers of a project whose registry has `lit` 3.0.0, which the cache
    /// unpacked as `kind`; `files` are the files it has, and sofi.toml is missing unless given.
    fn responses(
        kind: PackageKind,
        files: &[(&str, &str)],
    ) -> Result<Responses, Box<dyn core::error::Error>> {
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let name = "lit".parse::<PackageName>()?;
        let package = Package {
            id: PackageId { name: name.clone(), version: Version::parse("3.0.0")? },
            registry: registry.clone(),
            integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?,
        };
        let outcome = FetchOutcome { status: FetchStatus::Downloaded, kind };
        let missing = ("sofi.toml".into(), Ok(File::Missing { path: "sofi.toml".into() }));
        let found = files.iter().map(|(path, text)| found(path, text));
        Ok(Responses {
            read: sofi_toml_only([missing].into_iter().chain(found)),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, registry), Ok(LIT.into()))].into_iter().collect(),
            fetch: [((package, TarballChangePolicy::Refuse), Ok(outcome))].into_iter().collect(),
            ..Responses::default()
        })
    }

    #[rstest]
    #[case::with_every_flag_given_the_package_is_added(
        Some(Backend::Maud),
        Some("src/ui.rs"),
        [
            "Run `sofi gen` to write src/ui.rs.",
            "Put `import_map_markup()` in the page head, before the module scripts.",
            VENDOR
        ]
    )]
    #[case::without_a_flag_the_defaults_are_html_and_a_committed_file(
        None,
        None,
        [
            "Run `sofi gen` to write src/lit.rs.",
            "Put `import_map()` in the page head, before the module scripts.",
            VENDOR
        ]
    )]
    fn an_init_with_a_package_adds_it(
        #[case] backend: Option<Backend>,
        #[case] output: Option<&str>,
        #[case] tail: [&str; 3],
    ) -> Fallible {
        let flags = Init { backend, output: output.map(PathBuf::from), ..init("lit@^3")? };

        let round = run(flags, &responses(PackageKind::Library, &[])?, Verbosity::Normal);

        let report = round_report(round).ok_or("asked or failed")?;
        assert_eq!(report.lines.iter().skip(3).map(String::as_str).collect::<Vec<_>>(), tail);
        Ok(())
    }

    #[test]
    fn an_init_with_a_script_adds_it_and_says_how_to_vendor_it() -> Fallible {
        let round = run(init("lit@^3")?, &responses(PackageKind::Script, &[])?, Verbosity::Normal);

        let report = round_report(round).ok_or("asked or failed")?;
        assert_eq!(report.lines.last().map(String::as_str), Some(VENDOR));
        Ok(())
    }

    #[test]
    fn an_init_over_an_entry_keeps_the_flags_it_was_not_given() -> Fallible {
        let config = "[dependencies]\nlit = { version = \"^3\", backend = \"maud\", output = \"src/ui.rs\" }\n\n[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let round = run(
            init("lit@^3")?,
            &responses(PackageKind::Library, &[("sofi.toml", config)])?,
            Verbosity::Normal,
        );

        let report = round_report(round).ok_or("asked or failed")?;
        let new_build_script =
            report.changes.written_bytes(Path::new("sofi.toml")).ok_or("no config written")?;
        assert!(
            String::from_utf8(new_build_script.to_vec())?
                .contains(r#"lit = { version = "^3", backend = "maud", output = "src/ui.rs" }"#)
        );
        Ok(())
    }

    #[test]
    fn a_bare_name_is_the_folder_beside_the_config_file_when_it_is_one() -> Fallible {
        let manifest = r#"{"name":"acme-ui","customElements":"custom-elements.json"}"#;
        let responses = responses(PackageKind::Library, &[("kit/package.json", manifest)])?;

        let round = run(init("kit")?, &responses, Verbosity::Normal);

        let report = round_report(round).ok_or("asked or failed")?;
        assert!(report.lines.contains(&"Run `sofi gen` to write src/acme_ui.rs.".to_owned()));
        Ok(())
    }

    #[test]
    fn build_script_uses_the_facade_version_supplied_by_the_shell() {
        let flags = Init { build_rs: true, ..init("lit@^3").unwrap() };
        let answers =
            responses(PackageKind::Library, &[("build.rs", ""), ("Cargo.toml", "")]).unwrap();
        let (requests, _) =
            pending_requests(run(flags.clone(), &answers, Verbosity::Normal)).unwrap();
        assert!(requests.contains(&crate::Request::SofiVersion));

        let answers = Responses { sofi_version: Some("7.8.9"), ..answers };
        let report = round_report(run(flags, &answers, Verbosity::Normal)).unwrap();
        let bytes = report.changes.written_bytes(Path::new("Cargo.toml")).unwrap();
        let doc = core::str::from_utf8(bytes).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(doc["build-dependencies"]["sofi"]["version"].as_str(), Some("7.8.9"));
    }

    #[test]
    fn build_script_rejects_an_undiscoverable_config_before_adding() -> Fallible {
        let flags = Init { build_rs: true, config: "ui.toml".into(), ..init("lit@^3")? };
        let answers = Responses {
            sofi_version: Some("7.8.9"),
            ..responses(PackageKind::Library, &[("build.rs", "")])?
        };
        let error = round_error(run(flags, &answers, Verbosity::Normal)).ok_or("did not fail")?;
        assert_eq!(miette::Diagnostic::code(&error).ok_or("missing code")?.to_string(), "SOFI0918");
        Ok(())
    }

    #[rstest]
    #[case::percent_encoded_traversal("./a/%2f../custom-elements.json")]
    #[case::uppercase_encoded_traversal("./a/%2F../custom-elements.json")]
    #[case::node_modules("./node_modules/evil/custom-elements.json")]
    #[case::encoded_node_modules("./%6eode_modules/evil/custom-elements.json")]
    fn a_build_script_rejects_unsafe_custom_elements_targets(
        #[case] custom_elements: &str,
    ) -> Fallible {
        let package_json = format!(r#"{{"name":"acme-ui","customElements":"{custom_elements}"}}"#);
        let answers = Responses {
            read: sofi_toml_only([
                found("kit/package.json", &package_json),
                ("build.rs".into(), Ok(File::Missing { path: "build.rs".into() })),
            ]),
            ..Responses::default()
        };
        let flags = Init { build_rs: true, ..init("kit")? };

        let error = round_error(run(flags, &answers, Verbosity::Normal)).ok_or("did not fail")?;
        assert_eq!(error.to_string(), "cannot add the library");
        assert_eq!(
            core::error::Error::source(&error).ok_or("no source")?.to_string(),
            "kit/package.json has no customElements field inside the package"
        );
        Ok(())
    }
}

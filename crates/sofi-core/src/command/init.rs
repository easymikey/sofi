//! `sofi init`: project defaults and initial component library selection.

use std::path::{Path, PathBuf};

use sofi_types::{codegen::Backend, package_name::PackageName, registry_url::RegistryUrl};

use crate::{
    command::{
        Command,
        add::{self, Add, InitInstructions, Spec},
        scaffold,
    },
    config::{ConfigEntries, default_output, rust_name},
    error,
    file::{self, File, Paths},
    plan::{Plan, Project, answer::Read, stage::Loaded},
    report::{Format, Report},
};

/// Adds what the arguments name with the flags' choices, or their defaults.
#[derive(Debug, Clone)]
pub struct Init {
    /// `name`, `name@range` or a library folder
    pub spec: Spec,
    /// What the generated code plugs into [default for new configs: maud]
    pub backend: Option<Backend>,
    /// Where the generated code is written.
    pub output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file
    pub registry: Option<RegistryUrl>,
    /// Let build.rs regenerate the code.
    pub build_rs: bool,
    /// Configure `[vendor]` directory in `sofi.toml`
    pub vendor: Option<PathBuf>,
    /// The config file to write; created when missing
    pub config: PathBuf,
    /// The cache to fill; for tests.
    pub cache: Option<PathBuf>,
}

/// Why `sofi init` cannot go on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The existing Cargo manifest is not TOML.
    #[error("cannot scaffold build.rs: invalid TOML in Cargo.toml")]
    Manifest(#[source] Box<toml_edit::TomlError>),
    /// A scalar or array blocks the build dependencies table.
    #[error("cannot scaffold build.rs: build-dependencies is not a table")]
    BuildDependencies,
    /// The build dependency is neither a string nor a table.
    #[error("cannot scaffold build.rs: build-dependencies.sofi is not a dependency")]
    Dependency,
    /// Another package uses the name required by the generated build script.
    #[error("cannot scaffold build.rs: build-dependencies.sofi names another package")]
    Alias,
    /// The build feature cannot be appended to the existing settings.
    #[error("cannot scaffold build.rs: dependency features is not an array")]
    Features,
    /// The generated build script would not discover this configuration.
    #[error("cannot scaffold build.rs: use Cargo.toml or sofi.toml beside build.rs")]
    ConfigName,
}

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Manifest(_) => Details::coded("SOFI0913"),
            Self::BuildDependencies => Details::coded("SOFI0914"),
            Self::Dependency => Details::coded("SOFI0915"),
            Self::Alias => Details::coded("SOFI0916"),
            Self::Features => Details::coded("SOFI0917"),
            Self::ConfigName => Details::coded("SOFI0918"),
        }
    }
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
        project
            .ready(LibraryLookup(self))
            .read()
            .try_map(GenerationSetup::from_package)
            .and_then(plan_generation)
    }
}

/// Looks up a local package before choosing how to generate its bindings.
#[derive(Debug)]
struct LibraryLookup(Init);

impl Paths for LibraryLookup {
    fn paths(&self) -> Vec<PathBuf> {
        let flags = &self.0;
        flags.spec.package_json(flags.dir()).into_iter().collect()
    }
}

fn plan_generation(setup: GenerationSetup, plan: Plan<'_, (), Loaded>) -> Plan<'_, Report> {
    if !setup.flags.build_rs {
        return plan.map(|()| setup.for_committed_module()).then::<Add>();
    }
    plan.sofi_version()
        .and_then(|version, rest| {
            rest.map(|()| setup)
                .read()
                .try_map(ScriptLookup::from_manifest)
                .read()
                .try_map(|read| ScriptLookup::for_build_script(read, version))
        })
        .then::<Add>()
}

/// The name of what `spec` adds; `file` is the package.json
/// it may name, and a bare name is a folder when it is one, as for `sofi add`.
fn library_name(spec: &Spec, file: Option<File>) -> Result<PackageName, error::Error> {
    match (spec, file) {
        (Spec::Path(dir), file) => local_library_name(dir, file),
        (Spec::Registry(name, None), Some(file @ File::Found { .. })) => {
            local_library_name(name.as_str(), Some(file))
        }
        (Spec::Registry(name, _), _) => Ok(name.clone()),
    }
}

/// Validates the local manifest target before requesting any project edits.
fn local_library_name(dir: &str, file: Option<File>) -> Result<PackageName, error::Error> {
    let missing = File::Missing { path: Path::new(dir).join("package.json") };
    let (path, text) = file.unwrap_or(missing).into_text()?;
    let package = add::package_json(&path, &text)?;
    let name = add::manifest_library_name(&path, &package)?.clone();
    package.custom_elements_target().ok_or(add::Error::NoCustomElements { path })?;
    Ok(name)
}

/// The library to configure.
#[derive(Debug)]
struct GenerationSetup {
    flags: Init,
    name: PackageName,
}

impl GenerationSetup {
    fn from_package(read: Read<LibraryLookup>) -> Result<Self, error::Error> {
        let (LibraryLookup(flags), files) = read.into_parts();
        let name = library_name(&flags.spec, files.into_iter().next())?;
        Ok(Self { flags, name })
    }

    /// `sofi add` with the flags as given, which decides the defaults, and what
    /// `instructions` adds to the report for the chosen use.
    fn add(self, instructions: InitInstructions) -> Add {
        let init = self.flags;
        Add {
            spec: init.spec,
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
        let output = self.flags.output.clone().unwrap_or_else(|| default_output(&self.name));
        let vendor = match self.flags.vendor {
            Some(_) => VendorSetup::Configured,
            None => VendorSetup::Missing,
        };
        let instructions = committed_module_instructions(output, vendor);
        self.add(instructions)
    }
}

/// Cargo may point outside the project. Only auto-create the conventional script.
#[derive(Debug)]
struct ScriptLookup {
    setup: GenerationSetup,
    cargo: Option<(PathBuf, String)>,
    action: BuildScriptAction,
}

impl ScriptLookup {
    fn from_manifest(read: Read<GenerationSetup>) -> Result<Self, error::Error> {
        let (setup, files) = read.into_parts();
        let init = &setup.flags;
        matches!(
            init.config.file_name().and_then(|n| n.to_str()),
            Some("sofi.toml" | "Cargo.toml")
        )
        .then_some(())
        .ok_or(Error::ConfigName)?;
        let cargo = match files.into_iter().next() {
            Some(file @ File::Found { .. }) => Some(file.into_text()?),
            Some(File::Missing { .. }) | None => None,
        };
        let action = script_action(init.dir(), cargo.as_ref().map(|(_, text)| text.as_str()))?;
        Ok(Self { setup, cargo, action })
    }

    fn for_build_script(read: Read<Self>, version: &'static str) -> Result<Add, error::Error> {
        let (Self { setup, cargo, action }, files) = read.into_parts();
        let build_rs = match (action, files.into_iter().next()) {
            (BuildScriptAction::Create(path), None) => Err(file::Error::Missing { path }),
            (_, Some(File::Found { path, .. })) => Ok(BuildScriptAction::Suggest(path)),
            (action, _) => Ok(action),
        }?;
        Ok(setup.add(InitInstructions::BuildScript { version, build_rs, cargo }))
    }
}

impl Paths for ScriptLookup {
    fn paths(&self) -> Vec<PathBuf> {
        match &self.action {
            BuildScriptAction::Create(path) => vec![path.clone()],
            BuildScriptAction::Suggest(_) | BuildScriptAction::Disabled(_) => Vec::new(),
        }
    }
}

fn script_action(dir: &Path, manifest: Option<&str>) -> Result<BuildScriptAction, Error> {
    let doc = manifest
        .unwrap_or_default()
        .parse::<toml_edit::DocumentMut>()
        .map_err(|source| Error::Manifest(Box::new(source)))?;
    let build = doc.get("package").and_then(|package| package.get("build"));
    let default = dir.join("build.rs");
    if build.and_then(toml_edit::Item::as_bool) == Some(false) {
        return Ok(BuildScriptAction::Disabled(default));
    }
    if let Some(path) = build.and_then(toml_edit::Item::as_str)
        && !matches!(path, "build.rs" | "./build.rs")
    {
        return Ok(BuildScriptAction::Suggest(dir.join(path)));
    }
    Ok(BuildScriptAction::Create(default))
}

#[derive(Debug, Clone)]
pub(in crate::command) enum BuildScriptAction {
    Create(PathBuf),
    Suggest(PathBuf),
    Disabled(PathBuf),
}

pub(in crate::command) fn build_script_hints(
    build_rs: BuildScriptAction,
    name: &PackageName,
    entries: &ConfigEntries,
    suggested_version: Option<&str>,
) -> (Vec<String>, Option<(PathBuf, Vec<u8>)>) {
    let snippet = include_str!("init/build.rs");
    let (steps, script) = match build_rs {
        BuildScriptAction::Disabled(path) => {
            let notice = "Cargo build scripts are disabled. Remove `build = false` from [package] in Cargo.toml before using this script.";
            let steps = core::iter::once(notice.to_owned())
                .chain(build_script_instructions(&path, snippet))
                .collect();
            (steps, None)
        }
        BuildScriptAction::Suggest(path) => (build_script_instructions(&path, snippet), None),
        BuildScriptAction::Create(path) => (Vec::new(), Some((path, snippet.as_bytes().to_vec()))),
    };
    let build = &entries.build;
    let fallback = build.backend.unwrap_or_default();
    let backend = entries
        .dependencies
        .get(name)
        .map(|entry| scaffold::library_backend(entry, fallback))
        .unwrap_or(fallback);
    let module = build.module.as_deref().unwrap_or("ui.rs");
    let binding_mode = if backend == Backend::Maud
        && module == "ui.rs"
        && entries.dependencies.iter().all(|(other, entry)| {
            other == name || scaffold::library_backend(entry, fallback) != Backend::Maud
        }) {
        BindingMode::Automatic
    } else {
        BindingMode::Manual
    };
    let include = match binding_mode {
        BindingMode::Automatic => {
            "Put `sofi::ui!();` and `use ui::prelude::*;` at the crate root.".to_owned()
        }
        BindingMode::Manual => {
            let file = module.escape_default();
            format!(r#"Put `include!(concat!(env!("OUT_DIR"), "/{file}"));` in mod ui."#)
        }
    };
    let serve = "Place `ui::bundle_head_markup()` in the head. Serve ui::ASSETS_DIR or call sofi::build::sync_used_bundle_axum() in build.rs and merge ui::assets_router(). Daily builds need only Cargo.";
    let binding = (backend == Backend::Maud).then(|| typed_binding_hint(name, binding_mode));
    let hints = steps
        .into_iter()
        .chain(suggested_version.map(|version| missing_manifest_hint(entries, version)))
        .chain([include])
        .chain(binding)
        .chain([serve.to_owned()])
        .collect();
    (hints, script)
}

#[derive(Clone, Copy)]
enum BindingMode {
    Automatic,
    Manual,
}

fn typed_binding_hint(name: &str, binding_mode: BindingMode) -> String {
    let usage = match binding_mode {
        BindingMode::Automatic => "Render with `html!`.".to_owned(),
        BindingMode::Manual => {
            let name = name.trim_start_matches('@');
            let module = rust_name(&format!("lib_{name}"));
            format!(
                "Inside mod ui add `sofi::bind_maud!(crate::ui::{module});`, then render with `ui::html!`."
            )
        }
    };
    format!(
        "For typed Maud templates, enable `maud` on `sofi` in [build-dependencies]. \
         In [dependencies], use `sofi` from the same source with its default features \
         and add `maud = \"0.27\"`. {usage}"
    )
}

fn missing_manifest_hint(entries: &ConfigEntries, version: &str) -> String {
    let features = scaffold::build_features(entries).collect::<toml_edit::Array>();
    format!(
        "When creating Cargo.toml, add to [build-dependencies]: sofi = {{ version = \"={version}\", default-features = false, features = {features} }}"
    )
}

/// Inspect Cargo before requesting a script read.
impl Paths for GenerationSetup {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.flags.dir().join("Cargo.toml")]
    }
}

#[derive(Clone, Copy)]
enum VendorSetup {
    Configured,
    Missing,
}

/// Instructions for `sofi add` / `sofi init` when generating a committed module.
fn committed_module_instructions(output: PathBuf, vendor: VendorSetup) -> InitInstructions {
    match vendor {
        VendorSetup::Configured => {
            InitInstructions::CommittedModule { generate: None, next: SYNC_HINT }
        }
        VendorSetup::Missing => {
            InitInstructions::CommittedModule { generate: Some(output), next: VENDOR }
        }
    }
}

/// `path` as the lines of `sofi init` show it.
fn display_path(path: &Path) -> String {
    path.display().to_string().trim_start_matches("./").to_owned()
}

/// The lines that put `snippet` into the build.rs at `path`.
fn build_script_instructions(path: &Path, snippet: &str) -> Vec<String> {
    core::iter::once(format!("Add to {}:", display_path(path)))
        .chain(snippet.lines().map(|line| format!("    {line}")))
        .collect()
}

/// The line about the import map of the backend.
pub(in crate::command) fn import_map_instruction(backend: Backend) -> String {
    let call = match backend {
        Backend::Maud => "import_map_markup()",
        Backend::Html | Backend::Dioxus | Backend::Leptos => "import_map()",
    };
    format!("Put `{call}` in the page head, before the module scripts.")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use rstest::rstest;
    use sofi_types::{
        codegen::Backend,
        package_name::{PackageId, PackageName},
        range::{ParseError, Version},
        registry_url::RegistryUrl,
    };

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::init::{BindingMode, Init, VENDOR, typed_binding_hint},
        event::Verbosity,
        exchange::{Request, Responses},
        fetch::{FetchOutcome, FetchStatus, Package, PackageKind, TarballChangePolicy},
        file::{self, File},
        npmrc::{Registry, Tokens},
        secret::Text,
    };

    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

    #[test]
    fn build_script_hint_keeps_an_already_prefixed_module_valid() {
        assert!(typed_binding_hint("type", BindingMode::Manual).contains("crate::ui::lib_type"));
    }

    fn init(spec: &str) -> Result<Init, ParseError> {
        Ok(Init {
            spec: spec.parse()?,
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
    fn responses(kind: PackageKind, files: &[(&str, &str)]) -> TestResult<Responses> {
        let registry = Registry::new(RegistryUrl::npmjs(), Tokens::default());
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
    #[case::without_a_flag_the_defaults_are_maud_and_a_committed_file(
        None,
        None,
        [
            "Run `sofi gen` to write src/lit.rs.",
            "Put `import_map_markup()` in the page head, before the module scripts.",
            VENDOR
        ]
    )]
    fn an_init_with_a_package_adds_it(
        #[case] backend: Option<Backend>,
        #[case] output: Option<&str>,
        #[case] tail: [&str; 3],
    ) -> TestResult {
        let flags = Init { backend, output: output.map(PathBuf::from), ..init("lit@^3")? };

        let round = run(flags, &responses(PackageKind::Library, &[])?, Verbosity::Normal);

        let report = round_report(round).ok_or("asked or failed")?;
        assert_eq!(report.lines.iter().skip(3).map(String::as_str).collect::<Vec<_>>(), tail);
        Ok(())
    }

    #[test]
    fn an_init_with_a_script_adds_it_and_says_how_to_vendor_it() -> TestResult {
        let round = run(init("lit@^3")?, &responses(PackageKind::Script, &[])?, Verbosity::Normal);

        let report = round_report(round).ok_or("asked or failed")?;
        assert_eq!(report.lines.last().map(String::as_str), Some(VENDOR));
        Ok(())
    }

    #[test]
    fn an_init_over_an_entry_keeps_the_flags_it_was_not_given() -> TestResult {
        let config = "[dependencies]\nlit = { version = \"^3\", backend = \"maud\", output = \"src/ui.rs\" }\n\n[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let round = run(
            init("lit@^3")?,
            &responses(PackageKind::Library, &[("sofi.toml", config)])?,
            Verbosity::Normal,
        );

        let report = round_report(round).ok_or("asked or failed")?;
        assert!(report.lines.contains(&"Run `sofi gen` to write src/ui.rs.".to_owned()));
        let new_build_script =
            report.changes.written_bytes(Path::new("sofi.toml")).ok_or("no config written")?;
        assert!(
            String::from_utf8(new_build_script.to_vec())?
                .contains(r#"lit = { version = "^3", backend = "maud", output = "src/ui.rs" }"#)
        );
        Ok(())
    }

    #[test]
    fn a_bare_name_is_the_folder_beside_the_config_file_when_it_is_one() -> TestResult {
        let manifest = r#"{"name":"acme-ui","customElements":"custom-elements.json"}"#;
        let responses = responses(PackageKind::Library, &[("kit/package.json", manifest)])?;

        let round = run(init("kit")?, &responses, Verbosity::Normal);

        let report = round_report(round).ok_or("asked or failed")?;
        assert!(report.lines.contains(&"Run `sofi gen` to write src/acme_ui.rs.".to_owned()));
        Ok(())
    }

    #[rstest]
    #[case::custom("'tools/generate.rs'", "Add to tools/generate.rs:")]
    #[case::disabled("false", "Remove `build = false`")]
    fn cargo_script_overrides_are_preserved_and_explained(
        #[case] setting: &str,
        #[case] advice: &str,
    ) -> TestResult {
        let flags = Init { build_rs: true, backend: Some(Backend::Maud), ..init("lit@^3")? };
        let manifest = format!(
            "[package]\nbuild = {setting}\n[package.metadata.sofi.build]\nmodule = 'widgets.rs'\n"
        );
        let answers = Responses {
            sofi_version: Some("7.8.9"),
            ..responses(PackageKind::Library, &[("Cargo.toml", &manifest), ("sofi.lock", "")])?
        };
        let report =
            round_report(run(flags, &answers, Verbosity::Normal)).ok_or("asked or failed")?;
        let bytes = report.changes.written_bytes(Path::new("Cargo.toml")).ok_or("no manifest")?;
        assert!(core::str::from_utf8(bytes)?.contains(&format!("build = {setting}")));
        assert!(report.changes.written_bytes(Path::new("build.rs")).is_none());
        assert!(report.changes.written_bytes(Path::new("tools/generate.rs")).is_none());
        assert!(report.lines.iter().any(|line| line.contains(advice)));
        assert!(report.lines.iter().any(|line| line.contains(r#"env!("OUT_DIR"), "/widgets.rs""#)));
        assert!(
            report.lines.iter().any(|line| line.contains("sofi::bind_maud!(crate::ui::lib_lit)"))
        );
        assert!(report.lines.iter().all(|line| !line.contains("/ui.rs")));
        Ok(())
    }

    #[rstest]
    #[case::inferred("", "", Backend::Maud)]
    #[case::html_helper("[build]\nbackend = 'html'\n", "", Backend::Maud)]
    #[case::maud_helper("[build]\nbackend = 'maud'\n", "", Backend::Html)]
    #[case::two_schemas(
        "[build]\nbackend = 'maud'\n",
        "ui = { path = 'ui', backend = 'maud' }",
        Backend::Maud
    )]
    #[case::other_library(
        "[build]\nbackend = 'html'\n",
        "ui = { path = 'ui', backend = 'maud' }",
        Backend::Html
    )]
    fn repeat_init_keeps_maud_build_support(
        #[case] build: &str,
        #[case] other: &str,
        #[case] backend: Backend,
    ) -> TestResult {
        let config = format!(
            "{build}[dependencies]\nlit = {{ version = '^3', output = 'lit.rs' }}\n{other}\n"
        );
        let flags = Init { build_rs: true, backend: Some(backend), ..init("lit@^3")? };
        let answers = Responses {
            sofi_version: Some("7.8.9"),
            ..responses(
                PackageKind::Library,
                &[
                    ("sofi.toml", &config),
                    ("build.rs", ""),
                    ("Cargo.toml", ""),
                    ("ui/package.json", r#"{"name":"ui","customElements":"elements.json"}"#),
                ],
            )?
        };
        let report =
            round_report(run(flags, &answers, Verbosity::Normal)).ok_or("asked or failed")?;
        let bytes = report.changes.written_bytes(Path::new("Cargo.toml")).ok_or("no manifest")?;
        let doc = core::str::from_utf8(bytes)?.parse::<toml_edit::DocumentMut>()?;
        let features =
            doc["build-dependencies"]["sofi"]["features"].as_array().ok_or("no features")?;
        assert!(features.iter().any(|feature| feature.as_str() == Some("maud")));
        assert_eq!(
            report.lines.iter().any(|line| line.contains("sofi::ui!();")),
            backend == Backend::Maud && other.is_empty()
        );
        assert_eq!(
            report.lines.iter().any(|line| line.contains("bind_maud!")),
            backend == Backend::Maud && !other.is_empty()
        );
        Ok(())
    }

    #[test]
    fn build_script_uses_the_facade_version_supplied_by_the_shell() {
        let flags = Init { build_rs: true, ..init("lit@^3").unwrap() };
        let answers =
            responses(PackageKind::Library, &[("build.rs", ""), ("Cargo.toml", "")]).unwrap();
        let (requests, _) =
            pending_requests(run(flags.clone(), &answers, Verbosity::Normal)).unwrap();
        assert!(requests.contains(&Request::SofiVersion));

        let answers = Responses { sofi_version: Some("7.8.9"), ..answers };
        let report = round_report(run(flags, &answers, Verbosity::Normal)).unwrap();
        let bytes = report.changes.written_bytes(Path::new("Cargo.toml")).unwrap();
        let doc = core::str::from_utf8(bytes).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(doc["build-dependencies"]["sofi"]["version"].as_str(), Some("=7.8.9"));
    }

    #[test]
    fn build_script_rejects_an_undiscoverable_config_before_adding() -> TestResult {
        let flags = Init { build_rs: true, config: "ui.toml".into(), ..init("lit@^3")? };
        let answers = Responses {
            sofi_version: Some("7.8.9"),
            ..responses(PackageKind::Library, &[("build.rs", "")])?
        };
        let error = round_error(run(flags, &answers, Verbosity::Normal)).ok_or("did not fail")?;
        assert_eq!(crate::diagnostics::Diagnostic::code(&error).ok_or("missing code")?, "SOFI0918");
        Ok(())
    }

    #[rstest]
    #[case::percent_encoded_traversal("./a/%2f../custom-elements.json")]
    #[case::uppercase_encoded_traversal("./a/%2F../custom-elements.json")]
    #[case::node_modules("./node_modules/evil/custom-elements.json")]
    #[case::encoded_node_modules("./%6eode_modules/evil/custom-elements.json")]
    fn a_build_script_rejects_unsafe_custom_elements_targets(
        #[case] custom_elements: &str,
    ) -> TestResult {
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

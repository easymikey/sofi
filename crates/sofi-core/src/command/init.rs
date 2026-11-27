//! `sofi init`: the flags and defaults of what to add and how to use it, then `sofi add`.

use std::path::{Component, Path, PathBuf};

use crate::{
    codegen::Backend,
    command::{
        Command,
        add::{self, Add, After, Code, Spec, parse_spec},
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
    #[arg(long, value_name = "URL", value_parser = |url: &str| RegistryUrl::try_from(url))]
    pub registry: Option<RegistryUrl>,
    /// Let build.rs regenerate the code.
    #[arg(long, help = "Let build.rs regenerate the code [default: commit the generated file]")]
    pub build_rs: bool,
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
    /// `--build-rs` with a package of a registry: build.rs names its manifest by path.
    #[error("build.rs can only generate from a library folder")]
    #[diagnostic(help("run sofi init {name}"))]
    BuildRsRegistry {
        /// The package.
        name: PackageName,
    },
}

/// How the project uses the generated code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// `build.rs` regenerates it.
    BuildRs,
    /// The generated file is committed.
    Commit,
}

/// What `sofi init` says last: the command that follows.
const VENDOR: &str =
    "Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.";

impl Init {
    /// The use the flags ask for: the committed file unless `--build-rs`.
    const fn usage(&self) -> Use {
        // A one-field tuple: `match_bool` refuses a `bool` match, and `if` is a nested block.
        match (self.build_rs,) {
            (true,) => Use::BuildRs,
            (false,) => Use::Commit,
        }
    }

    /// The directory of the config file.
    fn dir(&self) -> &Path {
        self.config.parent().unwrap_or_else(|| Path::new(""))
    }
}

impl Command for Init {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        added(
            project
                .ready(self) //                                pure:   the flags
                .map(Chosen::of), //                           pure:   the spec
        )
    }
}

/// What to add is settled.
#[derive(Debug)]
struct Chosen {
    init: Init,
    spec: Spec,
}

impl Chosen {
    fn of(init: Init) -> Self {
        Self { spec: init.spec.clone(), init }
    }
}

/// The package.json of a library folder is read for its name.
impl Paths for Chosen {
    fn paths(&self) -> Vec<PathBuf> {
        self.spec.package_json(self.init.dir()).into_iter().collect()
    }
}

/// The plan from the library to the report: how it is used and where the
/// code goes from the flags or their defaults, then `sofi add` with the lines
/// for that use.
fn added<S>(plan: Plan<'_, Chosen, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.read() //                                     effect: the folder's package.json
        .try_map(Known::of) //                         pure:   its name
        .map(Backed::of) //                            pure:   the backend of the flag, or html
        .and_then(|backed, plan| match backed.known.chosen.init.usage() {
            Use::Commit => committed(plan.map(|()| backed)),
            Use::BuildRs => built(plan.map(|()| backed)),
        })
}

/// The name of the library to add.
#[derive(Debug)]
struct Known {
    chosen: Chosen,
    name: PackageName,
    /// The library's manifest, as build.rs names it; a package has none.
    manifest: Option<PathBuf>,
}

impl Known {
    fn of(read: Read<Chosen>) -> Result<Self, error::Error> {
        let (chosen, files) = read.into_parts();
        let (name, manifest) = named(&chosen, files.into_iter().next())?;
        Ok(Self { chosen, name, manifest })
    }
}

/// The name and the manifest of what `chosen` adds; `file` is the package.json
/// it may name, and a bare name is a folder when it is one, as for `sofi add`.
fn named(
    chosen: &Chosen,
    file: Option<File>,
) -> Result<(PackageName, Option<PathBuf>), error::Error> {
    match (&chosen.spec, file) {
        (Spec::Path(dir), file) => library(dir, file),
        (Spec::Registry(name, None), Some(file)) if matches!(file, File::Found { .. }) => {
            library(name.as_str(), Some(file))
        }
        (Spec::Registry(name, _), _) => (chosen.init.usage() != Use::BuildRs)
            .then(|| (name.clone(), None))
            .ok_or_else(|| Error::BuildRsRegistry { name: name.clone() }.into()),
    }
}

/// The name and the manifest of the library in `dir`, from its package.json; a
/// package has no manifest, and build.rs cannot use it.
fn library(dir: &str, file: Option<File>) -> Result<(PackageName, Option<PathBuf>), error::Error> {
    let missing = File::Missing { path: Path::new(dir).join("package.json") };
    let (path, text) = file.unwrap_or(missing).found()?;
    let package = add::package_json(&path, &text)?;
    let name = add::typed_name(&path, &package)?.clone();
    let manifest =
        package.custom_elements.as_deref().and_then(|field| package_file(Path::new(dir), field));
    Ok((name, manifest))
}

// shortcut: the generator's `package_file` also refuses `%2F` and `node_modules` segments;
// here the run of build.rs refuses them, so share it when the core may name the generator.
/// `field` of a package.json inside `dir`, or none when it leaves the package.
fn package_file(dir: &Path, field: &str) -> Option<PathBuf> {
    let rest = field.strip_prefix("./").unwrap_or(field);
    let inside = Path::new(rest).components().all(|part| matches!(part, Component::Normal(_)));
    inside.then(|| dir.join(rest))
}

/// The library and the backend it generates for.
#[derive(Debug)]
struct Backed {
    known: Known,
    backend: Backend,
}

impl Backed {
    fn of(known: Known) -> Self {
        let backend = known.chosen.init.backend.unwrap_or_default();
        Self { known, backend }
    }

    /// `sofi add` with the flags as given, which decides the defaults, and what
    /// `after` says and writes when it is done.
    fn add(self, after: After) -> Add {
        let Chosen { init, spec } = self.known.chosen;
        Add {
            spec,
            backend: init.backend,
            output: init.output,
            registry: init.registry,
            config: init.config,
            format: Format::Text,
            accept_tarball_change: false,
            cache: init.cache,
            after,
        }
    }

    /// `sofi add` for a committed file: the lines say what runs next.
    fn committed(self) -> Add {
        let output = self
            .known
            .chosen
            .init
            .output
            .clone()
            .unwrap_or_else(|| default_output(&self.known.name));
        let library = vec![
            format!("Run `sofi gen` to write {}.", output.display()),
            head(self.backend),
            VENDOR.to_owned(),
        ];
        let after =
            After { library, script: vec![VENDOR.to_owned()], file: None, code: Code::Committed };
        self.add(after)
    }

    /// `sofi add` for build.rs: written when the project has none, else
    /// the lines to add to it; `read` holds the build.rs of the project.
    fn built(read: Read<Self>) -> Result<Add, error::Error> {
        let (backed, files) = read.into_parts();
        let build_rs = files.into_iter().next().ok_or_else(|| backed.build_rs_missing())?;
        let manifest =
            backed.known.manifest.clone().ok_or_else(|| add::Error::NoCustomElements {
                path: backed.known.chosen.paths().into_iter().next().unwrap_or_default(),
            })?;
        let module = backed.backend.name();
        let snippet = format!(
            "fn main() -> Result<(), sofi::Errors> {{\n    sofi::{module}::build({:?})\n}}\n",
            manifest.display().to_string()
        );
        let (steps, file) = match build_rs {
            File::Found { path, .. } => (to_add(&path, &snippet), None),
            File::Missing { path } => written(path, snippet),
        };
        let features = features(backed.backend);
        let cargo = format!(
            "Add to [build-dependencies] in Cargo.toml: sofi = {{ version = \"{}\", default-features = false{features} }}",
            env!("CARGO_PKG_VERSION")
        );
        let include = r#"Put `include!(concat!(env!("OUT_DIR"), "/elements.rs"));` in the module that uses the elements."#;
        let library = steps
            .into_iter()
            .chain([cargo, include.to_owned(), head(backed.backend), VENDOR.to_owned()])
            .collect();
        Ok(backed.add(After { library, script: Vec::new(), file, code: Code::Built }))
    }

    fn build_rs_missing(&self) -> file::Error {
        file::Error::Missing { path: self.known.chosen.init.dir().join("build.rs") }
    }
}

/// build.rs is the one file of the project that is read.
impl Paths for Backed {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.known.chosen.init.dir().join("build.rs")]
    }
}

/// `path` as the lines of `sofi init` show it.
fn shown(path: &Path) -> String {
    path.display().to_string().trim_start_matches("./").to_owned()
}

/// The features of `sofi` the backend needs in Cargo.toml.
fn features(backend: Backend) -> String {
    match backend {
        Backend::Html => String::new(),
        Backend::Maud | Backend::Dioxus | Backend::Leptos => {
            format!(", features = [\"{}\"]", backend.name())
        }
    }
}

/// No line, and the file: the shell tells each file it writes.
fn written(path: PathBuf, snippet: String) -> (Vec<String>, Option<(PathBuf, Vec<u8>)>) {
    (Vec::new(), Some((path, snippet.into_bytes())))
}

/// The lines that put `snippet` into the build.rs at `path`.
fn to_add(path: &Path, snippet: &str) -> Vec<String> {
    core::iter::once(format!("Add to {}:", shown(path)))
        .chain(snippet.lines().map(|line| format!("    {line}")))
        .collect()
}

/// The line about the import map of the backend.
fn head(backend: Backend) -> String {
    let call = match backend {
        Backend::Maud => "import_map_markup()",
        Backend::Html | Backend::Dioxus | Backend::Leptos => "import_map()",
    };
    format!("Put `{call}` in the page head, before the module scripts.")
}

/// The library goes into the config as a committed file.
fn committed<S>(plan: Plan<'_, Backed, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.map(Backed::committed) //                         pure:   Backed -> Add
        .then::<Add>() //                                  the plan of `sofi add`, to its report
}

/// The library goes into the config for build.rs, which is written or told.
fn built<S>(plan: Plan<'_, Backed, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.read() //                                         effect: build.rs
        .try_map(Backed::built) //                         pure:   Read<Backed> -> Add
        .then::<Add>() //                                  the plan of `sofi add`, to its report
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::{
        cli::{failed, reported, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Responses},
        fetch::{Fresh, Kind, Package, Tarball, Unpacked},
        package_name::PackageId,
        range::{ParseError, Version},
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

    fn init(spec: &str) -> Result<Init, ParseError> {
        Ok(Init {
            spec: parse_spec(spec)?,
            backend: None,
            output: None,
            registry: None,
            build_rs: false,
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
        kind: Kind,
        files: &[(&str, &str)],
    ) -> Result<Responses, Box<dyn core::error::Error>> {
        let registry =
            Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
        let name = "lit".parse::<PackageName>()?;
        let package = Package {
            id: PackageId { name: name.clone(), version: Version::parse("3.0.0")? },
            registry: registry.clone(),
            integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?,
        };
        let unpacked = Unpacked { fresh: Fresh::Downloaded, kind };
        let missing = ("sofi.toml".into(), Ok(File::Missing { path: "sofi.toml".into() }));
        let found = files.iter().map(|(path, text)| found(path, text));
        Ok(Responses {
            read: sofi_toml_only([missing].into_iter().chain(found)),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, registry), Ok(LIT.to_owned()))].into_iter().collect(),
            fetch: [((package, Tarball::Refuse), Ok(unpacked))].into_iter().collect(),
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

        let round = run(flags, &responses(Kind::Library, &[])?, Verbosity::Normal);

        let report = reported(round).ok_or("asked or failed")?;
        assert_eq!(report.lines.iter().skip(3).map(String::as_str).collect::<Vec<_>>(), tail);
        Ok(())
    }

    #[test]
    fn an_init_with_a_script_adds_it_and_says_how_to_vendor_it() -> Fallible {
        let round = run(init("lit@^3")?, &responses(Kind::Script, &[])?, Verbosity::Normal);

        let report = reported(round).ok_or("asked or failed")?;
        assert_eq!(report.lines.last().map(String::as_str), Some(VENDOR));
        Ok(())
    }

    #[test]
    fn an_init_over_an_entry_keeps_the_flags_it_was_not_given() -> Fallible {
        let config = "[dependencies]\nlit = { version = \"^3\", backend = \"maud\", output = \"src/ui.rs\" }\n\n[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let round = run(
            init("lit@^3")?,
            &responses(Kind::Library, &[("sofi.toml", config)])?,
            Verbosity::Normal,
        );

        let report = reported(round).ok_or("asked or failed")?;
        let (written, _) = report.files.get(Path::new("sofi.toml")).ok_or("no config written")?;
        assert!(
            String::from_utf8(written.clone())?
                .contains(r#"lit = { version = "^3", backend = "maud", output = "src/ui.rs" }"#)
        );
        Ok(())
    }

    #[test]
    fn a_bare_name_is_the_folder_beside_the_config_file_when_it_is_one() -> Fallible {
        let manifest = r#"{"name":"acme-ui","customElements":"custom-elements.json"}"#;
        let responses = responses(Kind::Library, &[("kit/package.json", manifest)])?;

        let round = run(init("kit")?, &responses, Verbosity::Normal);

        let report = reported(round).ok_or("asked or failed")?;
        assert!(report.lines.contains(&"Run `sofi gen` to write src/acme_ui.rs.".to_owned()));
        Ok(())
    }

    #[test]
    fn a_package_asked_for_a_build_script_is_refused() -> Fallible {
        let flags = Init { build_rs: true, ..init("lit@^3")? };

        let round = run(flags, &responses(Kind::Library, &[])?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;
        assert_eq!(error.to_string(), "build.rs can only generate from a library folder");
        Ok(())
    }
}

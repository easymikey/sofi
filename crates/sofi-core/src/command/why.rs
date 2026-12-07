//! `sofi why`: the entries of `[dependencies]` that pull a package in.

use alloc::collections::BTreeSet;
use std::path::PathBuf;

use crate::{
    command::{Command, PathLibraries, ProjectRoots},
    config::{ConfigDocument, Section},
    error, file,
    package_name::PackageName,
    plan::{
        Plan, Project,
        answer::{Read, Resolved},
    },
    report::{Format, IntoReport, Report},
    resolve::Resolution,
};

/// Says which entries of `[dependencies]` pull a package in, and through whom.
#[derive(Debug, Clone, clap::Args)]
pub struct Why {
    /// The package to explain, for example `lit`
    pub package: String,
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the chains are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

impl Command for Why {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                                      pure:   the flags
            .read() //                                           effect: sofi.toml
            .try_map(Why::project_roots) //                      pure:   text -> the entries
            .read() //                                           effect: the package.json of every path library
            .try_map(ProjectRoots::with_library_requirements) // pure:   what each library asks for
            .resolve() //                                        effect: packuments of the trees
            .try_map(DependencyChains::of) //                    pure:   the search -> the chains to the package
            .report() //                                         pure:   DependencyChains -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// Why no entry pulls the package in.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The config file has entries, and none leads to the package.
    #[error("nothing in {} of {} needs {package}", Section::Dependencies.in_file(path), path.display())]
    #[diagnostic(help("the entries are {}", .entries.join(", ")))]
    Unneeded {
        /// The name asked for.
        package: String,
        /// The config file.
        path: PathBuf,
        /// The entries there are.
        entries: Vec<String>,
    },
    /// The config file has no entry at all.
    #[error("nothing in {} of {} needs {package}", Section::Dependencies.in_file(path), path.display())]
    #[diagnostic(help("run sofi add <package> to add a library"))]
    NoEntries {
        /// The name asked for.
        package: String,
        /// The config file.
        path: PathBuf,
    },
}

/// The package to explain and the config entries named in diagnostics.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct WhyQuery {
    package: String,
    path: PathBuf,
    names: Vec<String>,
}

impl Why {
    /// The config file read.
    fn project_roots(
        read: Read<Self>,
    ) -> Result<ProjectRoots<WhyQuery, PathLibraries>, error::Error> {
        let (Why { package, config: asked, .. }, config_file, _, registries) =
            read.into_config_parts();
        let (path, text) = config_file.ok_or(file::Error::Missing { path: asked })?.into_text()?;
        let doc = ConfigDocument::parse(&path, &text).map_err(super::add::config_file_error)?;
        let libraries = PathLibraries::from_config(&doc)?;
        let config = super::add::config_of(&path, &doc, registries)?;
        Ok(ProjectRoots::new(config, libraries, WhyQuery { package, path, names: doc.names() }))
    }
}

/// Where the chains to the package start.
enum Entry {
    /// A package of a registry, named by its key.
    Registry(PackageName),
    /// A library folder, which asks for these packages.
    Library { key: String, dependencies: Vec<PackageName> },
}

impl Entry {
    /// The key of the entry, then the packages down to `package`, each asked
    /// for by the one before; none when the entry does not lead there.
    fn chain(&self, package: &str, resolution: &Resolution) -> Option<Vec<String>> {
        entry_chain(self, package, resolution)
    }
}

fn entry_chain(entry: &Entry, package: &str, resolution: &Resolution) -> Option<Vec<String>> {
    match entry {
        Entry::Registry(name) => find_chain(name, package, resolution),
        Entry::Library { key, .. } if key == package => Some(vec![key.clone()]),
        Entry::Library { key, dependencies } => {
            library_chain(key, dependencies, package, resolution)
        }
    }
}

fn library_chain(
    key: &str,
    dependencies: &[PackageName],
    package: &str,
    resolution: &Resolution,
) -> Option<Vec<String>> {
    let rest =
        dependencies.iter().find_map(|dependency| find_chain(dependency, package, resolution))?;
    Some(core::iter::once(key.to_owned()).chain(rest).collect())
}

fn find_chain(from: &PackageName, to: &str, resolution: &Resolution) -> Option<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut path = trace_chain(from, to, resolution, &mut seen)?;
    path.reverse();
    Some(path.into_iter().map(ToString::to_string).collect())
}

/// The packages from `from` down to `to` in reverse order, each asked for by
/// the one before.
///
/// `seen` is the active trail on the way here, inserted on entry and removed on
/// unwind so a cycle ends the branch without per-hop set cloning.
fn trace_chain<'a>(
    from: &'a PackageName,
    to: &str,
    resolution: &'a Resolution,
    seen: &mut BTreeSet<&'a PackageName>,
) -> Option<Vec<&'a PackageName>> {
    if from.as_str() == to {
        return Some(vec![from]);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "FBIP cycle-guard trail inserts on entry and removes on unwind to avoid per-hop BTreeSet clones"
    )]
    if !seen.insert(from) {
        return None;
    }
    let found = resolution.get(from).and_then(|resolved| {
        resolved
            .release
            .dependencies
            .iter()
            .find_map(|(next, _)| trace_chain(next, to, resolution, seen))
    });
    seen.remove(from);
    found.map(|mut reversed| {
        #[expect(
            clippy::disallowed_methods,
            reason = "FBIP reverse-unwind builder pushes in O(1) per hop and reverses once at the root"
        )]
        reversed.push(from);
        reversed
    })
}

/// Every way the package is pulled in, an entry first.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct DependencyChains {
    package: String,
    chains: Vec<Vec<String>>,
}

impl DependencyChains {
    /// The chain from each entry that reaches the package, or an error naming
    /// the entries when none does.
    fn of(resolved: Resolved<ProjectRoots<WhyQuery>>) -> Result<Self, error::Error> {
        let (ProjectRoots { config, libraries, command_data }, resolution) = resolved.into_parts();
        let WhyQuery { package, path, names: entries } = command_data;
        let registry_roots =
            config.requirements().iter().map(|(name, _)| Entry::Registry(name.clone()));
        let library_roots = libraries
            .requirements_by_library
            .into_iter()
            .map(|(key, roots)| (key, roots.into_iter().map(|(name, _)| name).collect()))
            .map(|(key, dependencies)| Entry::Library { key, dependencies });
        let chains: Vec<_> = registry_roots
            .chain(library_roots)
            .filter_map(|entry| entry.chain(&package, &resolution))
            .collect();
        match (chains.is_empty(), entries.is_empty()) {
            (false, _) => Ok(Self { package, chains }),
            (true, true) => Err(Error::NoEntries { package, path }.into()),
            (true, false) => Err(Error::Unneeded { package, path, entries }.into()),
        }
    }
}

impl IntoReport for DependencyChains {
    fn report(self, format: Format) -> Report {
        let package = &self.package;
        let line = |chain: Vec<String>| match format {
            Format::Text => chain.join(" > "),
            Format::Json => serde_json::json!({
                "kind": "chain",
                "package": package,
                "chain": chain,
            })
            .to_string(),
        };
        Report { lines: self.chains.iter().cloned().map(line).collect(), ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Responses, Wavefront},
        file::File,
        registry_url::RegistryUrl,
        secret::Text,
    };
    use rstest::rstest;

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    /// `kit` asks for `icons`, `icons` for `kit` again; `lit` for nothing; the
    /// folder `ui` asks for `icons`.
    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
lit = \"^3\"
ui = { path = \"ui\", output = \"ui.rs\" }
";
    const KIT: &str = r#"{"versions":{"1.0.0":{"dist":{"tarball":"https://r/kit.tgz","integrity":"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="},"dependencies":{"icons":"^1"}}}}"#;
    const ICONS: &str = r#"{"versions":{"1.0.0":{"dist":{"tarball":"https://r/icons.tgz","integrity":"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="},"dependencies":{"kit":"^1"}}}}"#;
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-bAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;
    const UI: &str = r#"{"dependencies":{"icons":"^1"}}"#;

    fn why(package: &str, format: Format) -> Why {
        Why { package: package.to_owned(), config: "sofi.toml".into(), format }
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        (
            path.into(),
            Ok(File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None }),
        )
    }

    fn responses(config: &str) -> Result<Responses, Box<dyn core::error::Error>> {
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let key = |name: &str| name.parse::<PackageName>().map(|name| (name, registry.clone()));
        let packument = [("kit", KIT), ("icons", ICONS), ("lit", LIT)]
            .into_iter()
            .map(|(name, text)| Ok((key(name)?, Ok(text.to_owned()))))
            .collect::<Result<_, crate::range::ParseError>>()?;
        // A library folder is read by the path the config gives, beside the config file.
        Ok(Responses {
            read: sofi_toml_only([found("sofi.toml", config), found("ui/package.json", UI)]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument,
            ..Responses::default()
        })
    }

    fn lines(
        package: &str,
        format: Format,
        config: &str,
    ) -> Result<Vec<String>, Box<dyn core::error::Error>> {
        let round = run(why(package, format), &responses(config)?, Verbosity::Normal);
        Ok(round_report(round).ok_or("not done")?.lines)
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(why("lit", Format::Text), &Responses::default(), Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((
                Wavefront::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                    Request::Npmrc("".into()),
                ]),
                0
            ))
        );
    }

    #[rstest]
    #[case::entry("lit", Format::Text, &["lit"])]
    #[case::folder_entry("ui", Format::Text, &["ui"])]
    #[case::dependency_from_each_entry("icons", Format::Text, &["kit > icons", "ui > icons"])]
    #[case::cycle_ends("kit", Format::Text, &["kit", "ui > icons > kit"])]
    #[case::json_chain_per_line(
        "icons",
        Format::Json,
        &[
            r#"{"kind":"chain","package":"icons","chain":["kit","icons"]}"#,
            r#"{"kind":"chain","package":"icons","chain":["ui","icons"]}"#
        ]
    )]
    fn each_root_reports_its_dependency_chain_to_the_package(
        #[case] package: &str,
        #[case] format: Format,
        #[case] expected: &[&str],
    ) -> Fallible {
        assert_eq!(lines(package, format, CONFIG)?, expected);
        Ok(())
    }

    #[rstest]
    #[case::unneeded(
        "nope",
        CONFIG,
        &["cannot say why the package is there", "nothing in [dependencies] of sofi.toml needs nope"]
    )]
    #[case::no_entries(
        "lit",
        "[dependencies]\n",
        &["cannot say why the package is there", "nothing in [dependencies] of sofi.toml needs lit"]
    )]
    fn a_package_nothing_needs_is_refused(
        #[case] package: &str,
        #[case] config: &str,
        #[case] expected: &[&str],
    ) -> Fallible {
        let round = run(why(package, Format::Text), &responses(config)?, Verbosity::Normal);

        let error = round_error(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(chain.map(ToString::to_string).collect::<Vec<_>>(), expected);
        Ok(())
    }

    #[rstest]
    #[case::unneeded(
        Error::Unneeded {
            package: "nope".to_owned(),
            path: "sofi.toml".into(),
            entries: vec!["kit".to_owned(), "lit".to_owned(), "ui".to_owned()],
        },
        "the entries are kit, lit, ui"
    )]
    #[case::no_entries(
        Error::NoEntries { package: "lit".to_owned(), path: "sofi.toml".into() },
        "run sofi add <package> to add a library"
    )]
    fn a_refusal_has_a_help(#[case] error: Error, #[case] help: &str) {
        let help_text = miette::Diagnostic::help(&error).map(|text| text.to_string());
        assert_eq!(help_text.as_deref(), Some(help));
    }

    fn dep_packument(deps: &[(&str, &str)]) -> String {
        let integrity = "sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
        let deps_map: alloc::collections::BTreeMap<_, _> = deps.iter().copied().collect();
        serde_json::json!({
            "versions": {
                "1.0.0": {
                    "dist": { "tarball": "https://r/p.tgz", "integrity": integrity },
                    "dependencies": deps_map,
                }
            }
        })
        .to_string()
    }

    #[test]
    fn deep_chain_terminates_dead_cycles_and_preserves_order() -> Fallible {
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let key = |name: &str| name.parse::<PackageName>().map(|name| (name, registry.clone()));
        let packument = [
            ("root", dep_packument(&[("dead", "^1"), ("mid1", "^1")])),
            ("dead", dep_packument(&[("cycle", "^1")])),
            ("cycle", dep_packument(&[("dead", "^1")])),
            ("mid1", dep_packument(&[("mid2", "^1")])),
            ("mid2", dep_packument(&[("mid3", "^1")])),
            ("mid3", dep_packument(&[("target", "^1")])),
            ("target", dep_packument(&[])),
        ]
        .into_iter()
        .map(|(name, text)| Ok((key(name)?, Ok(text))))
        .collect::<Result<_, crate::range::ParseError>>()?;
        let config = "[dependencies]\nroot = \"^1\"\n";
        let responses = Responses {
            read: sofi_toml_only([found("sofi.toml", config)]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument,
            ..Responses::default()
        };
        let round = run(why("target", Format::Text), &responses, Verbosity::Normal);
        let report = round_report(round).ok_or("not done")?;
        assert_eq!(report.lines, ["root > mid1 > mid2 > mid3 > target"]);
        Ok(())
    }
}

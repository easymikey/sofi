//! `sofi why`: the entries of `[dependencies]` that pull a package in.

use alloc::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, Libraries},
    config::{Config, Section, SofiTomlMut},
    error,
    file::{self, Paths},
    npmrc::Registries,
    package_name::PackageName,
    plan::{
        Plan, Project, Resolvable,
        answer::{Read, Resolved},
    },
    report::{Format, IntoReport, Report},
    resolve::{Preferences, Requirements, Resolution},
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
            .ready(self) //                       pure:   the flags
            .read() //                            effect: sofi.toml
            .try_map(Entered::of) //              pure:   text -> the entries
            .read() //                            effect: the package.json of every path library
            .try_map(Entered::rooted) //          pure:   what each library asks for
            .resolve() //                         effect: packuments of the trees
            .try_map(Pulled::of) //               pure:   the search -> the chains to the package
            .report() //                          pure:   Pulled -> Report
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

impl Paths for Why {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }

    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }

    fn npmrc(&self) -> Option<PathBuf> {
        Some(self.config.parent().map(Path::to_path_buf).unwrap_or_default())
    }
}

/// The config, and what each path library asks for.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Entered {
    package: String,
    path: PathBuf,
    config: Config,
    /// Every key of `[dependencies]`.
    entries: Vec<String>,
    libraries: Libraries,
}

impl Entered {
    /// The config file read.
    fn of(read: Read<Why>) -> Result<Self, error::Error> {
        let (Why { package, config, .. }, files, registries) = read.into_registered();
        let missing = || file::Error::Missing { path: config };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(super::add::whole_file)?;
        let libraries = Libraries::of(&doc)?;
        Ok(Self {
            config: super::add::config_of(&path, &doc, registries)?,
            entries: doc.names(),
            package,
            path,
            libraries,
        })
    }

    /// The package.json of the path libraries read.
    fn rooted(read: Read<Self>) -> Result<Self, error::Error> {
        let (entered, files) = read.into_parts();
        Ok(Self { libraries: entered.libraries.rooted(files)?, ..entered })
    }
}

impl Paths for Entered {
    fn paths(&self) -> Vec<PathBuf> {
        self.libraries.paths(self.config.dir())
    }
}

impl Resolvable for Entered {
    fn kept_preferences(&self) -> Preferences {
        self.config.pins().clone()
    }

    fn requirements(&self) -> Requirements {
        self.libraries.requirements(&self.config, &Vec::new())
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}

/// Where the chains to the package start.
enum Entry {
    /// A package of a registry, named by its key.
    Registry(PackageName),
    /// A library folder, which asks for these packages.
    Library { key: String, asks: Vec<PackageName> },
}

impl Entry {
    /// The key of the entry, then the packages down to `package`, each asked
    /// for by the one before; none when the entry does not lead there.
    fn chain(&self, package: &str, resolution: &Resolution) -> Option<Vec<String>> {
        let none = BTreeSet::new();
        let names = |chain: Vec<PackageName>| chain.iter().map(ToString::to_string).collect();
        match self {
            Self::Registry(name) => chain(name, package, resolution, &none).map(names),
            Self::Library { key, .. } if key == package => Some(vec![key.clone()]),
            Self::Library { key, asks } => asks
                .iter()
                .find_map(|ask| chain(ask, package, resolution, &none))
                .map(|rest| core::iter::once(key.clone()).chain(names(rest)).collect()),
        }
    }
}

/// The packages from `from` down to `to`, each asked for by the one before.
///
/// `seen` is the packages on the way here, so a cycle ends the way.
fn chain(
    from: &PackageName,
    to: &str,
    resolution: &Resolution,
    seen: &BTreeSet<PackageName>,
) -> Option<Vec<PackageName>> {
    if from.to_string() == to {
        return Some(vec![from.clone()]);
    }
    if seen.contains(from) {
        return None;
    }
    let seen = seen.iter().chain([from]).cloned().collect();
    resolution
        .get(from)?
        .release
        .dependencies
        .iter()
        .find_map(|(next, _)| chain(next, to, resolution, &seen))
        .map(|rest| core::iter::once(from.clone()).chain(rest).collect())
}

/// Every way the package is pulled in, an entry first.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Pulled {
    package: String,
    chains: Vec<Vec<String>>,
}

impl Pulled {
    /// The chain from each entry that reaches the package, or an error naming
    /// the entries when none does.
    fn of(resolved: Resolved<Entered>) -> Result<Self, error::Error> {
        let (Entered { package, path, config, entries, libraries }, resolution) =
            resolved.into_parts();
        let registry = config.requirements().iter().map(|(name, _)| Entry::Registry(name.clone()));
        let libraries = libraries.roots.into_iter().map(|(key, roots)| Entry::Library {
            key,
            asks: roots.into_iter().map(|(name, _)| name).collect(),
        });
        let chains: Vec<_> = registry
            .chain(libraries)
            .filter_map(|entry| entry.chain(&package, &resolution))
            .collect();
        match (chains.is_empty(), entries.is_empty()) {
            (false, _) => Ok(Self { package, chains }),
            (true, true) => Err(Error::NoEntries { package, path }.into()),
            (true, false) => Err(Error::Unneeded { package, path, entries }.into()),
        }
    }
}

impl IntoReport for Pulled {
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
        cli::{failed, reported, requested, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Responses},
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
        let registry =
            Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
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
        Ok(reported(round).ok_or("not done")?.lines)
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(why("lit", Format::Text), &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Read("sofi.toml".into()), 0)));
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
    fn a_package_is_traced_by_the_chain_from_each_entry(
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

        let error = failed(round).ok_or("did not fail")?;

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
}

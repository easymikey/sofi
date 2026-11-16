//! The `[dependencies]` of the config file as [`Job`]s: a registry
//! dependency's library is read from the cache, a path dependency's from its
//! folder.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use sofi_codegen::Cache;

use super::job::{Entry, Job, Layout};
use super::report::FeatureOutput;
use crate::dependencies::{
    config_file::{Library, Pin, Source, read_file, together},
    package_field,
    package_json::{library_dependencies, read},
    types::{PackageName, Range},
};
use crate::error::{Error as JobError, Nested};

/// The `[pins]` of a config file and the cache their packages are in, when known.
#[derive(Clone, Copy)]
struct Pinned<'a> {
    pins: &'a BTreeMap<PackageName, Pin>,
    cache: Option<&'a Cache>,
}

/// The entry of the dependency `name`, its paths relative to `dir`: the
/// manifest is the `customElements` of the library's package.json. A
/// registry dependency's library is the package its pin names in the cache;
/// the dependencies of a path dependency's library must be pinned, and
/// cached when the cache is known.
fn entry(
    dependency: Library,
    name: &str,
    dir: &Path,
    pinned: Pinned<'_>,
) -> Result<Entry, JobError> {
    let Pinned { pins, cache } = pinned;
    let (library, is_path) = match dependency.source {
        Source::Path(path) => (dir.join(path), true),
        Source::Registry(range) => (pinned_library(name, &range, pins, cache)?, false),
    };
    let (package_json, text) = read(&library)?;
    let found = package_field(Some(&text), &["name"]);
    if found.as_deref() != Some(name) {
        return Err(JobError::NameMismatch {
            name: name.to_owned(),
            path: package_json,
            found: found.unwrap_or_default(),
        });
    }
    let manifest = package_field(Some(&text), &["customElements"])
        .and_then(|field| sofi_codegen::package_file(&library, &field))
        .ok_or_else(|| JobError::NoCustomElements { path: package_json.clone() })?;
    if is_path {
        pinned_dependencies(&package_json, &text, pins, cache)?;
    }
    Ok(Entry {
        manifests: vec![manifest],
        output: dir.join(dependency.output),
        types: dependency.types.map(|types| dir.join(types)),
        backend: dependency.backend,
        layout: dependency.layout,
        only: dependency.only,
        except: dependency.except,
        rename: dependency.rename,
        pins: Some(
            pins.iter()
                .map(|(package, pin)| sofi_codegen::Pin {
                    name: package.to_string(),
                    version: pin.version.to_string(),
                    integrity: pin.integrity.as_str().to_owned(),
                })
                .collect(),
        ),
    })
}

/// Whether every runtime dependency of the library whose package.json is
/// `text` at `package_json` is in `pins` and, when `cache` is known, fetched.
fn pinned_dependencies(
    package_json: &Path,
    text: &str,
    pins: &BTreeMap<PackageName, Pin>,
    cache: Option<&Cache>,
) -> Result<(), JobError> {
    library_dependencies(package_json, text)?.iter().try_for_each(|(name, _)| {
        let pin =
            pins.get(name.as_str()).ok_or_else(|| JobError::NotPinned { name: name.clone() })?;
        cache.map_or(Ok(()), |cache| cached(cache, name, pin))
    })
}

/// Whether the package `name` at `pin` is fetched into `cache`, with the
/// pin's integrity.
fn cached(cache: &Cache, name: &str, pin: &Pin) -> Result<(), JobError> {
    cache
        .package(name, &pin.version.to_string())
        .filter(|package| package.verified(pin.integrity.as_str()))
        .map(drop)
        .ok_or_else(|| JobError::NotCached { name: name.to_owned(), version: pin.version.clone() })
}

/// The directory in `cache` of the package `name` as `pins` hold it, which
/// must satisfy `range` and be fetched with the pin's integrity.
fn pinned_library(
    name: &str,
    range: &Range,
    pins: &BTreeMap<PackageName, Pin>,
    cache: Option<&Cache>,
) -> Result<PathBuf, JobError> {
    let pin = pins.get(name).ok_or_else(|| JobError::NotPinned { name: name.to_owned() })?;
    Some(&pin.version).filter(|pinned| range.allows(pinned)).ok_or_else(|| {
        JobError::PinOutsideRange { version: pin.version.clone(), range: range.clone() }
    })?;
    cache
        .ok_or(JobError::NoCache)?
        .package(name, &pin.version.to_string())
        .filter(|library| {
            library.path().join("package.json").is_file()
                && library.verified(pin.integrity.as_str())
        })
        .map(|library| library.path().to_path_buf())
        .ok_or_else(|| JobError::NotCached { name: name.to_owned(), version: pin.version.clone() })
}

/// `problems` of the dependency `name` of the config file `path`, as problems
/// of the project.
pub(crate) fn of_job_entry(path: &Path, name: &str, problems: Vec<JobError>) -> Vec<JobError> {
    problems
        .into_iter()
        .map(|problem| JobError::Entry {
            path: path.to_path_buf(),
            name: name.to_owned(),
            problem: Nested(Box::new(problem)),
        })
        .collect()
}

/// The `[dependencies]` of the config file `path` with `text`, as jobs whose
/// paths are relative to the file's directory, or every problem. A registry
/// dependency reads its pinned package from `cache`.
///
/// Two entries whose outputs overlap are a problem; with `print_features`,
/// so is an entry without the `features` layout.
pub(crate) fn parse_config(
    path: &Path,
    text: &str,
    print_features: FeatureOutput,
    cache: Option<&Cache>,
) -> Result<Vec<Job>, Vec<JobError>> {
    let (dir, file) = read_file(path, text)
        .map_err(|problems| problems.into_iter().map(JobError::from).collect::<Vec<_>>())?;
    let libraries = file
        .dependencies
        .into_iter()
        .filter_map(|(name, dependency)| dependency.into_library().map(|library| (name, library)));
    let named = together(libraries.map(|(name, dependency)| {
        let layout = dependency.layout;
        let misfit = (print_features == FeatureOutput::Print && layout != Layout::Features)
            .then(|| JobError::PrintFeatures { layout: layout.name() });
        let pinned = Pinned { pins: &file.pins, cache };
        let job = entry(dependency, &name, &dir, pinned)
            .map_err(|problem| vec![problem])
            .and_then(Job::try_from);
        fitting(job, misfit)
            .map_err(|problems| of_job_entry(path, &name, problems))
            .map(|job| (name, job))
    }))?;
    let overlaps = super::overlaps(path, &named);
    if overlaps.is_empty() {
        Ok(named.into_iter().map(|(_, job)| job).collect())
    } else {
        Err(overlaps)
    }
}

/// `job` unless it or the entry around it has problems; then all of them.
fn fitting(
    job: Result<Job, Vec<JobError>>,
    misfit: Option<JobError>,
) -> Result<Job, Vec<JobError>> {
    match (job, misfit) {
        (Ok(job), None) => Ok(job),
        (job, misfit) => Err(misfit.into_iter().chain(job.err().into_iter().flatten()).collect()),
    }
}

#[cfg(test)]
mod tests {
    use std::{error::Error, fmt::Debug};

    use super::*;
    use crate::{
        dependencies::{
            config_file::{ConfigDoc, Error as ConfigError, Problem},
            types::{Integrity, ParseError, Version},
        },
        render::words,
    };

    type Outcome = Result<(), Box<dyn Error>>;

    /// The pin of `version` with `integrity`.
    fn pin(version: &str, integrity: &str) -> Result<Pin, Box<dyn Error>> {
        Ok(Pin { version: Version::parse(version)?, integrity: Integrity::try_from(integrity)? })
    }

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }

    /// Both readers of `text`, whose one entry is `both`, give `problem`.
    fn both_readers_give(text: &str, problem: ConfigError) -> Outcome {
        let config = Path::new("sofi.toml");
        let entry =
            Problem::Entry { path: config.to_path_buf(), name: "both".to_owned(), cause: problem };
        let gen_reader = parse_config(config, text, FeatureOutput::Skip, None).err();
        let doc_reader = ConfigDoc::parse(config, text)?.dependencies().err();
        assert_eq!(doc_reader, Some(vec![entry]));
        assert_eq!(
            gen_reader,
            doc_reader.map(|problems| problems.into_iter().map(JobError::from).collect())
        );
        Ok(())
    }

    #[test]
    fn an_entry_with_a_path_and_a_version_is_a_problem_for_both_readers() -> Outcome {
        both_readers_give(
            "[dependencies]\nboth = { path = \"p\", version = \"^1\", output = \"o.rs\" }\n",
            ConfigError::TwoSources,
        )
    }

    #[test]
    fn an_entry_with_neither_is_a_problem_for_both_readers() -> Outcome {
        both_readers_give("[dependencies]\nboth = { output = \"o.rs\" }\n", ConfigError::NoSource)
    }

    #[test]
    fn a_range_that_is_not_one_is_a_problem_for_both_readers() -> Outcome {
        both_readers_give(
            "[dependencies]\nboth = { version = \"not a range\", output = \"o.rs\" }\n",
            ConfigError::Range(ParseError::Range { text: "not a range".to_owned() }),
        )
    }

    #[test]
    fn an_entry_problem_renders_its_cause_and_help() {
        let text = "[dependencies]\nboth = { path = \"p\", version = \"^1\", output = \"o.rs\" }\n";
        let problems = parse_config(Path::new("sofi.toml"), text, FeatureOutput::Skip, None).err();
        let lines: Vec<String> =
            problems.unwrap_or_default().iter().flat_map(|problem| words(problem)).collect();
        assert_eq!(
            lines,
            [
                "cannot use the entry both of sofi.toml",
                "it has both path and version",
                "help: keep path for a library folder or version for an npm package",
            ]
        );
    }

    #[test]
    fn a_script_dependency_gets_no_job_and_no_error() -> Outcome {
        let text = "[dependencies]\nhtmx = { version = \"^1\" }\n\"htmx.org\" = \"^2.0.0\"\nalpinejs = \"^3.0.0\"\n";
        assert_eq!(
            parse_config(Path::new("sofi.toml"), text, FeatureOutput::Skip, None)
                .map_err(debug)?
                .len(),
            0
        );
        Ok(())
    }

    #[test]
    fn a_table_without_output_must_hold_only_a_version() {
        let bad = "[dependencies]\nhtmx = { version = \"^2\", backend = \"maud\" }\n";
        let problems = parse_config(Path::new("sofi.toml"), bad, FeatureOutput::Skip, None).err();
        assert_eq!(
            problems,
            Some(vec![JobError::Entry {
                path: PathBuf::from("sofi.toml"),
                name: "htmx".to_owned(),
                problem: Nested(Box::new(JobError::Config(ConfigError::NoOutput))),
            }])
        );
    }

    #[test]
    fn a_cached_package_counts_only_with_the_integrity_of_its_pin() -> Outcome {
        // given lit in the cache, installed by a lock with another integrity
        let tmp = tempfile::tempdir()?;
        let cache = Cache::new(tmp.path());
        let lit = cache.package("lit", "3.3.1").ok_or("not a plain name")?;
        let package_json = |into: &Path| std::fs::write(into.join("package.json"), "{}");
        lit.install("sha512-evil", package_json)?;
        let pin = pin("3.3.1", "sha512-real")?;
        let pins = [(PackageName::try_from("lit")?, pin.clone())].into();
        let version = Version::parse("3.3.1")?;
        let not_cached = || JobError::NotCached { name: "lit".into(), version: version.clone() };

        // then neither a dependency nor the library counts as fetched
        assert_eq!(cached(&cache, "lit", &pin), Err(not_cached()));
        let range = Range::try_from("^3")?;
        assert_eq!(pinned_library("lit", &range, &pins, Some(&cache)), Err(not_cached()));

        // until it holds the pin's integrity
        lit.install("sha512-real", package_json)?;
        assert_eq!(cached(&cache, "lit", &pin), Ok(()));
        assert_eq!(
            pinned_library("lit", &range, &pins, Some(&cache)),
            Ok(lit.path().to_path_buf())
        );
        Ok(())
    }

    /// A directory holding the libraries `a` and `b` (manifest
    /// `dist/cem.json`).
    fn libraries() -> std::io::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        ["a", "b"].into_iter().try_for_each(|name| write_library(tmp.path(), name))?;
        Ok(tmp)
    }

    /// The library `name` in `dir`, with manifest `dist/cem.json`.
    fn write_library(dir: &Path, name: &str) -> std::io::Result<()> {
        std::fs::create_dir(dir.join(name))?;
        std::fs::write(
            dir.join(name).join("package.json"),
            format!(r#"{{ "name": "{name}", "customElements": "./dist/cem.json" }}"#),
        )
    }

    #[test]
    fn a_custom_elements_field_outside_the_package_is_a_problem() -> Outcome {
        let tmp = tempfile::tempdir()?;
        std::fs::create_dir(tmp.path().join("a"))?;
        let package_json = tmp.path().join("a/package.json");
        std::fs::write(&package_json, r#"{ "name": "a", "customElements": "../b/cem.json" }"#)?;
        let text = "[dependencies]\na = { path = \"a\", output = \"out\" }\n";
        let config = tmp.path().join("sofi.toml");
        let problems = parse_config(&config, text, FeatureOutput::Skip, None).err();
        let problem = Nested(Box::new(JobError::NoCustomElements { path: package_json }));
        assert_eq!(
            problems,
            Some(vec![JobError::Entry { path: config, name: "a".into(), problem }])
        );
        Ok(())
    }

    #[test]
    fn config_entries_are_relative_to_the_config_file() -> Outcome {
        let tmp = libraries()?;
        let config = tmp.path().join("sofi.toml");
        let text = "[dependencies]\na = { path = \"a\", output = \"out\", only = [\"x-*\"], layout = \"modules\" }\n";
        let jobs = parse_config(&config, text, FeatureOutput::Skip, None).map_err(debug)?;
        let job = jobs.first().ok_or("no job")?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(job.manifests(), [tmp.path().join("a/dist/cem.json")]);
        assert_eq!(job.target().root(), tmp.path());
        let unknown = parse_config(
            Path::new("sofi.toml"),
            "[dependencies]\na = { colour = 1 }\n",
            FeatureOutput::Skip,
            None,
        );
        assert!(matches!(
            unknown.err().unwrap_or_default().as_slice(),
            [JobError::Config(ConfigError::Toml { .. })]
        ));
        Ok(())
    }

    #[test]
    fn print_features_needs_every_entry_in_the_features_layout() -> Outcome {
        let tmp = libraries()?;
        let config = tmp.path().join("sofi.toml");
        let text = "[dependencies]\na = { path = \"a\", output = \"a\", layout = \"features\" }\nb = { path = \"b\", output = \"b.rs\" }\n";
        assert_eq!(parse_config(&config, text, FeatureOutput::Skip, None).map_err(debug)?.len(), 2);
        assert_eq!(
            parse_config(&config, text, FeatureOutput::Print, None).err().unwrap_or_default(),
            [JobError::Entry {
                path: config,
                name: "b".into(),
                problem: Nested(Box::new(JobError::PrintFeatures { layout: "file" })),
            }]
        );
        Ok(())
    }
}

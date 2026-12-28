//! Failures of the Cargo adapter, before an error is rendered by a build script.
use std::{error, fmt, io, path::PathBuf};

use sofi_core::{
    config::{BudgetError, Problem},
    diagnostics,
};
use sofi_types::{
    codegen::{Error, Errors},
    package_name::{PackageId, PackageName},
};

/// The stage that stopped a Cargo bundle build. Match variants to suggest a repair;
/// retain the source error when reporting a filesystem, manifest or codegen failure.
///
/// # Examples
/// ```no_run
/// use sofi::build::{BuildError, sync_used_bundle};
/// if let Err(BuildError::MissingPackage(package)) = sync_used_bundle() {
///     eprintln!("Fetch {package} on a connected machine first");
/// }
/// ```
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    /// A required Cargo build-script variable was absent.
    #[error("missing {0}; run from a Cargo build script")]
    Environment(&'static str),
    /// The Cargo manifest or standalone configuration could not be read as a config file.
    #[error("{0}")]
    ConfigFile(#[source] Box<sofi_core::file::Error>),
    /// A config parsed but its schema or dependency entries were invalid.
    #[error("invalid Sofi configuration in {}: {}", path.display(), descriptions(.problems))]
    Configuration {
        /// The selected config file.
        path: PathBuf,
        /// All diagnostics, retaining their individual sources.
        problems: Vec<Problem>,
    },
    /// A pin must be fetched before an offline build can use it.
    #[error("Package {0} not in cache; run 'sofi fetch'")]
    MissingPackage(PackageId),
    /// A configured library could not be resolved from its local package.
    #[error("cannot load {name}: {source}")]
    Library {
        /// The dependency key.
        name: PackageName,
        /// The local resolution or I/O error.
        source: io::Error,
    },
    /// Bindings could not be generated for a particular manifest.
    #[error("cannot generate bindings from {}: {}", manifest.display(), generator_messages(.source))]
    Codegen {
        /// The CEM used by codegen.
        manifest: PathBuf,
        /// The detailed generator diagnostics.
        source: Box<Errors>,
    },
    /// Browser entry resolution or JavaScript bundling failed.
    #[error("cannot bundle browser modules: {0}")]
    Bundle(#[from] crate::build::bundle::BundleError),
    /// The final browser bundle exceeds a configured byte limit.
    #[error("{0}{hint}", hint = budget_hint(.0))]
    Budget(#[from] BudgetError),
    /// Invalid requested configuration or inputs.
    #[error("{0}")]
    InvalidInput(String),
    /// A filesystem operation on a known input or output path failed.
    #[error("cannot access {}: {source}", path.display())]
    Path {
        /// The path that could not be used.
        path: PathBuf,
        /// The original error including its operating-system error code.
        source: io::Error,
    },
    /// A generated output or build input could not be accessed.
    #[error("bundle I/O: {0}")]
    Io(#[from] io::Error),
    /// The fingerprint could not be serialized.
    #[error("cannot persist bundle fingerprint: {0}")]
    Fingerprint(#[from] serde_json::Error),
}

impl BuildError {
    /// Returns the stable diagnostic code for this build failure.
    ///
    /// A single configuration problem keeps its own code. For generation failures
    /// this returns the first generator code; the build script reports all of them.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::build::BuildError;
    /// let error = BuildError::Environment("CARGO_MANIFEST_DIR");
    /// assert_eq!(error.diagnostic_code(), "SOFI0820");
    /// ```
    #[must_use]
    pub fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Environment(_) => "SOFI0820",
            Self::ConfigFile(error) => config_code(diagnostics::for_error(error.as_ref())),
            Self::Configuration { problems, .. } => match problems.as_slice() {
                [problem] => config_code(diagnostics::for_error(problem)),
                _ => "SOFI0221",
            },
            Self::MissingPackage(_) => "SOFI0109",
            Self::Library { .. } => "SOFI0821",
            Self::Codegen { source, .. } => generator_code(source),
            Self::Bundle(source) => source.diagnostic_code(),
            Self::Budget(_) | Self::InvalidInput(_) => "SOFI0823",
            Self::Path { .. } => "SOFI0824",
            Self::Io(_) => "SOFI0825",
            Self::Fingerprint(_) => "SOFI0826",
        }
    }
}

fn budget_hint(error: &BudgetError) -> &'static str {
    if matches!(error, BudgetError::Exceeded { kind: "css" | "total", .. }) {
        "; Cargo counts CSS unchanged even with build.minify_css; supply pre-minified styles to reduce CSS bytes"
    } else {
        ""
    }
}

fn config_code(entry: Option<&diagnostics::Entry>) -> &'static str {
    entry.map(|entry| entry.code).unwrap_or("SOFI0221")
}

fn generator_code(errors: &Errors) -> &'static str {
    // Errors is nonempty by construction. An empty iterator would be a generator bug.
    errors.iter().next().map(Error::diagnostic_code).unwrap_or("SOFI0512")
}

// Rust reports a build script's `main() -> Result` using Debug; leave Display unchanged.
impl fmt::Debug for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let primary = self.diagnostic_code();
        write!(f, "[{primary}")?;
        related_codes(self, primary, f)?;
        write!(f, "] {self}")
    }
}

fn related_codes(error: &BuildError, primary: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut seen = crate::Seen::from([primary]);
    if let BuildError::Codegen { source, .. } = error {
        source
            .iter()
            .map(Error::diagnostic_code)
            .filter(|code| crate::record(&mut seen, *code))
            .try_for_each(|code| write!(f, ", {code}"))?;
    }
    if let BuildError::Configuration { problems, .. } = error {
        problems
            .iter()
            .filter_map(|problem| diagnostics::for_error(problem))
            .filter(|entry| crate::record(&mut seen, entry.code))
            .try_for_each(|entry| write!(f, ", {}", entry.code))?;
    }
    Ok(())
}

fn descriptions(problems: &[Problem]) -> String {
    problems.iter().map(description).collect::<Vec<_>>().join("\n")
}

fn description(problem: &Problem) -> String {
    error::Error::source(problem)
        .map(|cause| format!("{problem}: {}", message(cause)))
        .unwrap_or_else(|| problem.to_string())
}

fn generator_messages(errors: &Errors) -> String {
    // Preserve the generator's formatting and deduplication unless a cause quotes TOML.
    if !errors.iter().flat_map(chain).any(|cause| toml_location(cause).is_some()) {
        return errors.to_string();
    }
    errors
        .iter()
        .map(|error| chain(error).map(message).collect::<Vec<_>>().join(": "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn chain(error: &Error) -> impl Iterator<Item = &(dyn error::Error + 'static)> {
    let first: &(dyn error::Error + 'static) = error;
    std::iter::successors(Some(first), |cause| (*cause).source())
}

fn message(cause: &(dyn error::Error + 'static)) -> String {
    toml_location(cause).unwrap_or_else(|| cause.to_string())
}

// A TOML parser's display may quote the whole line, including credentials.
fn toml_location(cause: &(dyn error::Error + 'static)) -> Option<String> {
    let span = match cause_ref::<toml_edit::de::Error>(cause) {
        Some(error) => error.span(),
        None => cause_ref::<toml_edit::TomlError>(cause)?.span(),
    };
    let offset = span.map(|span| format!(" at byte {}", span.start)).unwrap_or_default();
    Some(format!("invalid TOML configuration{offset}"))
}

fn cause_ref<'a, T: error::Error + 'static>(
    cause: &'a (dyn error::Error + 'static),
) -> Option<&'a T> {
    cause.downcast_ref::<T>().or_else(|| cause.downcast_ref::<Box<T>>().map(Box::as_ref))
}

#[cfg(test)]
mod tests {
    use sofi_test_common::fixture;
    use sofi_types::codegen::{Error, Errors};

    use crate::build::error::BuildError;

    #[test]
    fn build_script_reports_generator_codes_in_source_order_without_changing_display() {
        let errors = Errors::from(Error::In {
            manifest: "kit.json".into(),
            error: Box::new(Error::NothingSelected { manifest: "kit.json".into(), hint: None }),
        })
        .combine(Errors::from(Error::OutDir));
        let display = format!("cannot generate bindings from kit.json: {errors}");
        let error = BuildError::Codegen { manifest: "kit.json".into(), source: Box::new(errors) };
        assert_eq!(error.to_string(), display);
        assert_eq!(format!("{error:?}"), format!("[SOFI0511, SOFI0507] {display}"));
    }

    #[test]
    fn nested_generator_pin_error_keeps_context_but_not_toml_values() {
        let source = toml_edit::de::from_str::<String>("[pins]\nui = 'private-value").unwrap_err();
        let errors = Errors::from(Error::In {
            manifest: "kit.json".into(),
            error: Box::new(Error::Pins { path: "sofi.toml".into(), source: Box::new(source) }),
        });
        let error = BuildError::Codegen { manifest: "kit.json".into(), source: Box::new(errors) };
        let output = format!("{error:?}");
        assert!(output.contains("SOFI0501"));
        assert!(output.contains("cannot read the pins of sofi.toml"));
        assert!(!output.contains("private-value"));
    }

    #[test]
    fn malformed_build_config_does_not_expose_toml_in_build_script_output() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("sofi.toml");
        fixture::write(&config, "[dependencies]\nkit = 'private-value").unwrap();
        let error = crate::build::sync_project(
            root.path(),
            &root.path().join("out"),
            None,
            crate::build::OutputMode::Plain,
        )
        .unwrap_err();
        assert!(!error.to_string().contains("private-value"));
        let output = format!("{error:?}");
        assert!(!output.contains("private-value"));
        assert!(output.contains("SOFI0200"));
    }
}

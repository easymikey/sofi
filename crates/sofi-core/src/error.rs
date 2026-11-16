//! What a run fails with: one enum over the shared modules' errors, and the
//! bound a plan step's error must meet.

use crate::{
    ask, command, config, elements, fetch, file, lock, npmrc, registry, registry::advisory, resolve,
};

/// Why a run failed: what could not be done, over the module's own error.
/// One variant per shared module.
///
/// # Examples
///
/// ```
/// # use sofi_core::{error::Error, file};
/// let error = Error::from(file::Error::Missing { path: "sofi.toml".into() });
/// assert_eq!(error.to_string(), "cannot use the files of the project");
/// ```
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A file or a directory.
    #[error("cannot use the files of the project")]
    File(
        #[from]
        #[diagnostic_source]
        file::Error,
    ),
    /// The config file, every problem of it.
    #[error("cannot use the config file")]
    Config {
        /// Everything wrong with the text.
        #[related]
        problems: Vec<config::Problem>,
    },
    /// A lock.
    #[error("cannot use the lock")]
    Lock(
        #[from]
        #[diagnostic_source]
        lock::Error,
    ),
    /// An `.npmrc`.
    #[error("cannot route the packages")]
    Npmrc(
        #[from]
        #[diagnostic_source]
        npmrc::Error,
    ),
    /// The search for versions.
    #[error("cannot resolve the dependencies")]
    Resolve(
        #[from]
        #[diagnostic_source]
        resolve::Error,
    ),
    /// A registry that did not hand a packument over.
    #[error("cannot ask the registry")]
    Registry(
        #[from]
        #[diagnostic_source]
        fetch::RegistryError,
    ),
    /// What a registry sent is no packument.
    #[error("cannot read what the registry sent")]
    Packument(
        #[from]
        #[diagnostic_source]
        registry::Error,
    ),
    /// The advisories.
    #[error("cannot audit the packages")]
    Audit(
        #[from]
        #[diagnostic_source]
        advisory::Error,
    ),
    /// A package that did not get into the cache.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Install(#[from] fetch::Error),
    /// The elements of a manifest.
    #[error("cannot describe the elements")]
    Elements(
        #[from]
        #[diagnostic_source]
        elements::Error,
    ),
    /// A question.
    #[error("cannot ask")]
    Ask(
        #[from]
        #[diagnostic_source]
        ask::Error,
    ),
    /// The error of a command's own steps, under its own head line.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Command(command::Error),
}

/// An error a pure step may fail with: one `Error` has a variant for.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an error a plan can fail with",
    label = "this step fails with `{Self}`",
    note = "a step fails with the error of a shared module: a variant of `error::Error`"
)]
pub trait Fault: Into<Error> {}

#[diagnostic::do_not_recommend]
impl<E: Into<Error>> Fault for E {}

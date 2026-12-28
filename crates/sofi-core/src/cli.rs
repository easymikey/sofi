//! Typed project commands and their Sans-IO execution.

#[cfg(test)]
use alloc::collections::BTreeMap;
#[cfg(test)]
use std::path::PathBuf;

pub use crate::command::{
    add::{Add, Spec},
    audit::Audit,
    diff::Diff,
    fetch::Fetch,
    generate::{BindingOptions, Generate},
    init::Init,
    lint::Lint,
    outdated::Outdated,
    pins::Pins,
    prune::Prune,
    registry::{RegistryAdd, RegistryDefault, RegistrySet},
    remove::Remove,
    sync::{Sync, SyncAssets},
    update::Update,
    vendor::Vendor,
    why::Why,
};
#[cfg(test)]
use crate::file::{self, File};
pub use crate::plan::execute;
use crate::{
    error,
    event::Event,
    exchange::Requests,
    report::{Format, Report},
};

/// How one pass of a plan over the answers so far ended.
#[derive(Debug)]
pub enum Round {
    /// The plan stopped at the independent requests the shell has to bring next.
    Requests {
        /// What to bring.
        requests: Requests,
        /// What the plan told so far.
        events: Vec<Event>,
    },
    /// The plan is over.
    Done {
        /// What to do and say, or why it failed.
        result: Result<Report, Box<error::Error>>,
        /// The format of the command.
        format: Format,
        /// What the plan told.
        events: Vec<Event>,
    },
}

/// The report of a round that is over and did not fail.
#[cfg(test)]
pub(crate) fn round_report(round: Round) -> Option<Report> {
    match round {
        Round::Done { result, .. } => result.ok(),
        Round::Requests { .. } => None,
    }
}

/// The error of a round that failed.
#[cfg(test)]
pub(crate) fn round_error(round: Round) -> Option<error::Error> {
    match round {
        Round::Done { result, .. } => result.err().map(|error| *error),
        Round::Requests { .. } => None,
    }
}

/// The read answers of a project whose config is a `sofi.toml` alone: no `Cargo.toml` is beside it.
#[cfg(test)]
pub(crate) fn sofi_toml_only(
    read: impl IntoIterator<Item = (PathBuf, Result<File, file::Error>)>,
) -> BTreeMap<PathBuf, Result<File, file::Error>> {
    let missing = |path: PathBuf| {
        let sibling = path.with_file_name("Cargo.toml");
        (sibling.clone(), Ok(File::Missing { path: sibling }))
    };
    read.into_iter()
        .flat_map(|(path, file)| {
            let beside = path.ends_with("sofi.toml").then(|| missing(path.clone()));
            beside.into_iter().chain([(path, file)])
        })
        .collect()
}

/// What a round that stopped asks for, and how many events it told.
#[cfg(test)]
pub(crate) fn pending_requests(round: Round) -> Option<(Requests, usize)> {
    match round {
        Round::Requests { requests, events } => Some((requests, events.len())),
        Round::Done { .. } => None,
    }
}

#[cfg(test)]
pub(crate) use execute as run;

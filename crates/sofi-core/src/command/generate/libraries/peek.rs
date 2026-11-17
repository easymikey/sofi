//! A command that plans the jobs and reports each one as its `Debug` text, so
//! a test sees the jobs through the whole run.

use super::Library;
use crate::{
    command::{Command, generate::Generate},
    plan::{Plan, Project},
    report::Report,
};

/// The flags of `sofi gen`, planned as far as its jobs.
pub(super) struct Peek(pub(super) Generate);

impl Command for Peek {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        self.0.libraries(project).map(listed).report()
    }
}

/// `jobs` as a report that says one line per job.
fn listed(jobs: Vec<Library>) -> Report {
    Report { lines: jobs.into_iter().map(|job| format!("{job:?}")).collect(), ..Report::default() }
}

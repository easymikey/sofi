//! A command that plans the jobs and reports each one as its `Debug` text, so
//! a test sees the jobs through the whole run.

use alloc::collections::BTreeMap;

use super::Job;
use crate::{
    command::{Command, generate::Generate},
    plan::{Plan, Project},
    report::{Report, Verdict},
};

/// The flags of `sofi gen`, planned as far as its jobs.
pub(super) struct Peek(pub(super) Generate);

impl Command for Peek {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        self.0.jobs(project).map(listed).report()
    }
}

/// `jobs` as a report that says one line per job.
fn listed(jobs: Vec<Job>) -> Report {
    Report {
        files: BTreeMap::new(),
        lines: jobs.into_iter().map(|job| format!("{job:?}")).collect(),
        warnings: Vec::new(),
        verdict: Verdict::Clean,
    }
}

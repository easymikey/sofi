//! The file system side of a run: `read` gathers the inputs and `write`
//! carries out the effects a plan describes. With `packages`, the only
//! modules that touch the disk or the environment.
pub(crate) mod read;
pub(crate) mod write;

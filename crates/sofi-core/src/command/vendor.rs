//! `sofi vendor`: the flags. It has no plan yet; the binary still runs the old code.

use std::path::PathBuf;

/// Copies the JavaScript of the libraries into a directory a server serves.
#[derive(Debug, Clone, clap::Args)]
pub struct Vendor {
    /// The directory to write `<name>@<version>/...` into, for example `static/vendor`
    pub dir: PathBuf,
    /// The library's custom-elements.json; its package-lock.json is the nearest one above it [default: the path libraries and the `[pins]` of the config file]
    #[arg(long)]
    pub manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// The cache to read packages from; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

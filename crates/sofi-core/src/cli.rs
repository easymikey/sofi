//! CLI parsing and command planning.
//!
//! [`Cli`] describes commands accepted by the library. [`binary_command`]
//! also includes the offline diagnostic reader handled by the binary.

mod parse;
mod reference;

pub use self::{parse::binary_command, reference::reference};

// The flags of the commands the binary still runs itself: it names them here.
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
    registry::{RegistryAdd, RegistryCommand, RegistryDefault, RegistrySet},
    remove::Remove,
    sync::{Sync, SyncAssets},
    update::Update,
    vendor::Vendor,
    why::Why,
};

#[cfg(test)]
use alloc::collections::BTreeMap;
use std::{ffi::OsStr, path::PathBuf};

use clap::builder::{
    StringValueParser, TypedValueParser,
    styling::{AnsiColor, Styles},
};
use sofi_types::registry_url::RegistryUrl;

#[cfg(test)]
use crate::file::{self, File};
use crate::{
    command::Command,
    error,
    event::{Event, Verbosity},
    exchange::{Requests, Responses},
    plan::Plan,
    report::{Format, Report},
};

/// Clap's default validator echoes its input, which can contain credentials.
#[derive(Clone)]
pub(crate) struct RegistryValueParser;

impl TypedValueParser for RegistryValueParser {
    type Value = RegistryUrl;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<RegistryUrl, clap::Error> {
        let text = StringValueParser::new().parse_ref(cmd, arg, value)?;
        let error = match RegistryUrl::try_from(text.as_str()) {
            Ok(url) => return Ok(url),
            Err(error) => error,
        };
        Err(registry_error(cmd, arg, &error))
    }
}

fn registry_error(
    cmd: &clap::Command,
    arg: Option<&clap::Arg>,
    error: &dyn miette::Diagnostic,
) -> clap::Error {
    let help = error
        .help()
        .map(|help| help.to_string())
        .unwrap_or_else(|| "provide an absolute registry URL".to_owned());
    let label = arg.map(ToString::to_string).unwrap_or_else(|| "--registry <URL>".to_owned());
    // A preformatted clap error carries no source. Keep just the typed code,
    // never the rejected URL, alongside the redacted usage message.
    let mut failure = cmd.clone().error(
        clap::error::ErrorKind::ValueValidation,
        format!("invalid value for '{label}': {help}"),
    );
    let Some(code) = error.code() else { return failure };
    failure.insert(
        clap::error::ContextKind::Custom,
        clap::error::ContextValue::String(code.to_string()),
    );
    failure
}

/// Colours of the help, as cargo's.
const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Green.on_default().bold())
    .usage(AnsiColor::Green.on_default().bold())
    .literal(AnsiColor::Cyan.on_default().bold())
    .placeholder(AnsiColor::Cyan.on_default());

/// The command line, parsed.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_core::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "-q", "remove", "@acme/ui-kit"])?;
/// assert!(cli.quiet && !cli.verbose);
/// assert!(matches!(cli.command, Subcommand::Remove(_)));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, clap::Args)]
#[command(
    name = "sofi",
    version,
    about = "Typed Rust from the Custom Elements Manifest of a web component library.",
    long_about = None,
    styles = STYLES,
    after_help = "\
Examples:
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi gen
  $ sofi vendor static/vendor

Run `sofi <command> --help` for the flags and examples of a command.
Completions and man pages: `sofi completions <shell>`, `sofi man [command]`.
Documentation: https://github.com/easymikey/sofi/tree/main/docs"
)]
pub struct Cli {
    /// Print warnings and results only
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Print every file read and every request made
    #[arg(short, long, global = true)]
    pub verbose: bool,
    /// What to do.
    #[command(subcommand)]
    pub command: Subcommand,
}

/// Every command represented by [`Cli`].
#[derive(Debug, Clone, clap::Subcommand)]
pub enum Subcommand {
    /// Create an Axum, Maud and htmx app in a new directory.
    #[command(after_help = "Example: sofi new my-app")]
    New {
        /// Name of the new Cargo package and directory.
        name: String,
    },
    /// `sofi gen`.
    #[command(
        name = "gen",
        visible_alias = "generate",
        display_order = 8,
        about = "Write Rust code for each custom-elements.json",
        long_about = "Write Rust code for each custom-elements.json\n\n\
            Pass --manifest with --output to generate from specific manifests. By default, sofi reads sofi.toml and generates Rust for [dependencies] entries that specify an output. Files that are already up to date are left alone.\n\n\
            A tag glob of --only and --except takes `*` for any run of characters and `?` for one character. A --rename pattern takes `*` only: `?` is an error there. Every key of a [dependencies] entry is listed at https://github.com/easymikey/sofi/blob/main/docs/reference/sofi-toml.md.",
        after_help = "Examples:
  $ sofi gen
  $ sofi gen --manifest custom-elements.json -o src/elements.rs
  $ sofi gen --manifest a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check

Exit status: 0 clean, 1 drift under --check, 2 error.
Output formats: https://github.com/easymikey/sofi/blob/main/docs/reference/errors.md#json-output"
    )]
    Generate(Box<Generate>),
    /// `sofi init`.
    #[command(
        display_order = 0,
        about = "Put a library in the config file, and optionally write a build script",
        long_about = "Put a library in the config file, and optionally write a build script\n\n\
            Runs `sofi add` with the flags and defaults of init; it asks nothing, with a terminal or without one. The argument is a package from a registry or a library folder (a folder is checked like `sofi add` checks it). The backend is --backend, else html.\n\n\
            Use --build-rs in a Cargo project to generate bindings and bundle used components under OUT_DIR on cargo build. Works with a library folder or a pinned registry package. Writes a missing build.rs (prints the snippet for an existing script) and enables sofi's build feature in [build-dependencies]. Include ui.rs, place bundle_head_markup() once in the page head and serve the assets. Builds use the local cache; use sofi fetch on a new machine. --output and --build-rs exclude each other.\n\n\
            Without --build-rs, run sofi gen and sofi vendor or sofi sync for committed outputs. An existing sofi.toml is added to.",
        after_help = "Examples:
  $ sofi init @acme/ui-kit --backend maud --output src/ui.rs
  $ sofi init ../ui-kit --build-rs

Exit status: 0 done, 2 error."
    )]
    Init(Init),
    /// `sofi diff`.
    #[command(
        display_order = 9,
        about = "Compare the elements of two manifests",
        long_about = "Compare the elements of two manifests\n\n\
            Elements are compared as the generated Rust sees them. Exits 1 when a change is major.",
        after_help = "Examples:
  $ sofi diff old/custom-elements.json new/custom-elements.json
  $ sofi diff old.json new.json --only 'sl-*' --format json

Exit status: 0 no major change, 1 major change, 2 error.
Output formats: https://github.com/easymikey/sofi/blob/main/docs/reference/errors.md#json-output"
    )]
    Diff(Diff),
    /// `sofi lint`.
    #[command(
        display_order = 11,
        about = "Find unknown custom elements in HTML and maud files",
        long_about = "Find unknown custom elements in HTML and maud files\n\n\
            Checks HTML files and the maud `html!` blocks of `.rs` files against custom-elements.json manifests. By default, loads the libraries configured in sofi.toml (or --config); pass --manifest to check against a single explicit manifest. Exits 1 when anything is found.",
        after_help = "Examples:
  $ sofi lint templates/*.html
  $ sofi lint --manifest custom-elements.json templates/*.html
  $ sofi lint --manifest custom-elements.json src/pages.rs --format json

Exit status: 0 no findings, 1 markup findings, 2 command error.
Output formats: https://github.com/easymikey/sofi/blob/main/docs/reference/errors.md#json-output"
    )]
    Lint(Lint),
    /// `sofi fetch`.
    #[command(
        display_order = 4,
        about = "Download the pinned packages into the cache",
        long_about = "Download the pinned packages into the cache\n\n\
            A library's dependencies are not in a node_modules: `sofi gen` reads their types from this cache, at the versions [pins] holds, for registry and path dependencies alike, and never uses the network. `sofi fetch` fills the cache from the registry the Sofi config or .npmrc routes each package to, checks each tarball against the pin's integrity hash, and skips packages that are already there. `sofi add`, `update` and `init` fetch the same way. A path library's dependency that is not pinned or not cached is a problem naming it: run `sofi add` or `sofi fetch`.\n\n\
            With --manifest (no config file) the packages are the `dependencies` and `peerDependencies` of the nearest package.json above the manifest, resolved through the registry like a registry library's; no lockfile of the library is read, so the versions can differ from the ones its author locked.\n\n\
            A package is at <cache>/npm/<algorithm>/<hex>/, named by the integrity of its tarball (sha512 and the digest in lowercase hex). `sofi fetch` unpacks into a sibling directory and renames it into place only after the tarball matched the integrity, without storing a separate verification marker. A cache hit requires real algorithm and digest directories and a regular `package.json`. A symlink at any of those three levels counts as a miss, including for type resolution, import maps and Cargo builds. Keep the cache root trusted: these checks do not rehash extracted files or protect against concurrent changes. `sofi gen`, `sofi vendor` and a later `sofi fetch` look for the directory of the integrity of the pin; a package that is not there is fetched again or reported as not cached. Directories named <name>@<version> from an older sofi are ignored.",
        after_help = "Examples:
  $ sofi fetch
  $ sofi fetch --manifest ui/custom-elements.json

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error."
    )]
    Fetch(Fetch),
    /// `sofi vendor`.
    #[command(
        display_order = 10,
        about = "Copy the JavaScript of the libraries into a directory a server serves",
        long_about = "Copy the JavaScript of the libraries into a directory a server serves\n\n\
            Copies what the generated import map points at: the built files of the libraries and their dependencies, from the cache into <dir>/<name>@<version>/, so the web server can serve it under the import base (/vendor by default). Run `sofi fetch` first: a package the cache lacks, or holds with another integrity, is an error (`<name> <version> is not in the cache`, then `help: run sofi fetch`). Files that are already up to date are left alone. The paths an entry lists under `assets` in the config file (`\"@acme/ui\" = { version = \"^2\", assets = [\"dist/assets\"] }`) are copied too, whatever their files are, to the same place under the package; a path the package lacks is an error.",
        after_help = "Examples:
  $ sofi vendor static/vendor
  $ sofi vendor static/vendor --manifest ui/custom-elements.json

Exit status: 0 done, 2 error."
    )]
    Vendor(Vendor),
    /// `sofi add`.
    #[command(
        display_order = 1,
        about = "Add a library from an npm registry or a folder",
        long_about = "Add a library from an npm registry or a folder\n\n\
            `sofi add <name>[@range]` resolves the library and everything it needs from the registries the Sofi config or .npmrc routes each package to, with the ranges of the other registry dependencies of sofi.toml and what its path libraries depend on kept satisfied, then fetches the packages into the cache. It writes the entry `\"<name>\" = { version, backend, output }` and replaces [pins] with the exact version and integrity of every package of the tree. A name with no range gets `^<version picked>`; a given range is written as given. The rest of the file, comments and formatting included, is kept, and a missing sofi.toml is created. The default output is src/<package name without its scope>.rs.\n\n\
            Adding a name that is already in [dependencies] changes only the keys given as flags (and the range, when one is given) and resolves again. --registry appends `@scope:registry=URL` to the .npmrc next to the config file, creating it, unless the line is there; it needs a scoped name, and it never writes a token. A scope with a different registry set in the Sofi config rejects --registry. A registry that requires a missing token prints the .npmrc line to add. When the registry serves a pinned version with another integrity than its pin, `sofi add` stops with `the registry changed the tarball of <name> <version>` and writes nothing; --accept-tarball-change pins the new integrity.\n\n\
            `sofi add <dir>`, where the argument starts with `.`, `/` or `~` or names an existing directory beside the config file, adds a path dependency: the key is the `name` of the directory's package.json, which must have a `customElements` field (an error naming the file otherwise, and nothing is written), and the entry is `\"<name>\" = { path = \"<dir as given, relative to the config file>\", backend, output }` with the same defaults and flags. Every root is resolved again so [pins] stays right: the ranges of the registry entries, and the `dependencies` and `peerDependencies` of the package.json of every path library, the new one included (`optionalDependencies` and `devDependencies` are skipped), as Deno resolves a path dependency through the project's pins. The pins of the whole tree are fetched into the cache. The library needs no package-lock.json, and none is read. Two roots that ask incompatible ranges of one package are an error naming both askers, such as `@acme/legacy@1.0.0` and `@sofi-fixtures/ui-kit@1.0.0 (path ../ui-kit)`. --registry with a directory is an error.",
        after_help = "Examples:
  $ sofi add @acme/ui-kit
  $ sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  $ sofi add @acme/ui-kit --registry https://npm.acme.dev/
  $ sofi add ../ui-kit
  $ sofi add lit --format json

A line is printed for each pin that is new (`+ lit 3.2.1`) or changed (`~ lit 3.1.0 -> 3.2.1`), and `+ <name> (path <dir>)` for a path dependency.
With --format json, stdout contains one object per changed pin. The kinds `added`, `repacked` and `pruned` have `name` and `version`. The kind `updated` has `name`, `from` and `to` with the old and new versions. When no pins change, stdout is empty. Progress and diagnostics go to stderr.
Exit status: 0 done, 2 error."
    )]
    Add(Add),
    /// `sofi registry`.
    #[command(
        subcommand,
        display_order = 16,
        about = "Manage npm registry routes in the Sofi config"
    )]
    Registry(RegistryCommand),
    /// `sofi remove`.
    #[command(
        display_order = 2,
        about = "Remove a library and the pins nothing requests any more",
        long_about = "Remove a library and the pins nothing requests any more\n\n\
            `sofi remove <name>` deletes the [dependencies] entry <name>, resolves the roots that remain with every current pin held at its version, and replaces [pins]: packages nothing needs any more are dropped. The rest of the file, comments included, is kept. The generated Rust file is left alone: it is named (`src/ui.rs is no longer generated; delete it if unused`). Files vendored by `sofi vendor` are not touched either, because sofi does not record the directory. A name that is not in [dependencies] is an error listing the names the file has, and nothing is written.\n\n\
            When the registry cannot be reached, `sofi remove` still deletes the entry, keeps every pin with its stored integrity and prints the warning `cannot prune the pins` with the error as its cause and the help `run sofi update`.",
        after_help = "Examples:
  $ sofi remove @acme/ui-kit
  $ sofi remove @acme/ui-kit --format json

A line `- name version` is printed for each pin dropped. With --format json, stdout contains one `pruned` object with `name` and `version` per pin and an `unused_output` object with `path` when the entry had a generated file. Pruning warnings are JSON diagnostics on stderr with `kind` set to `warning`.
Exit status: 0 done, 2 error."
    )]
    Remove(Remove),
    /// `sofi update`.
    #[command(
        display_order = 3,
        about = "Move the pinned versions to the newest the ranges allow",
        long_about = "Move the pinned versions to the newest the ranges allow\n\n\
            `sofi update [<name>...]` resolves again within the ranges of [dependencies] and never rewrites a range, as `cargo update` does. The pins of the named packages and of everything their trees need are ignored, so those move to the newest versions the ranges allow; every other pin is held. With no name every pin is free. The packages that are new are fetched into the cache and [pins] is replaced.\n\n\
            It prints `~ <name> <old> -> <new>` for each pin that moved (`+` for a new pin, `-` for a dropped one), then, for each dependency whose own version moved, the element changes between its old and new manifest of the cache, as `sofi diff` prints them (`major <ui-button> attribute ...`, `minor <ui-card> element added`). When no pin moves it prints `everything is current` and writes nothing. A name that is neither a [dependencies] key nor a [pins] key is an error. Resolution errors keep their .npmrc help line. A pinned version whose tarball the registry changed stops the update, as `sofi add` does, unless --accept-tarball-change is given.",
        after_help = "Examples:
  $ sofi update
  $ sofi update @acme/ui-kit
  $ sofi update @acme/ui-kit --format json

With --format json, stdout contains the same pin records as `add`, followed by element records with `kind` set to `change` and the fields `package`, `magnitude`, `tag` and `change`. When no pins change, stdout is empty. Progress and diagnostics go to stderr.
Exit status: 0 done, 2 error."
    )]
    Update(Update),
    /// `sofi why`.
    #[command(
        display_order = 5,
        about = "Show which entries pull a package in",
        long_about = "Show which entries pull a package in\n\n\
            `sofi why <package>` resolves the tree of [dependencies] as `sofi update` does and prints, for each entry that reaches the package, the chain from the entry down to it: `@acme/ui-kit > lit`. A path library is an entry too, and the packages its package.json asks for start its chain. A package that no entry reaches is an error that lists the entries. With --format json it prints one `{\"kind\": \"chain\", \"package\": ..., \"chain\": [...]}` object per line.",
        after_help = "Examples:
  $ sofi why lit
  $ sofi why @acme/icons --format json

Exit status: 0 done, 2 error, also when no entry requests the package."
    )]
    Why(Why),
    /// `sofi outdated`.
    #[command(
        display_order = 12,
        about = "Show where each pin stands against the newest version",
        long_about = "Show where each pin stands against the newest version\n\n\
            Resolves every registry entry of [dependencies] for any version and tells it with its pin: `<name> <pin> -> <newest>` when the pin is behind, `<name> <pin> up to date`, or `<name> not pinned, newest <newest>`. The newest version is the `latest` tag of the registry, else the highest version; the range of sofi.toml does not limit it. With --format json each entry is `{\"kind\":\"outdated\"|\"current\"|\"unpinned\",\"name\",\"pinned\",\"newest\"}`, `pinned` being null without a pin. Nothing is written. A config file with no registry entry is an error.",
        after_help = "Examples:
  $ sofi outdated
  $ sofi outdated --format json

Exit status: 0 done, 2 error."
    )]
    Outdated(Outdated),
    /// `sofi pins`.
    #[command(
        display_order = 6,
        about = "List the pinned versions of the config",
        long_about = "List the pinned versions of the config\n\n\
            Lists the versions [pins] of the config holds, one `<name> <version>` line per pin in the order of the names. It reads the config alone: nothing is fetched and nothing is written. With --format json each line is `{\"kind\":\"pin\",\"name\":\"...\",\"version\":\"...\"}`. A config file that is not there is an error.",
        after_help = "Examples:
  $ sofi pins
  $ sofi pins --format json

Exit status: 0 done, 2 error."
    )]
    Pins(Pins),
    /// `sofi audit`.
    #[command(
        display_order = 13,
        about = "Show the advisories of the pinned packages",
        long_about = "Show the advisories of the pinned packages\n\n\
            Resolves the pinned tree of sofi.toml and asks the registry of each package, through npm's bulk advisory endpoint, what it warns of the pinned version. Each advisory is a line `<name> <version>: <id> <title>`; with --format json it is `{\"kind\":\"advisory\",\"name\",\"version\",\"id\",\"title\"}`. Nothing is written. A registry that has no such endpoint is an error.",
        after_help = "Examples:
  $ sofi audit
  $ sofi audit --format json

Exit status: 0 no advisory, 1 advisory, 2 error."
    )]
    Audit(Audit),
    /// `sofi prune`.
    #[command(
        display_order = 7,
        about = "Drop the pins no entry needs any more",
        long_about = "Drop the pins no entry needs any more\n\n\
            Resolves the entries of [dependencies] with every pin held and drops from [pins] each package the search did not pick, printing `- <name> <version>` for each (`{\"kind\":\"pruned\",\"name\",\"version\"}` with --format json). A pin that stays is written as it was. When every pin is needed it prints `nothing to prune` (`{\"kind\":\"nothing_to_prune\"}` with --format json), writes nothing and succeeds. --dry-run says what would be written and writes nothing.",
        after_help = "Examples:
  $ sofi prune
  $ sofi prune --dry-run

Exit status: 0 done, also when every pin is needed; 2 error."
    )]
    Prune(Prune),
    /// `sofi build`.
    #[command(
        display_order = 10,
        about = "Build bindings and bundled assets into Cargo's OUT_DIR",
        long_about = "Build bindings and bundled assets into Cargo's OUT_DIR\n\n\
            Synchronizes the project's used custom-element bindings and bundled browser assets into the output directory using the local Sofi cache.",
        after_help = "Examples:
  $ sofi build --out-dir target/sofi-out
  $ sofi build --workspace . --out-dir \"$OUT_DIR\" --emit-cargo-rerun

Exit status: 0 done, 2 error."
    )]
    Build(Build),
    /// `sofi sync`.
    #[command(
        display_order = 10,
        about = "Fetch packages, scan used components, vendor or bundle JS, and generate Rust bindings",
        long_about = "Fetch packages, scan used components, vendor or bundle JS, and generate Rust bindings\n\n\
            Runs the full project workflow configured in sofi.toml: fetches pinned packages into the cache (unless --offline is set), scans project sources when --used or [vendor] used = true is set, copies or bundles reachable ESM files into [vendor].dir when [vendor] is configured, and generates Rust bindings (rewriting IMPORT_MAP to the bundle URL when bundled). With --check, writes nothing and exits 1 if any vendored output or generated Rust file differs.",
        after_help = "Examples:
  $ sofi sync
  $ sofi sync --used --bundle
  $ sofi sync --offline
  $ sofi sync --check

Exit status: 0 clean, 1 drift under --check, 2 error."
    )]
    Sync(Sync),
    /// `sofi completions`.
    #[command(
        display_order = 14,
        about = "Print the completion script of a shell",
        long_about = "Print the completion script of a shell\n\n\
            The script is built from the flags of the command line, so it always matches the binary. Write it where the shell looks for completions.",
        after_help = "Examples:
  $ sofi completions bash > ~/.local/share/bash-completion/completions/sofi
  $ sofi completions zsh > ~/.zfunc/_sofi
  $ sofi completions fish > ~/.config/fish/completions/sofi.fish

Exit status: 0 done."
    )]
    Completions(Completions),
    /// `sofi man`.
    #[command(
        display_order = 15,
        about = "Print the man page of sofi or of one command",
        long_about = "Print the man page of sofi or of one command\n\n\
            The page is roff, built from the flags of the command line, so it always matches the binary. With no argument it is the page of `sofi`; a command name prints the page of that command.",
        after_help = "Examples:
  $ sofi man > sofi.1
  $ sofi man gen > sofi-gen.1

Exit status: 0 done, 2 no such command."
    )]
    Man(Man),
}

/// The flags of `sofi build`.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_core::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from([
///     "sofi",
///     "build",
///     "--workspace",
///     "app",
///     "--out-dir",
///     "out",
///     "--emit-cargo-rerun",
/// ])?;
/// assert!(matches!(
///     cli.command,
///     Subcommand::Build(ref args)
///         if args.workspace == std::path::Path::new("app")
///             && args.out_dir.as_deref() == Some(std::path::Path::new("out"))
///             && args.emit_cargo_rerun
/// ));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, clap::Args)]
pub struct Build {
    /// Project directory containing `Cargo.toml` or `sofi.toml`
    #[arg(long, value_name = "DIR", default_value = ".")]
    pub workspace: PathBuf,
    /// Output directory for generated bindings and bundled assets (defaults to `OUT_DIR`)
    #[arg(long, value_name = "DIR")]
    pub out_dir: Option<PathBuf>,
    /// Print Cargo `rerun-if-env-changed` and `rerun-if-changed` directives to stdout
    #[arg(long)]
    pub emit_cargo_rerun: bool,
}

/// The flags of `sofi completions`.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use clap_complete::Shell;
/// # use sofi_core::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "completions", "fish"])?;
/// assert!(matches!(cli.command, Subcommand::Completions(ref args) if args.shell == Shell::Fish));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, clap::Args)]
pub struct Completions {
    /// The shell to write the script for
    pub shell: clap_complete::Shell,
}

/// The flags of `sofi man`.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_core::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "man", "gen"])?;
/// assert!(matches!(cli.command, Subcommand::Man(ref args) if args.command.as_deref() == Some("gen")));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, clap::Args)]
pub struct Man {
    /// The command to print the page of, for example `gen`; none prints the page of `sofi`
    pub command: Option<String>,
    /// Write the page of `sofi` and of every command into this directory, as `sofi.1` and `sofi-<command>.1`
    #[arg(long, conflicts_with = "command")]
    pub dir: Option<PathBuf>,
}

/// The token that opens a project: only this module makes one, so no other
/// file of the crate plans a second project.
#[derive(Debug)]
pub struct Opening(());

impl Opening {
    /// The token, for [`execute`] alone.
    const fn new() -> Self {
        Self(())
    }
}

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

/// Plans the command line over `answers`: what the plan stopped at, or its
/// end. `None` for a command that has no plan yet, or none to make, which
/// the binary runs itself.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_core::{Responses, Cli, Request, Round, execute};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "remove", "kit"])?;
/// let round = execute(cli, &Responses::default());
/// assert!(matches!(
///     round,
///     Some(Round::Requests { ref requests, .. }) if requests.contains(&Request::Read("sofi.toml".into()))
/// ));
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn execute(Cli { quiet, verbose, command }: Cli, responses: &Responses) -> Option<Round> {
    let verbosity = Verbosity::from((quiet, verbose));
    match command {
        Subcommand::Add(add) => Some(run(add, responses, verbosity)),
        Subcommand::Registry(RegistryCommand::Set(set)) => Some(run(set, responses, verbosity)),
        Subcommand::Registry(RegistryCommand::Add(add)) => Some(run(add, responses, verbosity)),
        Subcommand::Registry(RegistryCommand::Default(default)) => {
            Some(run(default, responses, verbosity))
        }
        Subcommand::Remove(remove) => Some(run(remove, responses, verbosity)),
        Subcommand::Update(update) => Some(run(update, responses, verbosity)),
        Subcommand::Why(why) => Some(run(why, responses, verbosity)),
        Subcommand::Outdated(outdated) => Some(run(outdated, responses, verbosity)),
        Subcommand::Pins(pins) => Some(run(pins, responses, verbosity)),
        Subcommand::Audit(audit) => Some(run(audit, responses, verbosity)),
        Subcommand::Prune(prune) => Some(run(prune, responses, verbosity)),
        Subcommand::Lint(lint) => Some(run(lint, responses, verbosity)),
        Subcommand::Diff(diff) => Some(run(diff, responses, verbosity)),
        Subcommand::Fetch(fetch) => Some(run(fetch, responses, verbosity)),
        Subcommand::Init(init) => Some(run(init, responses, verbosity)),
        Subcommand::Generate(generate) => {
            generate.uses_config_jobs().then(|| run(*generate, responses, verbosity))
        }
        Subcommand::Vendor(vendor) => Some(run(vendor, responses, verbosity)),
        Subcommand::Sync(sync) => Some(run(sync, responses, verbosity)),
        Subcommand::Build(_)
        | Subcommand::New { .. }
        | Subcommand::Completions(_)
        | Subcommand::Man(_) => None,
    }
}

/// Plans `command` over `responses`, telling what `verbosity` shows.
pub(crate) fn run<C: Command>(command: C, responses: &Responses, verbosity: Verbosity) -> Round {
    Plan::open(responses, verbosity, &Opening::new()).plan(command)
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
mod tests {
    use std::path::PathBuf;

    use clap::{CommandFactory, Parser};
    use sofi_types::codegen::Backend;

    use crate::{
        TestResult,
        cli::{Cli, Subcommand, execute, pending_requests},
        exchange::Responses,
    };

    #[test]
    fn the_command_line_has_no_flag_twice() {
        Cli::command().debug_assert();
    }

    #[rstest::rstest]
    #[case("add")]
    #[case("init")]
    fn registry_errors_explain_the_problem_without_echoing_the_input(#[case] command: &str) {
        let error = Cli::try_parse_from([
            "sofi",
            command,
            "@acme/kit",
            "--registry",
            "https://fixture-user:fixture-password@registry.example",
        ])
        .unwrap_err();
        let message = error.to_string();
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
        assert!(message.contains("--registry <URL>") && message.contains("remove the user name"));
        assert!(!message.contains("fixture-user") && !message.contains("fixture-password"));
    }

    #[test]
    fn a_command_without_a_plan_is_left_to_the_caller() -> TestResult {
        let cli =
            Cli::try_parse_from(["sofi", "gen", "--output", "out.rs", "--manifest", "a.json"])?;
        assert!(execute(cli, &Responses::default()).is_none());
        Ok(())
    }

    #[test]
    fn init_without_a_spec_is_refused_by_clap() {
        let parsed = Cli::try_parse_from(["sofi", "init"]);
        assert_eq!(
            parsed.err().map(|error| error.kind()),
            Some(clap::error::ErrorKind::MissingRequiredArgument)
        );
    }

    #[test]
    fn the_global_flags_come_before_or_after_the_command() -> TestResult {
        let before = Cli::try_parse_from(["sofi", "-v", "remove", "kit"])?;
        let after = Cli::try_parse_from(["sofi", "remove", "kit", "-v"])?;
        assert!(before.verbose && after.verbose);
        let both = Cli::try_parse_from(["sofi", "-q", "-v", "remove", "kit"]);
        assert_eq!(
            both.err().map(|error| error.kind()),
            Some(clap::error::ErrorKind::ArgumentConflict)
        );
        Ok(())
    }

    #[test]
    fn updating_a_parse_checks_flags_on_both_sides_of_the_command() -> TestResult {
        let mut cli = Cli::try_parse_from(["sofi", "gen"])?; // mut: clap updates a parsed command in place
        let result = cli.try_update_from(["sofi", "-v", "generate", "--verbose"]);
        assert_eq!(result.unwrap_err().kind(), clap::error::ErrorKind::ArgumentConflict);
        assert!(!cli.verbose);
        cli.try_update_from(["sofi", "-v", "generate"])?;
        assert!(cli.verbose);
        Ok(())
    }

    /// How many events the first round of `sofi <flag> remove kit` told.
    fn event_count(flag: &str) -> TestResult<usize> {
        let cli = Cli::try_parse_from(["sofi", flag, "remove", "kit"])?;
        let round = execute(cli, &Responses::default()).ok_or("no plan")?;
        Ok(pending_requests(round).map(|(_, count)| count).unwrap_or(0))
    }

    #[test]
    fn the_quiet_run_tells_less_than_the_verbose_one() -> TestResult {
        assert_eq!((event_count("-q")?, event_count("-v")?), (0, 3));
        Ok(())
    }

    #[test]
    fn add_accepts_short_output_flag() -> TestResult {
        let cli = Cli::try_parse_from([
            "sofi",
            "add",
            "@acme/ui",
            "--backend",
            "maud",
            "-o",
            "src/ui.rs",
        ])?;
        assert!(matches!(
            cli.command,
            Subcommand::Add(ref add)
                if add.backend == Some(Backend::Maud)
                    && add.output == Some(PathBuf::from("src/ui.rs"))
        ));
        Ok(())
    }
}

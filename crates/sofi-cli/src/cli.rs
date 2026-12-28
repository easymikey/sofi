//! Command-line grammar, usage and reference documentation.
mod args;
mod parse;
mod reference;

use std::{ffi::OsStr, path::PathBuf};

use clap::builder::{
    StringValueParser, TypedValueParser,
    styling::{AnsiColor, Styles},
};
use sofi_core::registry_url::RegistryUrl;

pub use self::{
    args::{
        Add, Audit, BindingOptions, Diff, Fetch, Generate, Init, Lint, Outdated, Pins, Prune,
        RegistryAdd, RegistryCommand, RegistryDefault, RegistrySet, Remove, Sync, SyncAssets,
        Update, Vendor, Why,
    },
    parse::binary_command,
    reference::reference,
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
        RegistryUrl::try_from(text.as_str()).map_err(|error| registry_error(cmd, arg, &error))
    }
}

fn registry_error(
    cmd: &clap::Command,
    arg: Option<&clap::Arg>,
    error: &dyn sofi_core::diagnostics::Diagnostic,
) -> clap::Error {
    let help = error.help().unwrap_or_else(|| "provide an absolute registry URL".into());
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
        clap::error::ContextValue::String(code.to_owned()),
    );
    failure
}

/// Colours of the help, as cargo's.
const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Green.on_default().bold())
    .usage(AnsiColor::Green.on_default().bold())
    .literal(AnsiColor::Cyan.on_default().bold())
    .placeholder(AnsiColor::Cyan.on_default());

/// Parsed command-line arguments for the `sofi` CLI.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_cli::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "-q", "remove", "@acme/ui-kit"])?;
/// assert!(cli.quiet && matches!(cli.command, Subcommand::Remove(_)));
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
Documentation: https://github.com/easymikey/sofi/blob/main/docs/reference/cli.md"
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

// Keep the full grammar for `sofi help`, man pages, completions and the reference.
pub(crate) fn with_root_help(command: clap::Command) -> clap::Command {
    const MAIN: [&str; 8] = ["new", "init", "add", "remove", "update", "sync", "build", "lint"];
    // Only inspect the prefix. Leave validation, including non-UTF-8 paths, to the full grammar.
    #[derive(clap::Parser)]
    #[command(disable_help_flag = true)]
    struct HelpArgs {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    }
    let Ok(HelpArgs { args }) = <HelpArgs as clap::Parser>::try_parse() else { return command };
    let root_help = args
        .into_iter()
        .take_while(|arg| arg != "help" && command.find_subcommand(arg).is_none())
        .any(|arg| arg == "-h" || arg == "--help");
    if !root_help {
        return command;
    }
    // Keep the extended color explanation in `sofi help` so both flags stay compact.
    let mut summary = command.mut_arg("color", |arg| arg.long_help(None));
    // Build first so the generated `help` entry can be hidden without disabling it.
    summary.build();
    summary
        .mut_subcommands(|sub| match MAIN.iter().position(|name| *name == sub.get_name()) {
            Some(order) => sub.display_order(order),
            None => sub.hide(true),
        })
        .after_help("Run `sofi help` for all commands or `sofi <command> --help` for details.")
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
            Runs `sofi add` with the flags and defaults of init; it asks nothing, with a terminal or without one. The argument is a package from a registry or a library folder (a folder is checked like `sofi add` checks it). Use --backend to choose a backend. New configurations default to maud; existing configurations keep their settings and default to html.\n\n\
            Use --build-rs in a Cargo project to generate bindings and bundle used components under OUT_DIR on cargo build. Works with a library folder or a pinned registry package. Creates a missing default build.rs and enables sofi's build feature in [build-dependencies]. Existing scripts, custom paths and build = false get manual instructions instead of a new script. Include the configured [build].module (default ui.rs), place bundle_head_markup() once in the page head and serve the assets. Builds use the local cache; use sofi fetch on a new machine. --output and --build-rs exclude each other.\n\n\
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
            A library's dependencies are not in a node_modules: `sofi gen` reads their types from this cache, at the versions [pins] holds, for registry and path dependencies alike, and never uses the network. `sofi fetch` fills the cache from the registry the Sofi config routes each package to, checks each tarball against the pin's integrity hash, and skips packages that are already there. `sofi add`, `update` and `init` fetch the same way. A path library's dependency that is not pinned or not cached is a problem naming it: run `sofi add` or `sofi fetch`.\n\n\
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
            `sofi add <name>[@range]` resolves the library and everything it needs from the registries the Sofi config routes each package to, with the ranges of the other registry dependencies of sofi.toml and what its path libraries depend on kept satisfied, then fetches the packages into the cache. It writes the entry `\"<name>\" = { version, backend, output }` and replaces [pins] with the exact version and integrity of every package of the tree. A name with no range gets `^<version picked>`; a given range is written as given. The rest of the file, comments and formatting included, is kept, and a missing sofi.toml is created. The default output is src/<package name without its scope>.rs.\n\n\
            Adding a name that is already in [dependencies] changes only the keys given as flags (and the range, when one is given) and resolves again. --registry writes a scope route under `[registries]` in the Sofi config file, creating it if needed; it needs a scoped name, and it never writes a token. A scope with a different registry set in the Sofi config rejects --registry. A registry that requires credentials prints the `SOFI_REGISTRY_*` / `SOFI_REGISTRIES_<NAME>_*` environment variables to set. When the registry serves a pinned version with another integrity than its pin, `sofi add` stops with `the registry changed the tarball of <name> <version>` and writes nothing; --accept-tarball-change pins the new integrity.\n\n\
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
            It prints `~ <name> <old> -> <new>` for each pin that moved (`+` for a new pin, `-` for a dropped one), then, for each dependency whose own version moved, the element changes between its old and new manifest of the cache, as `sofi diff` prints them (`major <ui-button> attribute ...`, `minor <ui-card> element added`). When no pin moves it prints `everything is current` and writes nothing. A name that is neither a [dependencies] key nor a [pins] key is an error. Resolution errors keep their registry help line. A pinned version whose tarball the registry changed stops the update, as `sofi add` does, unless --accept-tarball-change is given.",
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
    /// `sofi css`.
    #[command(
        display_order = 10,
        about = "Write a content-hashed stylesheet from one local CSS file",
        long_about = "Write a content-hashed stylesheet from one local CSS file\n\n\
            No project configuration, Node, or JS build is needed. Use relative paths without `..` or symbolic links. The filename uses the first 12 hex digits of the final SHA-256 digest. Older hashes are not removed.\n\n\
            Sofi does not fetch, bundle or rebase `@import` or `url()` references. Serve the result at the original URL directory or mirror the referenced files relative to the new stylesheet URL.",
        after_help = "Examples:
  $ sofi css styles/app.css --out-dir dist
  $ sofi css styles/app.css --out-dir dist --minify --max-bytes 20000 --check

Exit status: 0 clean, 1 drift under --check, 2 error (including budget exceeded)."
    )]
    Css(Css),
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

/// Selects a single local stylesheet and its output policy.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_cli::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "css", "app.css", "--out-dir", "dist", "--check"])?;
/// assert!(matches!(cli.command, Subcommand::Css(args) if args.check && !args.minify));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, clap::Args)]
pub struct Css {
    /// Local `.css` file
    #[arg(value_hint = clap::ValueHint::FilePath)]
    pub input: PathBuf,
    /// Directory for `<stem>.<hash>.css`
    #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    pub out_dir: PathBuf,
    /// Run the native `lightningcss` CLI from PATH (never downloaded by Sofi)
    #[arg(long)]
    pub minify: bool,
    /// Reject output larger than this many bytes before writing
    #[arg(long, value_name = "N")]
    pub max_bytes: Option<usize>,
    /// Report missing or changed output without writing
    #[arg(long)]
    pub check: bool,
}

/// Flags for `sofi build`.
///
/// # Examples
///
/// ```
/// # use clap::Parser;
/// # use sofi_cli::{Cli, Subcommand};
/// # fn main() -> Result<(), clap::Error> {
/// let cli = Cli::try_parse_from(["sofi", "build", "--out-dir", "out", "--emit-cargo-rerun"])?;
/// assert!(matches!(cli.command, Subcommand::Build(ref args) if args.emit_cargo_rerun));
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
    /// Generate an Axum 0.8 asset router with debug-only live reload
    #[arg(long)]
    pub axum: bool,
    /// Print Cargo rebuild directives and warnings to stdout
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
/// # use sofi_cli::{Cli, Subcommand};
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
/// # use sofi_cli::{Cli, Subcommand};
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

#[cfg(test)]
mod tests;

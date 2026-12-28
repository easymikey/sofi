//! Parse-only options. Each command converts to its typed planner input.

use std::path::PathBuf;

use clap::builder::TypedValueParser as _;
use sofi_core::{
    cli::{self, Spec},
    codegen::{Backend, Layout, Loader, RenameRule, TagGlob},
    registry_url::RegistryUrl,
    report::Format,
};

use crate::cli::RegistryValueParser;

// Keep clap's spelling and per-value help local, but return the actual domain values.
macro_rules! values {
    ($parser:ident, $ty:ident { $( $(#[$attr:meta])* $variant:ident ),+ $(,)? }) => {
        pub(in crate::cli) fn $parser() -> impl clap::builder::TypedValueParser<Value = $ty> {
            #[derive(Clone, clap::ValueEnum)]
            enum Value { $( $(#[$attr])* $variant ),+ }
            clap::value_parser!(Value).map(|v| match v { $(Value::$variant => $ty::$variant),+ })
        }
    };
}
values!(
    backend_parser,
    Backend {
        /// Plain markup strings.
        Html,
        /// `maud::Render` impls.
        Maud,
        /// A component per element.
        Dioxus,
        /// A module of leptos components.
        Leptos,
    }
);
values!(
    loader_parser,
    Loader {
        /// Generate import map and module script helpers.
        ImportMap,
        /// The page loads the library's bundle itself.
        Bundle,
    }
);
values!(
    layout_parser,
    Layout {
        /// A file per manifest.
        File,
        /// A directory with `mod.rs` and a file per element.
        Modules,
        /// As `modules`, each module behind a cargo feature named after its tag.
        Features,
    }
);
values!(
    format_parser,
    Format {
        /// Human-readable lines.
        Text,
        /// One JSON object per line.
        Json,
    }
);

macro_rules! input {
    ($name:ident { $($field:ident),* }) => {
        impl From<$name> for cli::$name {
            fn from(args: $name) -> Self { Self { $($field: args.$field),* } }
        }
    };
}

/// Adds a library from an npm registry or a folder.
#[derive(Debug, Clone, clap::Args)]
pub struct Add {
    /// `name` or `name@range` (`@scope/name@range` for a scoped package), or a library folder (starting with `.`, `/` or `~`, or an existing one beside the config file). No range keeps the entry's range, else `^` and the version picked is written
    #[arg(value_parser = str::parse::<Spec>)]
    pub spec: Spec,
    /// What the generated code plugs into [default: the entry's, else html]
    #[arg(long, value_parser = backend_parser())]
    pub backend: Option<Backend>,
    /// Where the generated code is written.
    #[arg(
        short,
        long,
        value_name = "PATH",
        value_hint = clap::ValueHint::AnyPath,
        help = "A `.rs` file, or a directory [default: the entry's, else src/<package name>.rs]"
    )]
    pub output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file, never a token
    #[arg(long, value_name = "URL", value_parser = RegistryValueParser)]
    pub registry: Option<RegistryUrl>,
    /// The config file to write; created when missing
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How changed pins are printed: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    #[arg(long)]
    pub accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

impl From<Add> for cli::Add {
    fn from(args: Add) -> Self {
        let mut add = Self::new(args.spec);
        add.backend = args.backend;
        add.output = args.output;
        add.registry = args.registry;
        add.config = args.config;
        add.format = args.format;
        add.accept_tarball_change = args.accept_tarball_change;
        add.cache = args.cache;
        add
    }
}

/// Tells what the registries warn of each package the config resolves to.
#[derive(Debug, Clone, clap::Args)]
pub struct Audit {
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the advisories are printed
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
}
input!(Audit { config, format });

/// Compares the elements of two manifests.
#[derive(Debug, Clone, clap::Args)]
pub struct Diff {
    /// The custom-elements.json before the change
    pub old: PathBuf,
    /// The custom-elements.json after the change
    pub new: PathBuf,
    /// Directory both manifests' module paths are relative to, searched for `.d.ts` files [default: none]
    #[arg(long)]
    pub types: Option<PathBuf>,
    /// Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS")]
    pub only: Vec<TagGlob>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS")]
    pub except: Vec<TagGlob>,
    /// How changes are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
}
input!(Diff { old, new, types, only, except, format });

/// Downloads the pinned packages into the cache.
#[derive(Debug, Clone, clap::Args)]
pub struct Fetch {
    /// The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the `[pins]` of the config file]
    #[arg(long, value_name = "PATH")]
    pub manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}
input!(Fetch { manifest, config, cache });

/// Writes the Rust modules of each job, and the custom data files.
#[derive(Debug, Clone, clap::Args)]
pub struct Generate {
    /// One or more custom-elements.json paths. Requires `--output`
    #[arg(long = "manifest", value_name = "PATH", action = clap::ArgAction::Set, num_args = 1.., requires = "output", conflicts_with = "config")]
    pub manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest
    #[arg(short, long, help_heading = "Output")]
    pub output: Option<PathBuf>,
    /// What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]
    #[arg(long, value_parser = backend_parser(), help_heading = "Output")]
    pub backend: Option<Backend>,
    /// How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]
    #[arg(long, value_parser = layout_parser(), help_heading = "Output")]
    pub layout: Option<Layout>,
    /// How the page loads the library: `import-map` generates import map and module script helpers, `bundle` leaves loading to the library's bundle [default: import-map]
    #[arg(long, value_parser = loader_parser(), help_heading = "Output")]
    pub loader: Option<Loader>,
    /// With the features layout, print the `[features]` table for Cargo.toml in text mode or a `features` record with `--format json`
    #[arg(long, help_heading = "Output")]
    pub print_features: bool,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long, help_heading = "Output")]
    pub types: Option<PathBuf>,
    /// Optional metadata and serialization in generated bindings.
    #[command(flatten)]
    pub bindings: BindingOptions,
    /// CSS files whose `--*` custom properties become `pub mod tokens` constants
    #[arg(long = "tokens", value_name = "PATH", action = clap::ArgAction::Set, num_args = 1.., help_heading = "Output")]
    pub tokens: Vec<PathBuf>,
    /// Only elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
    #[arg(long, action = clap::ArgAction::Set, num_args = 1.., value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub only: Vec<TagGlob>,
    /// Skip elements whose tag matches one of these globs (separated by spaces or commas) (`*` any text, `?` one character)
    #[arg(long, action = clap::ArgAction::Set, num_args = 1.., value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub except: Vec<TagGlob>,
    /// Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). The first rule that matches renames the tag; Rust names keep the original tag
    #[arg(long, action = clap::ArgAction::Set, num_args = 1.., value_name = "FROM=TO", help_heading = "Select elements")]
    pub rename: Vec<RenameRule>,
    /// Omit a literal tag prefix from generated Rust names, for example `sl-` for `sl-button`
    #[arg(long, value_name = "PREFIX", help_heading = "Select elements")]
    pub strip_prefix: Option<String>,
    /// Tree-shake generated bindings to components used in project sources
    #[arg(long, help_heading = "Select elements")]
    pub used: bool,
    /// Read manifests from `[dependencies]` entries with an `output`. Use `version` for a registry package or `path` for a local directory. A package used only for vendoring can omit both the manifest and `output`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml", help_heading = "Config")]
    pub config: PathBuf,
    /// Write nothing; exit 1 with a diff for each output that differs from the generated code
    #[arg(long, conflicts_with_all = ["vscode_data", "css_data"], help_heading = "Report")]
    pub check: bool,
    /// How diagnostics and drift are printed: `text` on stderr, or `json` for one object per line on stdout
    #[arg(long, value_parser = format_parser(), default_value = "text", help_heading = "Report")]
    pub format: Format,
    /// Also write VS Code `html.customData` JSON for the elements to this file
    #[arg(long, value_name = "PATH", help_heading = "Custom data")]
    pub vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file
    #[arg(long, value_name = "PATH", help_heading = "Custom data")]
    pub css_data: Option<PathBuf>,
    /// The package cache to read dependency types from; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

impl From<Generate> for cli::Generate {
    fn from(args: Generate) -> Self {
        Self {
            manifests: args.manifests,
            output: args.output,
            backend: args.backend,
            layout: args.layout,
            loader: args.loader,
            print_features: args.print_features,
            types: args.types,
            bindings: args.bindings.into(),
            tokens: args.tokens,
            only: args.only,
            except: args.except,
            rename: args.rename,
            strip_prefix: args.strip_prefix,
            used: args.used,
            config: args.config,
            check: args.check,
            format: args.format,
            vscode_data: args.vscode_data,
            css_data: args.css_data,
            cache: args.cache,
        }
    }
}

/// Optional metadata and serialization in generated bindings.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
pub struct BindingOptions {
    /// Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`)
    #[arg(long, help_heading = "Output")]
    pub meta: bool,
    /// Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union attribute enums
    #[arg(long, help_heading = "Output")]
    pub serde: bool,
}
input!(BindingOptions { meta, serde });

/// Adds what the arguments name with the flags' choices, or their defaults.
#[derive(Debug, Clone, clap::Args)]
pub struct Init {
    /// `name`, `name@range` or a library folder
    #[arg(value_parser = str::parse::<Spec>)]
    pub spec: Spec,
    /// What the generated code plugs into [default for new configs: maud]
    #[arg(long, value_parser = backend_parser())]
    pub backend: Option<Backend>,
    /// Where the generated code is written.
    #[arg(
        long,
        value_name = "PATH",
        value_hint = clap::ValueHint::AnyPath,
        conflicts_with = "build_rs",
        help = "A `.rs` file, or a directory [default: src/<package name>.rs]"
    )]
    pub output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file
    #[arg(long, value_name = "URL", value_parser = RegistryValueParser)]
    pub registry: Option<RegistryUrl>,
    /// Let build.rs regenerate the code.
    #[arg(long, help = "Let build.rs regenerate the code [default: commit the generated file]")]
    pub build_rs: bool,
    /// Configure `[vendor]` directory in `sofi.toml`
    #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    pub vendor: Option<PathBuf>,
    /// The config file to write; created when missing
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}
input!(Init { spec, backend, output, registry, build_rs, vendor, config, cache });

/// Finds unknown custom elements in HTML and maud files.
#[derive(Debug, Clone, clap::Args)]
pub struct Lint {
    /// The custom-elements.json the markup uses [default: libraries configured in `sofi.toml`]
    #[arg(long, value_name = "PATH", conflicts_with = "config")]
    pub manifest: Option<PathBuf>,
    /// Read libraries from this config file when `--manifest` is omitted
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long, requires = "manifest")]
    pub types: Option<PathBuf>,
    /// Rename tags as `sofi gen --rename` does, for example `sl-*=acme-*`; repeatable, the first rule that matches renames the tag
    #[arg(long, value_name = "FROM=TO")]
    pub rename: Vec<RenameRule>,
    /// How markup findings are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
    /// HTML files, and `.rs` files whose maud `html! { … }` blocks are checked
    #[arg(required = true)]
    pub files: Vec<PathBuf>,
    /// The package cache to read dependency manifests and types from; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}
input!(Lint { manifest, config, types, rename, format, files, cache });

/// Tells where each pin stands against the newest version offered.
#[derive(Debug, Clone, clap::Args)]
pub struct Outdated {
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the entries are printed
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
}
input!(Outdated { config, format });

/// Lists the pinned versions of the config.
#[derive(Debug, Clone, clap::Args)]
pub struct Pins {
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the pins are printed: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
}
input!(Pins { config, format });

/// Drops the pins no entry needs any more.
#[derive(Debug, Clone, clap::Args)]
pub struct Prune {
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the dropped pins are printed: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
    /// Say what would be written and write nothing
    #[arg(long)]
    pub dry_run: bool,
}
input!(Prune { config, format, dry_run });
/// Commands for the npm registry routes recorded in the Sofi config.
#[derive(Debug, Clone, clap::Subcommand)]
pub enum RegistryCommand {
    /// Set the npm registry for one scope
    #[command(
        long_about = "Set the npm registry for one scope\n\n\
            Routes direct and transitive packages in this scope to the URL. Writes the active Sofi config, preserving other scope routes, the default registry URL and pins. The destination keeps its existing TLS policy unless --no-strict-ssl is supplied.",
        after_help = "Examples:\n  $ sofi registry set @acme https://npm.acme.dev/\n  $ sofi registry set @acme-icons https://npm.acme.dev/ --config Cargo.toml\n\nExit status: 0 done, 2 error."
    )]
    Set(RegistrySet),
    /// Write a named npm registry and its scope routes
    #[command(
        long_about = "Write a named npm registry and its scope routes\n\n\
            Writes [registries.<name>] in sofi.toml or Cargo metadata. Run it again with the same name to replace its URL and scopes. The registry applies to every package in the listed scopes, including transitive dependencies. Certificate verification is enabled unless --no-strict-ssl is set.",
        after_help = "Examples:\n  $ sofi registry add acme --url https://npm.acme.dev/ --scope @acme\n  $ sofi registry add acme --url https://npm.acme.dev/ --scope @acme --scope @acme-icons --config Cargo.toml\n\nExit status: 0 done, 2 error."
    )]
    Add(RegistryAdd),
    /// Set the npm registry for packages without a scope route
    #[command(
        long_about = "Set the npm registry for packages without a scope route\n\n\
            Writes registry in sofi.toml or Cargo metadata. Named registries and their scope routes remain in the config.",
        after_help = "Examples:\n  $ sofi registry default https://npm.acme.dev/repository/npm-group/\n  $ sofi registry default https://npm.acme.dev/ --config Cargo.toml\n\nExit status: 0 done, 2 error."
    )]
    Default(RegistryDefault),
}

/// The arguments of `sofi registry set`.
///
/// # Examples
///
/// ```
/// use clap::Parser;
/// use sofi_cli::Cli;
///
/// let _cli = Cli::try_parse_from(["sofi", "registry", "set", "@acme", "https://npm.example/"])?;
/// # Ok::<(), clap::Error>(())
/// ```
#[derive(Debug, Clone, clap::Args)]
pub struct RegistrySet {
    /// The npm scope to route, such as @acme
    scope: String,
    /// The URL of the npm registry
    #[arg(value_name = "URL", value_parser = RegistryValueParser)]
    url: RegistryUrl,
    /// Skip TLS certificate verification for all requests to this registry URL
    #[arg(long)]
    no_strict_ssl: bool,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
}
input!(RegistrySet { scope, url, no_strict_ssl, config });

/// The flags of `sofi registry add`.
#[derive(Debug, Clone, clap::Args)]
pub struct RegistryAdd {
    /// The name of this registry in the Sofi config
    #[arg(value_parser = clap::builder::NonEmptyStringValueParser::new())]
    name: String,
    /// The URL of the npm registry
    #[arg(long, value_name = "URL", value_parser = RegistryValueParser)]
    url: RegistryUrl,
    /// An npm scope this registry serves. Repeat for further scopes
    #[arg(long = "scope", value_name = "SCOPE", required = true)]
    scopes: Vec<String>,
    /// Skip TLS certificate verification for this registry
    #[arg(long)]
    no_strict_ssl: bool,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
}
input!(RegistryAdd { name, url, scopes, no_strict_ssl, config });

/// The flags of `sofi registry default`.
#[derive(Debug, Clone, clap::Args)]
pub struct RegistryDefault {
    /// The URL of the npm registry
    #[arg(value_name = "URL", value_parser = RegistryValueParser)]
    url: RegistryUrl,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
}
input!(RegistryDefault { url, config });

/// Deletes a `[dependencies]` entry and the pins its tree no longer needs.
#[derive(Debug, Clone, clap::Args)]
pub struct Remove {
    /// The dependency, as `[dependencies]` names it, for example `@acme/ui-kit`
    pub name: String,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the results are printed: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
}
input!(Remove { name, config, format });

/// Fetches packages, runs `--used` tree-shaking, vendors or bundles JS assets, and generates Rust bindings.
#[derive(Debug, Clone, clap::Args)]
pub struct Sync {
    /// Path to `sofi.toml`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// Write nothing; exit 1 with drift if vendored outputs or generated Rust files differ
    #[arg(long)]
    pub check: bool,
    /// Asset selection and bundling for `sofi sync`.
    #[command(flatten)]
    pub assets: SyncAssets,
    /// Skip fetching packages from the network and use only the local cache
    #[arg(long)]
    pub offline: bool,
    /// The package cache to read/fill; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

impl From<Sync> for cli::Sync {
    fn from(args: Sync) -> Self {
        Self {
            config: args.config,
            check: args.check,
            assets: args.assets.into(),
            offline: args.offline,
            cache: args.cache,
        }
    }
}

/// Asset selection and bundling for `sofi sync`.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
pub struct SyncAssets {
    /// Tree-shake generated Rust bindings and vendored JS to components used in project sources
    #[arg(long)]
    pub used: bool,
    /// Bundle and minify reachable ESM modules into `<vendor.dir>/bundle.<hash>.js`
    #[arg(long)]
    pub bundle: bool,
}
input!(SyncAssets { used, bundle });

/// Moves the pinned versions to the newest the ranges allow.
#[derive(Debug, Clone, clap::Args)]
pub struct Update {
    /// The packages to update, for example `@acme/ui-kit`; none updates every pin
    pub names: Vec<String>,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How pin and element changes are printed: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    #[arg(long)]
    pub accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}
input!(Update { names, config, format, accept_tarball_change, cache });

/// Copies the JavaScript of the libraries into a directory a server serves.
#[derive(Debug, Clone, clap::Args)]
pub struct Vendor {
    /// The directory to write `<name>@<version>/...` into, for example `static/vendor` [default: `[vendor].dir` in `sofi.toml`]
    pub dir: Option<PathBuf>,
    /// The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the path libraries and the `[pins]` of the config file]
    #[arg(long, value_name = "PATH")]
    pub manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// Tree-shake vendored JS files to the ESM import graph of components used in project sources
    #[arg(long)]
    pub used: bool,
    /// Bundle and minify reachable ESM modules into a single content-hashed file
    #[arg(long)]
    pub bundle: bool,
    /// The cache to read packages from; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}
input!(Vendor { dir, manifest, config, used, bundle, cache });

/// Says which entries of `[dependencies]` pull a package in, and through whom.
#[derive(Debug, Clone, clap::Args)]
pub struct Why {
    /// The package to explain, for example `lit`
    pub package: String,
    /// The config file to read
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How the chains are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_parser = format_parser(), default_value = "text")]
    pub format: Format,
}
input!(Why { package, config, format });

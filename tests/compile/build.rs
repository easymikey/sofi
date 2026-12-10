//! Generates the code of every case into `OUT_DIR`, one directory per backend;
//! `src/lib.rs` includes it, so the compiler checks what sofi emits against the
//! real maud, leptos and dioxus. It also writes the `rust` block of
//! `README.md` into `OUT_DIR/readme/maud.rs`, which `src/lib.rs` includes the
//! same way.

use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

use sofi::{
    Backend, Cache, Codegen, Elements, Errors, GlobProblem, Html, RenameRule, RuleError, TagGlob,
};
use thiserror::Error;

/// The readme, from this package's directory.
const README: &str = "../../README.md";

/// The backend each `rust` block of the readme shows, in the order of the readme.
const README_BACKENDS: [&str; 1] = ["maud"];

/// What stops the build script.
#[derive(Debug, Error)]
enum BuildError {
    #[error(transparent)]
    Codegen(#[from] Errors),
    #[error(transparent)]
    Glob(#[from] GlobProblem),
    #[error(transparent)]
    Rule(#[from] RuleError),
    #[error("`OUT_DIR` is not set; cargo sets it for build scripts")]
    NoOutDir,
    #[cfg(feature = "bundle-assets")]
    #[error(transparent)]
    Bundle(#[from] sofi::build::BuildError),
    #[error("the readme has {found} `rust` blocks, {expected} is expected")]
    ReadmeBlocks { found: usize, expected: usize },
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

/// Writes each `rust` block of the readme to `OUT_DIR/readme/<backend>.rs`.
fn write_readme_examples() -> Result<(), BuildError> {
    let io_error = |path: &str| {
        let path = PathBuf::from(path);
        move |source| BuildError::Io { path, source }
    };
    writeln!(io::stdout(), "cargo::rerun-if-changed={README}").map_err(io_error("stdout"))?;
    let readme = fs::read_to_string(README).map_err(io_error(README))?;
    let blocks: Vec<&str> =
        readme.split("```rust\n").skip(1).filter_map(|rest| rest.split("```").next()).collect();
    let blocks = <[&str; README_BACKENDS.len()]>::try_from(blocks.as_slice()).map_err(|_| {
        BuildError::ReadmeBlocks { found: blocks.len(), expected: README_BACKENDS.len() }
    })?;
    let dir = PathBuf::from(env::var_os("OUT_DIR").ok_or(BuildError::NoOutDir)?).join("readme");
    fs::create_dir_all(&dir).map_err(|source| BuildError::Io { path: dir.clone(), source })?;
    README_BACKENDS.iter().zip(blocks).try_for_each(|(name, block)| {
        let path = dir.join(format!("{name}.rs"));
        fs::write(&path, block).map_err(|source| BuildError::Io { path, source })
    })?;
    Ok(())
}

/// Where the manifests, type directories and the package cache are, from this
/// package's directory.
const TESTS: &str = "..";

/// One manifest generated into one file or one module directory.
struct Case {
    /// The module name, and the file or directory name under the backend directory.
    name: &'static str,
    /// The manifest, below [`TESTS`].
    manifest: &'static str,
    layout: Layout,
    /// The directory searched for `.d.ts` files, below [`TESTS`].
    types: Option<&'static str>,
    only: Option<&'static str>,
    /// A rename rule such as `sl-*=acme-*`.
    rename: Option<&'static str>,
    strip_prefix: &'static str,
    meta: bool,
    serde: bool,
}

#[derive(Clone, Copy)]
enum Layout {
    File,
    Modules,
    /// As `Modules`, each element module behind the feature of its tag.
    Features,
}

impl Case {
    const fn new(name: &'static str, manifest: &'static str) -> Self {
        Self {
            name,
            manifest,
            layout: Layout::File,
            types: None,
            only: None,
            rename: None,
            strip_prefix: "",
            meta: false,
            serde: false,
        }
    }

    const fn modules(self) -> Self {
        Self { layout: Layout::Modules, ..self }
    }

    const fn features(self) -> Self {
        Self { layout: Layout::Features, ..self }
    }

    const fn types(self, dir: &'static str) -> Self {
        Self { types: Some(dir), ..self }
    }

    const fn only(self, glob: &'static str) -> Self {
        Self { only: Some(glob), ..self }
    }

    const fn rename(self, rule: &'static str) -> Self {
        Self { rename: Some(rule), ..self }
    }

    const fn strip_prefix(self, prefix: &'static str) -> Self {
        Self { strip_prefix: prefix, ..self }
    }

    const fn meta(self) -> Self {
        Self { meta: true, ..self }
    }

    const fn serde(self) -> Self {
        Self { serde: true, ..self }
    }

    fn codegen<B: Backend + Default + 'static>(&self, dir: &str) -> Result<Codegen, BuildError> {
        let elements = Elements::<B>::new(format!("{TESTS}/{}", self.manifest))
            .strip_prefix(self.strip_prefix)
            .meta(self.meta)
            .serde(self.serde)
            .cache(Cache::new(format!("{TESTS}/fixtures/cache")));
        let elements = self
            .types
            .iter()
            .fold(elements, |elements, types| elements.types(format!("{TESTS}/{types}")));
        let elements = self.only.iter().try_fold(elements, |elements, glob| {
            glob.parse::<TagGlob>().map(|glob| elements.only([glob]))
        })?;
        let elements = self.rename.iter().try_fold(elements, |elements, rule| {
            rule.parse::<RenameRule>().map(|rule| elements.rename([rule]))
        })?;
        Ok(match self.layout {
            Layout::File => Codegen::file(format!("{dir}/{}.rs", self.name), elements),
            Layout::Modules => Codegen::modules(format!("{dir}/{}", self.name), elements),
            Layout::Features => Codegen::features(format!("{dir}/{}", self.name), elements),
        })
    }
}

fn plan<B: Backend + Default + 'static>(dir: &str, cases: &[Case]) -> Result<Codegen, BuildError> {
    cases.iter().map(|case| case.codegen::<B>(dir)).collect()
}

/// Every manifest the tests of `sofi` generate code from: the dependency-free
/// port needs no framework, so it is always compiled.
const HTML: &[Case] = &[
    Case::new("bare", "fixtures/bare.json"),
    Case::new("button", "fixtures/button.json"),
    Case::new("button_serde", "fixtures/button.json").serde(),
    Case::new("details_features", "fixtures/details.json").features(),
    Case::new("details_split", "fixtures/details.json").modules(),
    Case::new("colliding_features", "fixtures/colliding-tags.json").features(),
    Case::new("colliding_modules", "fixtures/colliding-tags.json").modules(),
    Case::new("css", "fixtures/css.json").meta(),
    Case::new("deprecated", "fixtures/deprecated.json"),
    Case::new("escaping", "fixtures/escaping.json"),
    Case::new("events", "fixtures/events.json").types("fixtures/events").meta(),
    Case::new("json", "fixtures/json.json"),
    Case::new("keyword_features", "fixtures/keyword-tags.json").features(),
    Case::new("keyword_modules", "fixtures/keyword-tags.json").modules(),
    Case::new("lion", "fixtures/lion-0.26.0.json").types("fixtures/lion/dist-types"),
    Case::new("material_web", "fixtures/material-web-2.5.0.json"),
    Case::new("names", "fixtures/names.json").types("fixtures/names"),
    Case::new("properties", "fixtures/properties.json").meta(),
    Case::new("reserved", "fixtures/reserved.json"),
    Case::new("stripped_helpers", "fixtures/stripped-helpers.json").strip_prefix("ui-"),
    Case::new("scripts_acme", "fixtures/scripts/shoelace/custom-elements.json")
        .rename("sl-*=acme-*"),
    Case::new("scripts_dialog", "fixtures/scripts/shoelace/custom-elements.json").only("sl-dialog"),
    Case::new("scripts_material", "fixtures/scripts/material/custom-elements.json"),
    Case::new("scripts_shoelace", "fixtures/scripts/shoelace/custom-elements.json"),
    Case::new("scripts_webawesome", "fixtures/scripts/webawesome/custom-elements.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json").meta(),
    Case::new("webawesome", "fixtures/webawesome-3.14.0.json").types("fixtures/webawesome"),
];

#[cfg(feature = "maud")]
const MAUD: &[Case] = &[
    Case::new("button", "fixtures/button.json"),
    Case::new("button_acme", "fixtures/button.json").rename("sl-*=acme-*"),
    Case::new("deprecated", "fixtures/deprecated.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    Case::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
];

#[cfg(feature = "askama")]
const ASKAMA: &[Case] = &[
    Case::new("button", "fixtures/button.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
];

#[cfg(feature = "leptos")]
const LEPTOS: &[Case] = &[
    Case::new("binary_tag", "fixtures/button.json").rename("sl-button=x-0b2"),
    Case::new("dotted_tag", "fixtures/button.json").rename("sl-button=x-1.2"),
    Case::new("unicode_tag", "fixtures/button.json").rename("sl-button=x-e\u{301}"),
    Case::new("emoji_tag", "fixtures/button.json").rename("sl-button=x-\u{1f600}"),
    Case::new("binding_locals", "fixtures/binding-locals.json"),
    Case::new("brace_names", "fixtures/brace-names.json"),
    Case::new("button", "fixtures/button.json"),
    Case::new("button_acme", "fixtures/button.json").rename("sl-*=acme-*"),
    Case::new("clash", "fixtures/clash.json"),
    Case::new("details", "fixtures/details.json"),
    Case::new("details_features", "fixtures/details.json").features(),
    Case::new("plain", "fixtures/plain.json"),
    Case::new("raw", "fixtures/raw.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    Case::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
];

#[cfg(feature = "dioxus")]
const DIOXUS: &[Case] = &[
    Case::new("binary_tag", "fixtures/button.json").rename("sl-button=x-0b2"),
    Case::new("dotted_tag", "fixtures/button.json").rename("sl-button=x-1.2"),
    Case::new("keyword_tag", "fixtures/button.json").rename("sl-button=x-box"),
    Case::new("unicode_tag", "fixtures/button.json").rename("sl-button=x-e\u{301}"),
    Case::new("emoji_tag", "fixtures/button.json").rename("sl-button=x-\u{1f600}"),
    Case::new("binding_locals", "fixtures/binding-locals.json"),
    Case::new("brace_names", "fixtures/brace-names.json"),
    Case::new("button", "fixtures/button.json"),
    Case::new("button_acme", "fixtures/button.json").rename("sl-*=acme-*"),
    Case::new("clash", "fixtures/clash.json"),
    Case::new("details", "fixtures/details.json"),
    Case::new("details_features", "fixtures/details.json").features(),
    Case::new("plain", "fixtures/plain.json"),
    Case::new("property", "fixtures/property.json"),
    Case::new("raw", "fixtures/raw.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    Case::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
    Case::new("slot_and_property", "fixtures/slot-and-property.json"),
    Case::new("stripped_helpers", "fixtures/stripped-helpers.json").strip_prefix("ui-"),
];

fn main() -> Result<(), BuildError> {
    #[cfg(feature = "bundle-assets")]
    sofi::build::sync_used_bundle()?;
    write_readme_examples()?;
    [
        plan::<Html>("for_html", HTML)?,
        #[cfg(feature = "maud")]
        plan::<sofi::maud::Maud>("for_maud", MAUD)?,
        #[cfg(feature = "askama")]
        plan::<sofi::askama::Askama>("for_askama", ASKAMA)?,
        #[cfg(feature = "leptos")]
        plan::<sofi::leptos::Leptos>("for_leptos", LEPTOS)?,
        #[cfg(feature = "dioxus")]
        plan::<sofi::dioxus::Dioxus>("for_dioxus", DIOXUS)?,
    ]
    .into_iter()
    .collect::<Codegen>()
    .run()?;
    Ok(())
}

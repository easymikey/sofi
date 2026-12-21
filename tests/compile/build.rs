//! Generates the code of every case into `OUT_DIR`, one directory per backend;
//! `src/lib.rs` includes it, so the compiler checks what sofi emits against the
//! real maud, leptos and dioxus.

use sofi::{
    Backend, Cache, Codegen, Elements, Errors, GlobProblem, Html, RenameRule, RuleError, TagGlob,
};
use thiserror::Error;

/// What stops the build script.
#[derive(Debug, Error)]
enum BuildError {
    #[error(transparent)]
    Codegen(#[from] Errors),
    #[error(transparent)]
    Glob(#[from] GlobProblem),
    #[error(transparent)]
    Rule(#[from] RuleError),
    #[cfg(feature = "bundle-assets")]
    #[error(transparent)]
    Bundle(#[from] sofi::build::BuildError),
}

/// Where the manifests, type directories and the package cache are, from this
/// package's directory.
const TESTS: &str = "..";

/// One manifest generated into one file or one module directory.
struct BindingFixture {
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

impl BindingFixture {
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

    const fn types(self, declaration_dir: &'static str) -> Self {
        Self { types: Some(declaration_dir), ..self }
    }

    const fn only(self, glob: &'static str) -> Self {
        Self { only: Some(glob), ..self }
    }

    #[cfg(any(feature = "real-kits", feature = "maud", feature = "leptos", feature = "dioxus"))]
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

    fn codegen<B: Backend + Default + 'static>(
        &self,
        output_dir: &str,
    ) -> Result<Codegen, BuildError> {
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
            Layout::File => Codegen::file(format!("{output_dir}/{}.rs", self.name), elements),
            Layout::Modules => Codegen::modules(format!("{output_dir}/{}", self.name), elements),
            Layout::Features => Codegen::features(format!("{output_dir}/{}", self.name), elements),
        })
    }
}

fn generate_fixtures<B: Backend + Default + 'static>(
    output_dir: &str,
    fixtures: &[BindingFixture],
) -> Result<Codegen, BuildError> {
    fixtures.iter().map(|fixture| fixture.codegen::<B>(output_dir)).collect()
}

/// The HTML fixtures need no framework. Only the full kits are optional.
const HTML: &[BindingFixture] = &[
    BindingFixture::new("bare", "fixtures/bare.json"),
    BindingFixture::new("button", "fixtures/button.json"),
    BindingFixture::new("button_serde", "fixtures/button.json").serde(),
    BindingFixture::new("details_features", "fixtures/details.json").features(),
    BindingFixture::new("details_split", "fixtures/details.json").modules(),
    BindingFixture::new("colliding_features", "fixtures/colliding-tags.json").features(),
    BindingFixture::new("colliding_modules", "fixtures/colliding-tags.json").modules(),
    BindingFixture::new("css", "fixtures/css.json").meta(),
    BindingFixture::new("deprecated", "fixtures/deprecated.json"),
    BindingFixture::new("escaping", "fixtures/escaping.json"),
    BindingFixture::new("events", "fixtures/events.json").types("fixtures/events").meta(),
    BindingFixture::new("json", "fixtures/json.json"),
    BindingFixture::new("keyword_features", "fixtures/keyword-tags.json").features(),
    BindingFixture::new("keyword_modules", "fixtures/keyword-tags.json").modules(),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("lion", "fixtures/lion-0.26.0.json").types("fixtures/lion/dist-types"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("material_web", "fixtures/material-web-2.5.0.json"),
    BindingFixture::new("names", "fixtures/names.json").types("fixtures/names"),
    BindingFixture::new("properties", "fixtures/properties.json").meta(),
    BindingFixture::new("reserved", "fixtures/reserved.json"),
    BindingFixture::new("slot_entities", "fixtures/slot-entities.json"),
    BindingFixture::new("stripped_helpers", "fixtures/stripped-helpers.json").strip_prefix("ui-"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("scripts_acme", "fixtures/scripts/shoelace/custom-elements.json")
        .rename("sl-*=acme-*"),
    BindingFixture::new("scripts_dialog", "fixtures/scripts/shoelace/custom-elements.json")
        .only("sl-dialog"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("scripts_material", "fixtures/scripts/material/custom-elements.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("scripts_shoelace", "fixtures/scripts/shoelace/custom-elements.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("scripts_webawesome", "fixtures/scripts/webawesome/custom-elements.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("shoelace", "fixtures/shoelace-2.20.1.json").meta(),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("webawesome", "fixtures/webawesome-3.14.0.json")
        .types("fixtures/webawesome"),
];

#[cfg(feature = "maud")]
const MAUD: &[BindingFixture] = &[
    BindingFixture::new("button", "fixtures/button.json"),
    BindingFixture::new("button_acme", "fixtures/button.json").rename("sl-*=acme-*"),
    BindingFixture::new("deprecated", "fixtures/deprecated.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
];

#[cfg(feature = "askama")]
const ASKAMA: &[BindingFixture] = &[
    BindingFixture::new("button", "fixtures/button.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("shoelace", "fixtures/shoelace-2.20.1.json"),
];

#[cfg(any(feature = "leptos", feature = "dioxus"))]
const CLIENT: &[BindingFixture] = &[
    BindingFixture::new("binary_tag", "fixtures/button.json").rename("sl-button=x-0b2"),
    BindingFixture::new("dotted_tag", "fixtures/button.json").rename("sl-button=x-1.2"),
    BindingFixture::new("keyword_tag", "fixtures/button.json").rename("sl-button=x-box"),
    BindingFixture::new("unicode_tag", "fixtures/button.json").rename("sl-button=x-e\u{301}"),
    BindingFixture::new("emoji_tag", "fixtures/button.json").rename("sl-button=x-\u{1f600}"),
    BindingFixture::new("binding_locals", "fixtures/binding-locals.json"),
    BindingFixture::new("brace_names", "fixtures/brace-names.json"),
    BindingFixture::new("button", "fixtures/button.json"),
    BindingFixture::new("button_acme", "fixtures/button.json").rename("sl-*=acme-*"),
    BindingFixture::new("clash", "fixtures/clash.json"),
    BindingFixture::new("details", "fixtures/details.json"),
    BindingFixture::new("details_features", "fixtures/details.json").features(),
    BindingFixture::new("plain", "fixtures/plain.json"),
    BindingFixture::new("property", "fixtures/property.json"),
    BindingFixture::new("raw", "fixtures/raw.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    #[cfg(feature = "real-kits")]
    BindingFixture::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
    BindingFixture::new("slot_entities", "fixtures/slot-entities.json"),
    BindingFixture::new("slot_and_property", "fixtures/slot-and-property.json"),
    BindingFixture::new("stripped_helpers", "fixtures/stripped-helpers.json").strip_prefix("ui-"),
];

fn main() -> Result<(), BuildError> {
    #[cfg(feature = "bundle-assets")]
    sofi::build::sync_used_bundle()?;
    [
        generate_fixtures::<Html>("for_html", HTML)?,
        #[cfg(feature = "maud")]
        generate_fixtures::<sofi::maud::Maud>("for_maud", MAUD)?,
        #[cfg(feature = "askama")]
        generate_fixtures::<sofi::askama::Askama>("for_askama", ASKAMA)?,
        #[cfg(feature = "leptos")]
        generate_fixtures::<sofi::leptos::Leptos>("for_leptos", CLIENT)?,
        #[cfg(feature = "dioxus")]
        generate_fixtures::<sofi::dioxus::Dioxus>("for_dioxus", CLIENT)?,
    ]
    .into_iter()
    .collect::<Codegen>()
    .quiet()
    .run()?;
    Ok(())
}

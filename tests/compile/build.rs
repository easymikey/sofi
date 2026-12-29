//! Generates Maud bindings in `OUT_DIR` for `src/lib.rs` to compile.

use sofi::{Cache, Codegen, Errors, GlobProblem, TagGlob, maud::Elements};
use thiserror::Error;

#[cfg(feature = "real-kits")]
mod kits;

/// What stops the build script.
#[derive(Debug, Error)]
enum BuildError {
    #[error(transparent)]
    Codegen(#[from] Errors),
    #[error(transparent)]
    Glob(#[from] GlobProblem),
    #[cfg(feature = "real-kits")]
    #[error(transparent)]
    Pin(#[from] sofi::ParseError),
    #[cfg(feature = "bundle-assets")]
    #[error(transparent)]
    Bundle(#[from] sofi::build::BuildError),
}

/// Where the manifests, type directories and the package cache are, from this
/// package's directory.
const TESTS: &str = "..";

/// One manifest generated into one file.
struct BindingFixture {
    /// The module name, and the file name under `OUT_DIR/for_maud`.
    name: &'static str,
    /// The manifest, below [`TESTS`].
    manifest: &'static str,
    /// The directory searched for `.d.ts` files, below [`TESTS`].
    types: Option<&'static str>,
    only: Option<&'static str>,
    strip_prefix: &'static str,
}

impl BindingFixture {
    const fn new(name: &'static str, manifest: &'static str) -> Self {
        Self { name, manifest, types: None, only: None, strip_prefix: "" }
    }

    const fn types(self, declaration_dir: &'static str) -> Self {
        Self { types: Some(declaration_dir), ..self }
    }

    const fn only(self, glob: &'static str) -> Self {
        Self { only: Some(glob), ..self }
    }

    const fn strip_prefix(self, prefix: &'static str) -> Self {
        Self { strip_prefix: prefix, ..self }
    }

    fn codegen(&self) -> Result<Codegen, BuildError> {
        let elements = Elements::new(format!("{TESTS}/{}", self.manifest))
            .strip_prefix(self.strip_prefix)
            .cache(Cache::new(format!("{TESTS}/fixtures/cache")));
        let elements = self
            .types
            .iter()
            .fold(elements, |elements, types| elements.types(format!("{TESTS}/{types}")));
        let elements = self.only.iter().try_fold(elements, |elements, glob| {
            glob.parse::<TagGlob>().map(|glob| elements.only([glob]))
        })?;
        Ok(Codegen::file(format!("for_maud/{}.rs", self.name), elements))
    }
}

const MAUD: &[BindingFixture] = &[
    BindingFixture::new("scripts_dialog", "fixtures/scripts/shoelace/custom-elements.json")
        .only("sl-dialog"),
    BindingFixture::new("tag_map", "compile/tag-map/index.d.ts"),
    BindingFixture::new("bare", "fixtures/bare.json"),
    BindingFixture::new("button", "fixtures/button.json"),
    BindingFixture::new("colliding_traits", "fixtures/colliding-traits.json")
        .types("fixtures/colliding-traits")
        .strip_prefix("ui-"),
    BindingFixture::new("css", "fixtures/css.json"),
    BindingFixture::new("deprecated", "fixtures/deprecated.json"),
    BindingFixture::new("escaping", "fixtures/escaping.json"),
    BindingFixture::new("events", "fixtures/events.json").types("fixtures/events"),
    BindingFixture::new("json", "fixtures/json.json"),
    BindingFixture::new("literal_tags", "fixtures/literal-tags.json"),
    BindingFixture::new("slot_and_property", "fixtures/slot-and-property.json"),
    BindingFixture::new("numeric_json", "fixtures/numeric-json.json"),
    BindingFixture::new("names", "fixtures/names.json").types("fixtures/names"),
    BindingFixture::new("properties", "fixtures/properties.json"),
    BindingFixture::new("reserved", "fixtures/reserved.json"),
    BindingFixture::new("slot_entities", "fixtures/slot-entities.json"),
    BindingFixture::new("stripped_helpers", "fixtures/stripped-helpers.json").strip_prefix("ui-"),
];

fn main() -> Result<(), BuildError> {
    #[cfg(feature = "bundle-assets")]
    sofi::build::sync_axum()?;
    [
        MAUD.iter().map(BindingFixture::codegen).collect::<Result<Codegen, _>>()?,
        #[cfg(feature = "real-kits")]
        kits::libraries(TESTS)?
            .into_iter()
            .map(|(name, elements)| Codegen::file(format!("for_maud/{name}.rs"), elements))
            .collect(),
    ]
    .into_iter()
    .collect::<Codegen>()
    .quiet()
    .run()?;
    Ok(())
}

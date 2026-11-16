//! Generates the code of every case into `OUT_DIR`, one directory per backend;
//! `src/lib.rs` includes it, so the compiler checks what sofi emits against the
//! real maud, leptos and dioxus.

use sofi::{Backend, Cache, Codegen, Elements, Errors, Html};

/// Where the manifests, type directories and the package cache are, from this
/// package's directory.
const TESTS: &str = "../../crates/sofi/tests";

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
    rename: Option<(&'static str, &'static str)>,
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
        Self { name, manifest, layout: Layout::File, types: None, only: None, rename: None }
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

    const fn rename(self, from: &'static str, to: &'static str) -> Self {
        Self { rename: Some((from, to)), ..self }
    }

    fn codegen<B: Backend + Default + 'static>(&self, dir: &str) -> Codegen {
        let elements = Elements::<B>::new(format!("{TESTS}/{}", self.manifest))
            .cache(Cache::new(format!("{TESTS}/fixtures/cache")));
        let elements = self
            .types
            .iter()
            .fold(elements, |elements, types| elements.types(format!("{TESTS}/{types}")));
        let elements = self.only.iter().fold(elements, |elements, glob| elements.only([*glob]));
        let elements =
            self.rename.iter().fold(elements, |elements, (from, to)| elements.rename(*from, *to));
        match self.layout {
            Layout::File => Codegen::file(format!("{dir}/{}.rs", self.name), elements),
            Layout::Modules => Codegen::modules(format!("{dir}/{}", self.name), elements),
            Layout::Features => Codegen::features(format!("{dir}/{}", self.name), elements),
        }
    }
}

fn plan<B: Backend + Default + 'static>(dir: &str, cases: &[Case]) -> Codegen {
    cases.iter().map(|case| case.codegen::<B>(dir)).collect()
}

/// Every manifest the tests of `sofi` generate code from: the dependency-free
/// port needs no framework, so it is always compiled.
const HTML: &[Case] = &[
    Case::new("bare", "fixtures/bare.json"),
    Case::new("button", "fixtures/button.json"),
    Case::new("details_features", "fixtures/details.json").features(),
    Case::new("details_split", "fixtures/details.json").modules(),
    Case::new("css", "fixtures/css.json"),
    Case::new("deprecated", "fixtures/deprecated.json"),
    Case::new("escaping", "fixtures/escaping.json"),
    Case::new("events", "fixtures/events.json").types("fixtures/events"),
    Case::new("json", "fixtures/json.json"),
    Case::new("lion", "fixtures/lion-0.26.0.json").types("fixtures/lion/dist-types"),
    Case::new("material_web", "fixtures/material-web-2.5.0.json"),
    Case::new("names", "fixtures/names.json").types("fixtures/names"),
    Case::new("properties", "fixtures/properties.json"),
    Case::new("reserved", "fixtures/reserved.json"),
    Case::new("scripts_acme", "fixtures/scripts/shoelace/custom-elements.json")
        .rename("sl-*", "acme-*"),
    Case::new("scripts_dialog", "fixtures/scripts/shoelace/custom-elements.json").only("sl-dialog"),
    Case::new("scripts_material", "fixtures/scripts/material/custom-elements.json"),
    Case::new("scripts_shoelace", "fixtures/scripts/shoelace/custom-elements.json"),
    Case::new("scripts_webawesome", "fixtures/scripts/webawesome/custom-elements.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    Case::new("webawesome", "fixtures/webawesome-3.14.0.json").types("fixtures/webawesome"),
];

#[cfg(feature = "maud")]
const MAUD: &[Case] = &[
    Case::new("button", "fixtures/button.json"),
    Case::new("button_acme", "fixtures/button.json").rename("sl-*", "acme-*"),
    Case::new("deprecated", "fixtures/deprecated.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    Case::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
];

#[cfg(feature = "leptos")]
const LEPTOS: &[Case] = &[
    Case::new("button", "fixtures/button.json"),
    Case::new("button_acme", "fixtures/button.json").rename("sl-*", "acme-*"),
    Case::new("clash", "leptos/fixtures/clash.json"),
    Case::new("details", "fixtures/details.json"),
    Case::new("plain", "leptos/fixtures/plain.json"),
    Case::new("raw", "leptos/fixtures/raw.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    Case::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
];

#[cfg(feature = "dioxus")]
const DIOXUS: &[Case] = &[
    Case::new("button", "fixtures/button.json"),
    Case::new("button_acme", "fixtures/button.json").rename("sl-*", "acme-*"),
    Case::new("clash", "dioxus/fixtures/clash.json"),
    Case::new("details", "fixtures/details.json"),
    Case::new("plain", "dioxus/fixtures/plain.json"),
    Case::new("property", "dioxus/fixtures/property.json"),
    Case::new("raw", "dioxus/fixtures/raw.json"),
    Case::new("shoelace", "fixtures/shoelace-2.20.1.json"),
    Case::new("shoelace_split", "fixtures/shoelace-2.20.1.json").modules(),
    Case::new("slot_and_property", "dioxus/fixtures/slot-and-property.json"),
];

fn main() -> Result<(), Errors> {
    [
        plan::<Html>("for_html", HTML),
        #[cfg(feature = "maud")]
        plan::<sofi::maud::Maud>("for_maud", MAUD),
        #[cfg(feature = "leptos")]
        plan::<sofi::leptos::Leptos>("for_leptos", LEPTOS),
        #[cfg(feature = "dioxus")]
        plan::<sofi::dioxus::Dioxus>("for_dioxus", DIOXUS),
    ]
    .into_iter()
    .collect::<Codegen>()
    .run()
}

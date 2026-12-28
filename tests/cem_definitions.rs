fn tag_enum(item: &syn::Item) -> Option<&syn::ItemEnum> {
    let syn::Item::Enum(item) = item else { return None };
    (item.ident == "Tag").then_some(item)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use quote::{ToTokens, quote};
    use sofi::{Backend, Cache, Diagnostic, Elements, GeneratedModule, Html, Member, Pin, Pins};
    use sofi_test_common::fixture;

    fn fixture(manifest: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fixture::write(dir.path().join("custom-elements.json"), manifest).unwrap();
        files
            .iter()
            .try_for_each(|(name, text)| fixture::write(dir.path().join(name), text))
            .unwrap();
        dir
    }

    fn generate<B: Backend + Default>(dir: &Path) -> GeneratedModule {
        Elements::<B>::new(dir.join("custom-elements.json")).types(dir).generate().unwrap()
    }

    /// Compile and run a caller of the generated public API, without rendering markup.
    fn run(generated: &GeneratedModule, caller: impl ToTokens) {
        let dir = tempfile::tempdir().unwrap();
        fixture::write(dir.path().join("generated.rs"), generated.to_string()).unwrap();
        let main = dir.path().join("main.rs");
        let program = quote! {
            mod generated;
            use generated::*;
            fn main() { #caller }
        };
        fixture::write(&main, program.to_string()).unwrap();
        let executable = dir.path().join("caller");
        let compiled = fixture::rustc().arg(&main).arg("-o").arg(&executable).output().unwrap();
        assert!(compiled.status.success(), "{}", String::from_utf8(compiled.stderr).unwrap());
        let output = fixture::run_binary(&executable).unwrap();
        assert!(output.status.success(), "{}", String::from_utf8(output.stderr).unwrap());
    }

    fn public_tags(generated: &GeneratedModule) -> Vec<String> {
        syn::parse_file(&generated.to_string())
            .unwrap()
            .items
            .iter()
            .find_map(crate::cem_definitions::tag_enum)
            .expect("generated Tag enum")
            .variants
            .iter()
            .map(|variant| variant.ident.to_string())
            .collect()
    }

    const SCOPED_FIXTURE: &str = "fixtures/cem/scoped";

    #[test]
    fn qualified_registration_keeps_own_and_inherited_declaration_scopes() {
        let generated = generate::<Html>(Path::new(SCOPED_FIXTURE));
        assert_eq!(generated.diagnostics, []);
        assert_eq!(public_tags(&generated), ["XWidget"]);
        run(
            &generated,
            quote! {
                let _widget = XWidget::new().mode(Mode::Class).base_mode(BaseMode::Base);
                assert_eq!(Mode::Shared.as_str(), "shared");
                assert_eq!(Detail { count: 3.0 }.count, 3.0);
                assert!(BaseDetail { inherited: true }.inherited);
                assert_eq!(Tag::XWidget.name(), "x-widget");
                assert_eq!(XWidget::MODULE, "register.js");
                assert_eq!(module_imports(&[Tag::XWidget]), ["register.js"]);
            },
        );
    }

    #[cfg(all(feature = "leptos", feature = "dioxus"))]
    #[rstest::rstest]
    #[case::leptos(generate::<sofi::leptos::Leptos>)]
    #[case::dioxus(generate::<sofi::dioxus::Dioxus>)]
    fn client_properties_keep_their_declaration_scopes(
        #[case] generate: fn(&Path) -> GeneratedModule,
    ) {
        let generated = generate(Path::new(SCOPED_FIXTURE));
        assert_eq!(generated.diagnostics, []);
        let source = generated.to_string();
        assert!(source.contains("pub fn value(&self) -> Result<bool, wasm_bindgen::JsValue>"));
        assert!(source.contains("pub fn base_value(&self) -> Result<f64, wasm_bindgen::JsValue>"));
        assert!(source.contains("pub struct Detail {\n    pub count: f64,"));
        assert!(source.contains("pub struct BaseDetail {\n    pub inherited: bool,"));
    }

    #[test]
    fn lazy_fields_keep_the_scope_where_their_types_were_written() {
        let dir = fixture(
            r#"{"modules":[{"path":"entry.js","declarations":[{
                "name":"Widget", "customElement":true, "tagName":"x-widget",
                "attributes":[{"name":"config", "type":{
                    "text":"{ value: Choice, local: Local['value'] }",
                    "references":[{"name":"Choice", "module":"public.js"}]
                }}],
                "events":[{"name":"submit", "type":{"text":"CustomEvent<{ count: Count }>"}}]
            }]}, {"path":"extra.js", "declarations":[]}]}"#,
            &[
                ("entry.d.ts", "type Choice = string; export type Local = { value: Choice };"),
                ("public.d.ts", "export type Choice = number;"),
                ("extra.d.ts", "export type Count = number;"),
            ],
        );
        let generated = Elements::<Html>::new(dir.path().join("custom-elements.json"))
            .types(dir.path())
            .meta(true)
            .generate()
            .unwrap();
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            quote! {
                let _widget = XWidget::new().config(XWidgetConfig {
                    value: 2.0,
                    local: String::new(),
                });
                let _detail = XWidgetSubmitDetail { count: 1.0 };
            },
        );
    }

    #[test]
    fn indexing_a_union_preserves_distinct_tuple_arms() {
        let dir = fixture(
            r#"{"modules":[{"path":"entry.js","declarations":[{
                "name":"Widget", "customElement":true, "tagName":"x-widget",
                "attributes":[
                    {"name":"forward", "type":{"text":"(['a,false:false:s:b'] | ['a','b'])['length']"}},
                    {"name":"reverse", "type":{"text":"(['a','b'] | ['a,false:false:s:b'])['length']"}}
                ]
            }]}]}"#,
            &[],
        );
        let generated = generate::<Html>(dir.path());
        assert_eq!(generated.diagnostics, []);
        let sofi::custom_data::CustomDataElements(elements) = (&generated).into();
        let attributes = &elements[0].attributes;
        let named = |name| attributes.iter().find(|attr| attr.name == name).unwrap();
        assert_eq!(named("forward").values, ["1", "2"]);
        assert_eq!(named("reverse").values, ["2", "1"]);
    }

    #[test]
    fn local_renamed_type_exports_resolve_to_the_declared_enum() {
        let dir = fixture(
            r#"{"modules": [{"path": "entry.js", "declarations": [
                {"kind": "class", "name": "Palette", "customElement": true, "tagName": "x-palette",
                 "attributes": [{"name": "color", "type": {"text": "Color"}}]}
            ]}]}"#,
            &[
                (
                    "entry.d.ts",
                    "import { r as Color } from './chunk.js';\nexport { type Color };\n",
                ),
                ("chunk.d.ts", "type Color = 'red' | 'blue';\nexport { Color as r };\n"),
            ],
        );
        let generated = generate::<Html>(dir.path());
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            quote! {
                let _red = XPalette::new().color(Color::Red);
                let _blue = XPalette::new().color(Color::Blue);
                assert_eq!(Color::Red.as_str(), "red");
                assert_eq!(Color::Blue.as_str(), "blue");
            },
        );
    }

    #[test]
    fn exported_aliases_preserve_lexical_type_bindings() {
        let dir = fixture(
            r#"{"modules": [{"path": "entry.js", "declarations": [
                {"kind": "class", "name": "Palette", "customElement": true, "tagName": "x-palette",
                 "attributes": [
                    {"name": "public-color", "type": {"text": "PublicColor"}},
                    {"name": "local-color", "type": {"text": "LocalColor"}}
                 ]}
            ]}]}"#,
            &[
                (
                    "entry.d.ts",
                    "import { Inner as PublicColor, Result as LocalColor } from './chunk.js';\n\
                     export { type PublicColor, type LocalColor };\n",
                ),
                (
                    "chunk.d.ts",
                    "type Public = 'red'; type Inner = 'blue'; type Result = Inner;\n\
                     export { Public as Inner, Result };\n",
                ),
            ],
        );
        let generated = generate::<Html>(dir.path());
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            quote! {
                let _palette = XPalette::new()
                    .public_color(Public::Red)
                    .local_color(Inner::Blue);
                assert_eq!(Public::Red.as_str(), "red");
                assert_eq!(Inner::Blue.as_str(), "blue");
            },
        );
    }

    #[test]
    fn qualified_type_references_use_exports_instead_of_private_bindings() {
        let dir = fixture(
            r#"{"modules": [{"path": "element.js", "declarations": [
                {"kind": "class", "name": "Palette", "customElement": true, "tagName": "x-palette",
                 "attributes": [{"name": "color", "type": {
                    "text": "Color", "references": [{"name": "Color", "module": "barrel.js"}]
                 }}]}
            ]}]}"#,
            &[
                ("barrel.d.ts", "type Color = 'private';\nexport { Color } from './public.js';\n"),
                ("public.d.ts", "export type Color = 'public';\n"),
            ],
        );
        let generated = generate::<Html>(dir.path());
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            quote! {
                let _palette = XPalette::new().color(Color::Public);
                assert_eq!(Color::Public.as_str(), "public");
            },
        );
    }

    /// Cache one synthetic declaration package and return its pin.
    fn cached_type_package(
        cache: &Cache,
        number: usize,
        integrity: &str,
        source: &str,
    ) -> (sofi::PackageName, Pin) {
        let name = format!("p{number}");
        let pin = Pin { version: "1.0.0".parse().unwrap(), integrity: integrity.parse().unwrap() };
        let package = cache.package(&pin.integrity);
        fixture::create_dir(package.path()).unwrap();
        fixture::write(
            package.path().join("package.json"),
            format!(r#"{{"name":"{name}","version":"1.0.0","types":"index.d.ts"}}"#),
        )
        .unwrap();
        fixture::write(package.path().join("index.d.ts"), source).unwrap();
        (name.parse().unwrap(), pin)
    }

    /// A re-export chain followed by a type alias and another package import.
    fn mixed_dependency_chain(packages: usize) -> GeneratedModule {
        let dir = fixture(
            r#"{"modules": [{"path": "entry.js", "declarations": [
                {"kind": "class", "name": "Widget", "customElement": true, "tagName": "x-widget",
                 "attributes": [{"name": "value", "type": {"text": "T"}}]}
            ]}]}"#,
            &[("entry.d.ts", "import { T } from 'p1';\n")],
        );
        let cache_dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(cache_dir.path());
        let integrities = [
            "sha512-AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-AgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-AwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-BQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-BgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-BwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            "sha512-CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ];
        let sources = (1..7)
            .map(|number| format!("export {{ T }} from 'p{}';\n", number + 1))
            .chain(std::iter::once("import { U } from 'p8'; export type T = U;\n".to_owned()))
            .chain((8..packages).map(|number| format!("export {{ U }} from 'p{}';\n", number + 1)))
            .chain(std::iter::once("export type U = 'deep';\n".to_owned()));
        let pins: Pins = sources
            .zip(integrities)
            .enumerate()
            .map(|(i, (source, sri))| cached_type_package(&cache, i + 1, sri, &source))
            .collect();
        Elements::<Html>::new(dir.path().join("custom-elements.json"))
            .types(dir.path())
            .cache(cache)
            .pins(pins)
            .generate()
            .unwrap()
    }

    #[test]
    fn mixed_dependency_chain_resolves_at_the_package_depth_limit() {
        let generated = mixed_dependency_chain(8);
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            quote! {
                let _widget = XWidget::new().value(U::Deep);
                assert_eq!(U::Deep.as_str(), "deep");
            },
        );
    }

    #[test]
    fn mixed_dependency_chain_stops_beyond_the_package_depth_limit() {
        let generated = mixed_dependency_chain(9);
        assert_eq!(
            generated.diagnostics,
            [Diagnostic::Unresolved {
                tag: "x-widget".parse().unwrap(),
                member: Member::Attribute,
                name: "value".to_owned(),
                ty: "T".to_owned(),
            }]
        );
    }

    #[test]
    fn unqualified_definitions_are_local_and_invalid_references_are_not_guessed() {
        let generated =
            Elements::<Html>::new("fixtures/cem/unqualified-definitions.json").generate().unwrap();
        assert_eq!(generated.diagnostics, []);
        assert_eq!(public_tags(&generated), ["XLocal"]);
        run(
            &generated,
            quote! {
                let _local = XLocal::new().local(true);
                assert_eq!(Tag::XLocal.name(), "x-local");
                assert_eq!(module_imports(&[Tag::XLocal]), ["local.js"]);
            },
        );
    }

    #[test]
    fn explicit_tag_wins_and_matching_registration_does_not_duplicate_it() {
        let dir = fixture(
            r#"{"modules": [
                {"path": "class.js", "declarations": [
                    {"kind": "class", "name": "Explicit", "customElement": true, "tagName": "x-explicit"}
                ]},
                {"path": "register.js", "exports": [
                    {"kind": "custom-element-definition", "name": "x-explicit",
                     "declaration": {"name": "Explicit", "module": "class.js"}},
                    {"kind": "custom-element-definition", "name": "x-alias",
                     "declaration": {"name": "Explicit", "module": "class.js"}}
                ]}
            ]}"#,
            &[],
        );
        let generated = generate::<Html>(dir.path());
        assert_eq!(generated.diagnostics, []);
        assert_eq!(public_tags(&generated), ["XExplicit"]);
        run(
            &generated,
            quote! {
                let _explicit = XExplicit::new();
                assert_eq!(Tag::XExplicit.name(), "x-explicit");
                assert_eq!(XExplicit::MODULE, "register.js");
                assert_eq!(module_imports(&[Tag::XExplicit]), ["register.js"]);
            },
        );
    }

    #[test]
    fn invalid_and_conflicting_definitions_use_existing_diagnostics() {
        let generated =
            Elements::<Html>::new("fixtures/cem/conflicting-definitions.json").generate().unwrap();
        assert_eq!(generated.diagnostics.len(), 2);
        assert!(
            generated.diagnostics.contains(&Diagnostic::InvalidTag {
                tag: "Plain".to_owned(),
                module: "classes.js".to_owned(),
            }),
            "{:?}",
            generated.diagnostics
        );
        assert!(
            generated.diagnostics.contains(&Diagnostic::DuplicateTag {
                tag: "x-shared".parse().unwrap(),
                module: "classes.js".to_owned(),
            }),
            "{:?}",
            generated.diagnostics
        );
        assert_eq!(public_tags(&generated), ["XShared"]);
        run(
            &generated,
            quote! {
                let _shared = XShared::new().first(true);
                assert_eq!(XShared::MODULE, "first.js");
                assert_eq!(module_imports(&[Tag::XShared]), ["first.js"]);
            },
        );
    }

    #[test]
    fn chunked_package_root_paths_and_hashed_chunk_reexports_generate_attribute_enums() {
        let generated = Elements::<Html>::new("fixtures/chunked-package/dist/custom-elements.json")
            .generate()
            .unwrap();
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            quote! {
                let _button = AcmeButton::new()
                    .color(ButtonColor::Brand)
                    .appearance(ButtonAppearance::Outlined)
                    .size(ButtonSize::L)
                    .r#type(ButtonType::Submit);
                let _cell = AcmeCheckbox::new().shape(CheckboxShape::Circle);
                let _input = AcmeSelect::new().color(InputColor::DarkFixed);
                assert_eq!(AcmeButton::MODULE, "@acme/wc/components/button/define");
                assert_eq!(AcmeCheckbox::MODULE, "@acme/wc/components/checkbox/define");
                assert_eq!(AcmeSelect::MODULE, "@acme/wc/components/select/define");
                assert_eq!(
                    module_imports(&[Tag::AcmeButton]),
                    ["@acme/wc/components/button/define"]
                );
            },
        );
    }
}

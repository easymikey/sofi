#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        process::Command,
    };

    use quote::ToTokens;
    use sofi::{Backend, Cache, Diagnostic, Elements, GeneratedModule, Html, Member, Pin, Pins};

    fn fixture(manifest: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("custom-elements.json"), manifest).unwrap();
        files
            .iter()
            .try_for_each(|(name, text)| std::fs::write(dir.path().join(name), text))
            .unwrap();
        dir
    }

    fn generate<B: Backend + Default>(fixture: &tempfile::TempDir) -> GeneratedModule {
        Elements::<B>::new(fixture.path().join("custom-elements.json"))
            .types(fixture.path())
            .generate()
            .unwrap()
    }

    /// Compile and run a caller of the generated public API, without rendering markup.
    fn run(generated: &GeneratedModule, caller: &str) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("generated.rs"), generated.to_string()).unwrap();
        let main = dir.path().join("main.rs");
        std::fs::write(
            &main,
            format!("mod generated; use generated::*;\nfn main() {{ {caller} }}\n"),
        )
        .unwrap();
        let executable = dir.path().join("caller");
        let compiled = Command::new("rustc")
            .arg("--edition=2024")
            .arg(&main)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{}", String::from_utf8_lossy(&compiled.stderr));
        let output = Command::new(&executable).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }

    fn public_tags(generated: &GeneratedModule) -> Vec<String> {
        syn::parse_file(&generated.to_string())
            .unwrap()
            .items
            .iter()
            .filter_map(|item| syn::parse2::<syn::ItemEnum>(item.to_token_stream()).ok())
            .find(|item| item.ident == "Tag")
            .unwrap()
            .variants
            .iter()
            .map(|variant| variant.ident.to_string())
            .collect()
    }

    fn scoped_fixture() -> tempfile::TempDir {
        fixture(
            r#"{"modules": [
                {"path": "register.js", "declarations": [
                    {"kind": "class", "name": "Widget", "customElement": true,
                     "attributes": [{"name": "decoy"}]}
                ], "exports": [
                    {"kind": "custom-element-definition", "name": "x-widget",
                     "declaration": {"name": "Widget", "module": "class.js"}}
                ]},
                {"path": "class.js", "declarations": [
                    {"kind": "class", "name": "Widget", "customElement": true,
                     "superclass": {"name": "Base", "module": "base.js"},
                     "attributes": [{"name": "mode", "type": {"text": "Mode"}}],
                     "members": [{"kind": "field", "name": "value", "type": {"text": "Value"}}],
                     "events": [{"name": "change", "type": {"text": "CustomEvent<Detail>"}}]}
                ]},
                {"path": "base.js", "declarations": [
                    {"kind": "class", "name": "Base",
                     "attributes": [{"name": "base-mode", "type": {"text": "BaseMode"}}],
                     "members": [{"kind": "field", "name": "baseValue", "type": {"text": "BaseValue"}}],
                     "events": [{"name": "base-change", "type": {"text": "CustomEvent<BaseDetail>"}}]}
                ]}
            ]}"#,
            &[
                (
                    "class.d.ts",
                    "export type Mode = 'class' | 'shared';\n\
                     export type Value = boolean;\n\
                     export interface Detail { count: number }\n\
                     export type BaseMode = 'wrong-class';\n\
                     export type BaseValue = string;\n\
                     export interface BaseDetail { wrong: string }\n",
                ),
                (
                    "base.d.ts",
                    "export type BaseMode = 'base' | 'shared';\n\
                     export type BaseValue = number;\n\
                     export interface BaseDetail { inherited: boolean }\n\
                     export type Mode = 'wrong-base';\n\
                     export type Value = string;\n\
                     export interface Detail { wrong: string }\n",
                ),
                (
                    "register.d.ts",
                    "export type Mode = 'wrong-registration';\n\
                     export type Value = string;\n\
                     export interface Detail { wrong: string }\n\
                     export type BaseMode = 'wrong-registration';\n\
                     export type BaseValue = string;\n\
                     export interface BaseDetail { wrong: string }\n",
                ),
            ],
        )
    }

    #[test]
    fn qualified_registration_keeps_own_and_inherited_declaration_scopes() {
        let generated = generate::<Html>(&scoped_fixture());
        assert_eq!(generated.diagnostics, []);
        assert_eq!(public_tags(&generated), ["XWidget"]);
        run(
            &generated,
            r#"
                let _widget = XWidget::new().mode(Mode::Class).base_mode(BaseMode::Base);
                assert_eq!(Mode::Shared.as_str(), "shared");
                assert_eq!(Detail { count: 3.0 }.count, 3.0);
                assert!(BaseDetail { inherited: true }.inherited);
                assert_eq!(Tag::XWidget.name(), "x-widget");
                assert_eq!(XWidget::MODULE, "register.js");
                assert_eq!(module_imports(&[Tag::XWidget]), ["register.js"]);
            "#,
        );
    }

    #[cfg(all(feature = "leptos", feature = "dioxus"))]
    #[rstest::rstest]
    #[case::leptos(generate::<sofi::leptos::Leptos>)]
    #[case::dioxus(generate::<sofi::dioxus::Dioxus>)]
    fn client_properties_keep_their_declaration_scopes(
        #[case] generate: fn(&tempfile::TempDir) -> GeneratedModule,
    ) {
        let generated = generate(&scoped_fixture());
        assert_eq!(generated.diagnostics, []);
        let source = generated.to_string();
        assert!(source.contains("pub fn value(&self) -> Result<bool, wasm_bindgen::JsValue>"));
        assert!(source.contains("pub fn base_value(&self) -> Result<f64, wasm_bindgen::JsValue>"));
        assert!(source.contains("pub struct Detail {\n    pub count: f64,"));
        assert!(source.contains("pub struct BaseDetail {\n    pub inherited: bool,"));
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
        let generated = generate::<Html>(&dir);
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            r#"
                let _red = XPalette::new().color(Color::Red);
                let _blue = XPalette::new().color(Color::Blue);
                assert_eq!(Color::Red.as_str(), "red");
                assert_eq!(Color::Blue.as_str(), "blue");
            "#,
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
        let generated = generate::<Html>(&dir);
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            r#"
                let _palette = XPalette::new()
                    .public_color(Public::Red)
                    .local_color(Inner::Blue);
                assert_eq!(Public::Red.as_str(), "red");
                assert_eq!(Inner::Blue.as_str(), "blue");
            "#,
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
        let generated = generate::<Html>(&dir);
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            r#"
                let _palette = XPalette::new().color(Color::Public);
                assert_eq!(Color::Public.as_str(), "public");
            "#,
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
        std::fs::create_dir_all(package.path()).unwrap();
        std::fs::write(
            package.path().join("package.json"),
            format!(r#"{{"name":"{name}","version":"1.0.0","types":"index.d.ts"}}"#),
        )
        .unwrap();
        std::fs::write(package.path().join("index.d.ts"), source).unwrap();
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
            r#"
                let _widget = XWidget::new().value(U::Deep);
                assert_eq!(U::Deep.as_str(), "deep");
            "#,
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
        let dir = fixture(
            r#"{"modules": [
                {"path": "other.js", "declarations": [
                    {"kind": "class", "name": "Local", "customElement": true,
                     "attributes": [{"name": "decoy"}]},
                    {"kind": "class", "name": "Remote", "customElement": true}
                ]},
                {"path": "local.js", "declarations": [
                    {"kind": "class", "name": "Local", "customElement": true,
                     "attributes": [{"name": "local", "type": {"text": "boolean"}}]},
                    {"kind": "class", "name": "Ordinary"}
                ], "exports": [
                    {"kind": "custom-element-definition", "name": "x-local",
                     "declaration": {"name": "Local"}},
                    {"kind": "custom-element-definition", "name": "x-global",
                     "declaration": {"name": "Remote"}},
                    {"kind": "custom-element-definition", "name": "x-package",
                     "declaration": {"name": "Local", "module": "local.js", "package": "foreign"}},
                    {"kind": "custom-element-definition", "name": "x-missing-module",
                     "declaration": {"name": "Local", "module": "absent.js"}},
                    {"kind": "custom-element-definition", "name": "x-missing-class",
                     "declaration": {"name": "Absent", "module": "local.js"}},
                    {"kind": "custom-element-definition", "name": "x-missing-reference"},
                    {"kind": "custom-element-definition", "name": "x-not-custom",
                     "declaration": {"name": "Ordinary"}},
                    {"kind": "js", "name": "x-js",
                     "declaration": {"name": "Local", "module": "local.js"}}
                ]}
            ]}"#,
            &[],
        );
        let generated = generate::<Html>(&dir);
        assert_eq!(generated.diagnostics, []);
        assert_eq!(public_tags(&generated), ["XLocal"]);
        run(
            &generated,
            r#"
                let _local = XLocal::new().local(true);
                assert_eq!(Tag::XLocal.name(), "x-local");
                assert_eq!(module_imports(&[Tag::XLocal]), ["local.js"]);
            "#,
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
        let generated = generate::<Html>(&dir);
        assert_eq!(generated.diagnostics, []);
        assert_eq!(public_tags(&generated), ["XExplicit"]);
        run(
            &generated,
            r#"
                let _explicit = XExplicit::new();
                assert_eq!(Tag::XExplicit.name(), "x-explicit");
                assert_eq!(XExplicit::MODULE, "register.js");
                assert_eq!(module_imports(&[Tag::XExplicit]), ["register.js"]);
            "#,
        );
    }

    #[test]
    fn invalid_and_conflicting_definitions_use_existing_diagnostics() {
        let dir = fixture(
            r#"{"modules": [
                {"path": "classes.js", "declarations": [
                    {"kind": "class", "name": "First", "customElement": true,
                     "attributes": [{"name": "first", "type": {"text": "boolean"}}]},
                    {"kind": "class", "name": "Second", "customElement": true,
                     "attributes": [{"name": "second", "type": {"text": "boolean"}}]}
                ]},
                {"path": "first.js", "exports": [
                    {"kind": "custom-element-definition", "name": "x-shared",
                     "declaration": {"name": "First", "module": "classes.js"}},
                    {"kind": "custom-element-definition", "name": "Plain",
                     "declaration": {"name": "First", "module": "classes.js"}}
                ]},
                {"path": "second.js", "exports": [
                    {"kind": "custom-element-definition", "name": "x-shared",
                     "declaration": {"name": "Second", "module": "classes.js"}}
                ]}
            ]}"#,
            &[],
        );
        let generated = generate::<Html>(&dir);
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
            r#"
                let _shared = XShared::new().first(true);
                assert_eq!(XShared::MODULE, "first.js");
                assert_eq!(module_imports(&[Tag::XShared]), ["first.js"]);
            "#,
        );
    }

    fn write_tsdown_package_fixture(root: &Path) -> PathBuf {
        let dist = root.join("dist");
        let components = dist.join("components");
        std::fs::create_dir_all(components.join("button")).unwrap();
        std::fs::create_dir_all(components.join("checkbox-form-cell")).unwrap();
        std::fs::create_dir_all(components.join("dropdown-input")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{
                "name": "@acme/wc",
                "version": "1.0.0",
                "customElements": "./dist/custom-elements.json",
                "exports": {
                    "./components/button": "./dist/components/button.js",
                    "./components/button/define": "./dist/components/button/define.js",
                    "./components/checkbox-form-cell": "./dist/components/checkbox-form-cell.js",
                    "./components/checkbox-form-cell/define": "./dist/components/checkbox-form-cell/define.js",
                    "./components/dropdown-input": "./dist/components/dropdown-input.js",
                    "./components/dropdown-input/define": "./dist/components/dropdown-input/define.js"
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            dist.join("custom-elements.json"),
            r#"{
                "schemaVersion": "1.0.0",
                "modules": [
                    {
                        "kind": "javascript-module",
                        "path": "dist/components/button.js",
                        "declarations": [{
                            "kind": "class",
                            "name": "TuiButton",
                            "customElement": true,
                            "attributes": [
                                {"name": "color", "type": {"text": "ButtonColor"}},
                                {"name": "appearance", "type": {"text": "ButtonAppearance"}},
                                {"name": "size", "type": {"text": "ButtonSize"}},
                                {"name": "type", "type": {"text": "ButtonType"}}
                            ]
                        }]
                    },
                    {
                        "kind": "javascript-module",
                        "path": "dist/components/button/define.js",
                        "exports": [{
                            "kind": "custom-element-definition",
                            "name": "tui-button",
                            "declaration": {"name": "TuiButton", "module": "dist/components/button.js"}
                        }]
                    },
                    {
                        "kind": "javascript-module",
                        "path": "dist/components/checkbox-form-cell.js",
                        "declarations": [{
                            "kind": "class",
                            "name": "TuiCheckboxFormCell",
                            "customElement": true,
                            "attributes": [{"name": "shape", "type": {"text": "CheckboxShape"}}]
                        }]
                    },
                    {
                        "kind": "javascript-module",
                        "path": "dist/components/checkbox-form-cell/define.js",
                        "exports": [{
                            "kind": "custom-element-definition",
                            "name": "tui-checkbox-form-cell",
                            "declaration": {"name": "TuiCheckboxFormCell", "module": "dist/components/checkbox-form-cell.js"}
                        }]
                    },
                    {
                        "kind": "javascript-module",
                        "path": "dist/components/dropdown-input.js",
                        "declarations": [{
                            "kind": "class",
                            "name": "TuiDropdownInput",
                            "customElement": true,
                            "attributes": [{"name": "color", "type": {"text": "InputColor"}}]
                        }]
                    },
                    {
                        "kind": "javascript-module",
                        "path": "dist/components/dropdown-input/define.js",
                        "exports": [{
                            "kind": "custom-element-definition",
                            "name": "tui-dropdown-input",
                            "declaration": {"name": "TuiDropdownInput", "module": "dist/components/dropdown-input.js"}
                        }]
                    }
                ]
            }"#,
        )
        .unwrap();
        write_tsdown_declarations(&dist, &components);
        dist.join("custom-elements.json")
    }

    fn write_tsdown_declarations(dist: &Path, components: &Path) {
        [
            (
                components.join("button/define.d.ts"),
                "import { t as TuiButton } from \"../../button.component-BO0WCQeq.js\";\n\
                 declare global { interface HTMLElementTagNameMap { 'tui-button': TuiButton; } }\n",
            ),
            (
                components.join("button.d.ts"),
                "import { a as ButtonType, i as ButtonSize, n as ButtonAppearance, r as ButtonColor, t as TuiButton } from \"../button.component-BO0WCQeq.js\";\n\
                 export { type ButtonAppearance, type ButtonColor, type ButtonSize, type ButtonType, TuiButton };\n",
            ),
            (
                dist.join("button.component-BO0WCQeq.d.ts"),
                "type ButtonColor = 'brand' | 'dark' | 'neutral';\n\
                 type ButtonAppearance = 'default' | 'outlined' | 'transparent';\n\
                 type ButtonSize = 'xl' | 'l' | 'm' | 's' | 'xs';\n\
                 type ButtonType = 'button' | 'submit' | 'reset';\n\
                 declare class TuiButton {\n\
                   color: ButtonColor;\n\
                   appearance: ButtonAppearance;\n\
                   size: ButtonSize;\n\
                   type: ButtonType;\n\
                 }\n\
                 export { ButtonType as a, ButtonSize as i, ButtonAppearance as n, ButtonColor as r, TuiButton as t };\n",
            ),
            (
                components.join("checkbox-form-cell/define.d.ts"),
                "import { t as TuiCheckboxFormCell } from \"../../checkbox-form-cell.component-vcwuRlHx.js\";\n",
            ),
            (
                components.join("checkbox-form-cell.d.ts"),
                "import { t as TuiCheckboxFormCell } from \"../checkbox-form-cell.component-vcwuRlHx.js\";\n\
                 export { TuiCheckboxFormCell };\n",
            ),
            (
                components.join("dropdown-input/define.d.ts"),
                "import { p as TuiDropdownInput } from \"../../checkbox-form-cell.component-vcwuRlHx.js\";\n",
            ),
            (
                components.join("dropdown-input.d.ts"),
                "import { p as TuiDropdownInput } from \"../checkbox-form-cell.component-vcwuRlHx.js\";\n\
                 export { TuiDropdownInput };\n",
            ),
            (
                dist.join("checkbox-form-cell.component-vcwuRlHx.d.ts"),
                "type CheckboxShape = 'square' | 'circle';\n\
                 type InputColor = 'brand' | 'dark' | 'dark-fixed' | 'light';\n\
                 declare class TuiCheckboxFormCell { shape: CheckboxShape; }\n\
                 declare class TuiDropdownInput { color: InputColor; }\n\
                 export { TuiDropdownInput as p, TuiCheckboxFormCell as t };\n",
            ),
        ]
        .into_iter()
        .try_for_each(|(path, content)| std::fs::write(path, content))
        .unwrap();
    }

    #[test]
    fn tsdown_package_root_paths_and_chunk_reexports_generate_attribute_enums() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = write_tsdown_package_fixture(dir.path());
        let generated = Elements::<Html>::new(&manifest).generate().unwrap();
        assert_eq!(generated.diagnostics, []);
        run(
            &generated,
            r#"
                let _button = TuiButton::new()
                    .color(ButtonColor::Brand)
                    .appearance(ButtonAppearance::Outlined)
                    .size(ButtonSize::L)
                    .r#type(ButtonType::Submit);
                let _cell = TuiCheckboxFormCell::new().shape(CheckboxShape::Circle);
                let _input = TuiDropdownInput::new().color(InputColor::DarkFixed);
                assert_eq!(TuiButton::MODULE, "@acme/wc/components/button/define");
                assert_eq!(TuiCheckboxFormCell::MODULE, "@acme/wc/components/checkbox-form-cell/define");
                assert_eq!(TuiDropdownInput::MODULE, "@acme/wc/components/dropdown-input/define");
                assert_eq!(
                    module_imports(&[Tag::TuiButton]),
                    ["@acme/wc/components/button/define"]
                );
            "#,
        );
    }
}

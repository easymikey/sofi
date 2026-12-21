#[cfg(test)]
mod tests {
    use sofi::html::Elements;
    use sofi_test_common::fixture;

    /// The generated module of a library of `files` (name and text) whose
    /// manifest is `manifest`.
    fn generate(manifest: &str, files: &[(&str, &str)]) -> String {
        let dir = tempfile::tempdir().unwrap();
        fixture::create_dir(dir.path().join("dist")).unwrap();
        files
            .iter()
            .try_for_each(|(name, text)| fixture::write(dir.path().join(name), text))
            .unwrap();
        let path = dir.path().join("custom-elements.json");
        fixture::write(&path, manifest).unwrap();
        Elements::new(&path)
            .meta(true)
            .generate()
            .unwrap()
            .to_string()
            .replace(&path.display().to_string(), "<manifest>")
    }

    fn module(path: &str, tag: &str, member: &str) -> String {
        format!(
            r#"{{"path": "{path}", "declarations": [{{"name": "C", "customElement": true,
        "tagName": "{tag}", {member}}}]}}"#
        )
    }

    fn event(ty: &str) -> String {
        format!(r#""events": [{{"name": "x-go", "type": {{"text": "{ty}"}}}}]"#)
    }

    fn attribute(ty: &str) -> String {
        format!(r#""attributes": [{{"name": "cfg", "type": {{"text": "{ty}"}}}}]"#)
    }

    #[rstest::rstest]
    #[case::alias("Node", "export type Node = { next?: Node };")]
    #[case::interface("Tree", "export interface Tree { children?: Tree[] }")]
    fn recursive_objects_fall_back_without_overflow(#[case] name: &str, #[case] types: &str) {
        let manifest = format!(r#"{{"modules":[{}]}}"#, module("a.js", "x-a", &attribute(name)));
        let text = generate(&manifest, &[("a.d.ts", types)]);
        assert!(text.contains("pub fn cfg("));
        assert!(!text.contains(&format!("pub struct {name} {{")));
    }

    #[rstest::rstest]
    #[case::union("IconName")]
    #[case::enumeration("IconKind")]
    #[case::class_default("T")]
    fn bundled_declarations_resolve_missing_source_modules(#[case] name: &str) {
        let manifest = format!(
            r#"{{"modules":[{}]}}"#,
            module("src/components/icon.ts", "x-icon", &attribute(name))
        );
        let text = generate(
            &manifest,
            &[
                (
                    "package.json",
                    r#"{"name":"icons","version":"1.0.0","types":"./dist/index.d.ts"}"#,
                ),
                (
                    "dist/index.d.ts",
                    "export type IconName = 'sun' | 'moon'; export enum IconKind { Sun = 'sun', Moon = 'moon' } export declare class C<T = IconName> {}",
                ),
            ],
        );
        assert!(text.contains("Sun,") && text.contains("Moon,"), "unresolved {name}");
    }

    const TYPES: &str = "export interface Go { count: number }\n";

    #[test]
    fn a_detail_named_in_another_file_of_the_library_is_generated() {
        // given an element whose file does not import `Go`, declared in types.d.ts
        let manifest = format!(
            r#"{{"modules": [{}, {}]}}"#,
            module("a.js", "x-a", &event("CustomEvent<Go>")),
            module("types.js", "x-t", &attribute("string")),
        );

        // when the library is generated
        let text = generate(&manifest, &[("a.d.ts", ""), ("types.d.ts", TYPES)]);

        // then `Go` is a struct and the event's detail
        assert!(text.contains("pub struct Go {"));
        assert!(text.contains("/// Detail: [`Go`]."));
    }

    #[test]
    fn a_detail_name_no_file_declares_stays_text() {
        // given an event typed with a name nothing declares
        let manifest =
            format!(r#"{{"modules": [{}]}}"#, module("a.js", "x-a", &event("CustomEvent<Nope>")));

        // when the library is generated
        let text = generate(&manifest, &[("a.d.ts", "")]);

        // then no type is made and the text is kept
        assert!(!text.contains("struct Nope"));
        assert!(text.contains(r#"ty: "CustomEvent<Nope>""#));
    }

    #[test]
    fn a_detail_declared_by_two_files_is_not_guessed() {
        // given two files that both declare `Go`, and an event in a third
        let manifest = format!(
            r#"{{"modules": [{}, {}, {}]}}"#,
            module("a.js", "x-a", &event("CustomEvent<Go>")),
            module("b.js", "x-b", &attribute("string")),
            module("c.js", "x-c", &attribute("string")),
        );

        // when the library is generated
        let text = generate(
            &manifest,
            &[
                ("a.d.ts", ""),
                ("b.d.ts", TYPES),
                ("c.d.ts", "export interface Go { name: string }\n"),
            ],
        );

        // then neither is picked
        assert!(!text.contains("pub struct Go {"));
    }

    /// Two files of one library declare an interface `Config` with other fields.
    #[test]
    fn two_named_types_with_one_name_stay_apart() {
        // given two elements, each typing `cfg` with its own `Config`
        let manifest = format!(
            r#"{{"modules": [{}, {}]}}"#,
            module("a.js", "x-a", &attribute("Config")),
            module("b.js", "x-b", &attribute("Config")),
        );

        // when the library is generated
        let text = generate(
            &manifest,
            &[
                ("a.d.ts", "export interface Config { alpha: number }\n"),
                ("b.d.ts", "export interface Config { beta: string }\n"),
            ],
        );

        // then both are generated, the second under a fresh name
        assert!(text.contains("pub struct Config {\n    pub alpha: f64,"));
        assert!(text.contains("pub struct Config2 {\n    pub beta: String,"));
    }

    #[rstest::rstest]
    #[case::generic_rest_tuple(
        "export type List<T> = [...T]; export interface Item { id: number }",
        "CustomEvent<List<[Item, string]>>",
        "pub struct Item {"
    )]
    #[case::generic_conditional_object(
        "export type NonNull<T> = T extends null ? never : T; export interface Go { count: number }",
        "CustomEvent<NonNull<Go | null>>",
        "pub struct Go {"
    )]
    fn generic_rest_tuples_and_conditionals_resolve_across_dts(
        #[case] defs: &str,
        #[case] event_ty: &str,
        #[case] expected_struct: &str,
    ) {
        let manifest = format!(
            r#"{{"modules":[{},{}]}}"#,
            module("a.js", "x-a", &event(event_ty)),
            module("types.js", "x-t", &attribute("string")),
        );
        let text = generate(&manifest, &[("a.d.ts", ""), ("types.d.ts", defs)]);
        assert!(text.contains(expected_struct), "missing `{expected_struct}` in:\n{text}");
    }
}

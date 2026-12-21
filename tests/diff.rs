#[cfg(test)]
mod tests {
    use sofi::GeneratedModule;
    use sofi_test_common::fixture;

    /// The elements of a manifest with one `x-a` element declaring `slots`.
    fn with_slots(slots: &str) -> GeneratedModule {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom-elements.json");
        fixture::write(
            &path,
            format!(
                r#"{{"schemaVersion":"1.0.0","modules":[{{"kind":"javascript-module","path":"x.js","declarations":[{{"kind":"class","name":"X","customElement":true,"tagName":"x-a","slots":[{slots}]}}]}}]}}"#
            ),
        )
        .unwrap();
        sofi::html::Elements::new(path).generate().unwrap()
    }

    fn whats(old: &GeneratedModule, new: &GeneratedModule) -> Vec<String> {
        sofi::diff::diff(old, new).into_iter().map(|change| change.message).collect()
    }

    fn with_property(ty: &str) -> GeneratedModule {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom-elements.json");
        let manifest = serde_json::json!({"modules":[{"path":"x.js","declarations":[{
            "name":"X", "customElement":true, "tagName":"x-a", "members":[{
                "kind":"field", "name":"callbacks", "type":{"text":ty}
            }]
        }]}]});
        fixture::write(&path, manifest.to_string()).unwrap();
        sofi::html::Elements::new(path).generate().unwrap()
    }

    #[test]
    fn function_to_array_changes_both_property_signatures() {
        let changes = whats(&with_property("() => void"), &with_property("Array<() => void>"));
        assert_eq!(
            changes,
            [
                "property `callbacks` getter type `js_sys::Function` → `wasm_bindgen::JsValue`",
                "property `callbacks` setter type `js_sys::Function` → `wasm_bindgen::JsValue`",
            ]
        );
    }

    #[test]
    fn the_default_slot_is_named_as_such() {
        let default = with_slots("");
        let named = with_slots(r#"{"name":"x"}"#);
        assert_eq!(whats(&default, &named), ["default slot removed", "slot `x` added"]);
        assert_eq!(whats(&named, &default), ["slot `x` removed", "default slot added"]);
    }

    #[rstest::rstest]
    #[case::privacy_toggle(
        r#"{"modules":[{"path":"x.js","declarations":[{"name":"X","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"callbacks","privacy":"protected","type":{"text":"string"}}]}]}]}"#,
        r#"{"modules":[{"path":"x.js","declarations":[{"name":"X","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"callbacks","privacy":"private","type":{"text":"string"}}]}]}]}"#,
        &[],
    )]
    #[case::nullish_property_and_readonly(
        r#"{"modules":[{"path":"x.js","declarations":[{"name":"X","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"callbacks","type":{"text":"string"}}]}]}]}"#,
        r#"{"modules":[{"path":"x.js","declarations":[{"name":"X","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"callbacks","readonly":true,"type":{"text":"string | null"}}]}]}]}"#,
        &[
            "property `callbacks` setter removed",
            "property `callbacks` getter return became optional",
        ],
    )]
    fn property_and_privacy_diff_cases(
        #[case] old_json: &str,
        #[case] new_json: &str,
        #[case] expected: &[&str],
    ) {
        let build = |json: &str| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("custom-elements.json");
            fixture::write(&path, json).unwrap();
            sofi::html::Elements::new(path).generate().unwrap()
        };
        assert_eq!(whats(&build(old_json), &build(new_json)), expected);
    }
}

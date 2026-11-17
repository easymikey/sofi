//! `sofi::diff` words for slots.

#[cfg(test)]
mod tests {
    use sofi::Generated;

    /// The elements of a manifest with one `x-a` element declaring `slots`.
    fn with_slots(slots: &str) -> Generated {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom-elements.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"schemaVersion":"1.0.0","modules":[{{"kind":"javascript-module","path":"x.js","declarations":[{{"kind":"class","name":"X","customElement":true,"tagName":"x-a","slots":[{slots}]}}]}}]}}"#
            ),
        )
        .unwrap();
        sofi::html::Elements::new(path).generate().unwrap()
    }

    fn whats(old: &Generated, new: &Generated) -> Vec<String> {
        sofi::diff(old, new).into_iter().map(|change| change.message).collect()
    }

    #[test]
    fn the_default_slot_is_named_as_such() {
        let default = with_slots("");
        let named = with_slots(r#"{"name":"x"}"#);
        assert_eq!(whats(&default, &named), ["default slot removed", "slot `x` added"]);
        assert_eq!(whats(&named, &default), ["slot `x` removed", "default slot added"]);
    }
}

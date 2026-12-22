#[cfg(test)]
mod tests {
    use std::path::Path;

    use sofi::Codegen;
    use sofi_test_common::fixture;

    #[test]
    fn one_plan_writes_maud_and_leptos_files() {
        // given
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/button.json");
        let plan = Codegen::from([
            Codegen::file("pages.rs", sofi::maud::Elements::new(&manifest)),
            Codegen::file("app.rs", sofi::leptos::Elements::new(&manifest)),
        ]);
        let out = tempfile::tempdir().unwrap();

        // when
        plan.write_to(out.path()).unwrap();

        // then
        assert!(fixture::is_file(out.path().join("pages.rs")).unwrap());
        assert!(fixture::is_file(out.path().join("app.rs")).unwrap());
    }
}

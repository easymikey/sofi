//! A build script generating two ports through the facade.

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sofi::Codegen;

    #[test]
    fn one_plan_writes_maud_and_leptos_files() {
        // given
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/button.json");
        let plan = Codegen::from([
            Codegen::file("pages.rs", sofi::maud::Elements::new(&manifest)),
            Codegen::file("app.rs", sofi::leptos::Elements::new(&manifest)),
        ]);
        let out = tempfile::tempdir().unwrap();

        // when
        plan.write_to(out.path()).unwrap();

        // then
        std::fs::metadata(out.path().join("pages.rs")).unwrap();
        std::fs::metadata(out.path().join("app.rs")).unwrap();
    }
}

//! A build script generating two ports through the facade.

use std::path::Path;

use sofi::Codegen;

#[test]
fn one_plan_writes_maud_and_leptos_files() -> Result<(), Box<dyn std::error::Error>> {
    // given
    let manifest =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../sofi-codegen/tests/fixtures/button.json");
    let plan = Codegen::from([
        Codegen::file("pages.rs", sofi::maud::Elements::new(&manifest)),
        Codegen::file("app.rs", sofi::leptos::Elements::new(&manifest)),
    ]);
    let out = tempfile::tempdir()?;

    // when
    plan.write_to(out.path())?;

    // then
    std::fs::metadata(out.path().join("pages.rs"))?;
    std::fs::metadata(out.path().join("app.rs"))?;
    Ok(())
}

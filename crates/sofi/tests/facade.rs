//! A build script generating two ports through the facade.

use std::path::Path;

use sofi::Plan;

#[test]
fn one_plan_writes_maud_and_leptos_files() -> Result<(), Box<dyn std::error::Error>> {
    // given
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sofi-core/tests/fixtures/button.json");
    let plan = Plan::from([
        Plan::file("pages.rs", sofi::maud::Elements::new(&manifest)),
        Plan::file("app.rs", sofi::leptos::Elements::new(&manifest)),
    ]);
    let out = tempfile::tempdir()?;

    // when
    plan.write_to(out.path())?;

    // then
    std::fs::metadata(out.path().join("pages.rs"))?;
    std::fs::metadata(out.path().join("app.rs"))?;
    Ok(())
}

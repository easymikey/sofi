use kitgen::{Codegen, Elements, maud::TypedMaud};
use std::{collections::BTreeSet, env, error::Error, fs, path::PathBuf};

const MANIFEST: &str = "../fixtures/shoelace-2.20.1.json";
fn main() -> Result<(), Box<dyn Error>> {
    Codegen::from([
        Codegen::file(
            "collision.rs",
            Elements::<TypedMaud>::new("../fixtures/colliding-tags.json"),
        ),
        Codegen::file("reserved.rs", Elements::<TypedMaud>::new("../fixtures/reserved.json")),
        Codegen::file("library.rs", Elements::<TypedMaud>::new(MANIFEST)),
        Codegen::file(
            "ui.rs",
            Elements::<TypedMaud>::new("../fixtures/button.json").rename(["sl-*=ui-*".parse()?]),
        ),
    ])
    .run()?;
    // Derive the independent oracle from the manifest, not from the schema under test.
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(MANIFEST)?)?;
    let tags: BTreeSet<_> = manifest["modules"]
        .as_array()
        .ok_or("missing modules")?
        .iter()
        .flat_map(|m| m["declarations"].as_array().into_iter().flatten())
        .filter_map(|d| d["tagName"].as_str())
        .collect();
    assert!(!tags.is_empty());
    let markup = tags.iter().map(|t| format!("{t} {{}} ")).collect::<String>();
    let expected = tags.iter().map(|t| format!("<{t}></{t}>")).collect::<String>();
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("all.rs"),
        format!("assert_eq!(crate::library::html! {{ {markup} }}.into_string(), {expected:?})"),
    )?;
    Ok(())
}

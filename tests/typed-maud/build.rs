use std::{collections::BTreeMap, env, error::Error, fs, path::PathBuf};

use kitgen::{Codegen, Elements, maud::TypedMaud};
use proc_macro2::{LexError, TokenStream};
use quote::quote;

const MANIFEST: &str = "../fixtures/shoelace-2.20.1.json";
fn main() -> Result<(), Box<dyn Error>> {
    #[cfg(feature = "used-bundle")]
    kitgen::build::sync_used_bundle()?;
    Codegen::from([
        Codegen::file(
            "collision.rs",
            Elements::<TypedMaud>::new("../fixtures/colliding-tags.json"),
        ),
        Codegen::file("reserved.rs", Elements::<TypedMaud>::new("../fixtures/reserved.json")),
        Codegen::file("style_slot.rs", Elements::<TypedMaud>::new("style-slot.json")),
        Codegen::file("library.rs", Elements::<TypedMaud>::new(MANIFEST)),
        Codegen::file(
            "ui.rs",
            Elements::<TypedMaud>::new("../fixtures/button.json").rename(["sl-*=ui-*".parse()?]),
        ),
    ])
    .quiet()
    .run()?;
    // Derive the independent oracle from the manifest, not from the schema under test.
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(MANIFEST)?)?;
    let builders_by_tag: BTreeMap<_, _> = manifest["modules"]
        .as_array()
        .ok_or("missing modules")?
        .iter()
        .flat_map(|module| module["declarations"].as_array().into_iter().flatten())
        .filter_map(|declaration| declaration["tagName"].as_str().map(|tag| (tag, declaration)))
        .map(|(tag, declaration)| {
            Ok((tag, declaration["name"].as_str().ok_or("missing declaration name")?))
        })
        .collect::<Result<_, Box<dyn Error>>>()?;
    assert!(!builders_by_tag.is_empty());
    // In this unrenamed fixture the declaration name is the public builder name.
    let cases = builders_by_tag
        .into_iter()
        .map(|(tag, builder_name)| {
            let builder = builder_name.parse::<TokenStream>()?;
            let markup = tag.parse::<TokenStream>()?;
            Ok(quote! { check!(#builder, #tag; #markup); })
        })
        .collect::<Result<TokenStream, LexError>>()?;
    fs::write(PathBuf::from(env::var("OUT_DIR")?).join("all.rs"), quote!({ #cases }).to_string())?;
    Ok(())
}

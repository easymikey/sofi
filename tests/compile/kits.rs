use std::{collections::BTreeMap, path::Path};

use sofi::{Cache, ParseError, Pin, Pins, maud::Elements};

/// Compile the same bindings whose diagnostics are checked in `real.rs`.
pub(crate) fn libraries(tests: &str) -> Result<BTreeMap<&'static str, Elements>, ParseError> {
    let fixtures = Path::new(tests).join("fixtures");
    let kit = |manifest: &str| {
        Elements::new(fixtures.join(manifest)).cache(Cache::new(fixtures.join("cache")))
    };
    Ok(BTreeMap::from([
        (
            "lion",
            kit("lion-0.26.0.json").types(fixtures.join("lion/dist-types")).pins(lion_pins()?),
        ),
        ("material_web", kit("material-web-2.5.0.json")),
        ("shoelace", kit("shoelace-2.20.1.json")),
        ("webawesome", kit("webawesome-3.14.0.json").types(fixtures.join("webawesome"))),
    ]))
}

fn lion_pins() -> Result<Pins, ParseError> {
    [
        (
            "awesome-phonenumber",
            (6, 0, 0),
            "sha512-AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
        (
            "cycle-a",
            (1, 0, 0),
            "sha512-AgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
        (
            "cycle-b",
            (1, 0, 0),
            "sha512-AwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
        (
            "deeper-package",
            (1, 0, 0),
            "sha512-BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        ),
    ]
    .into_iter()
    .map(|(name, version, integrity)| {
        Ok((name.parse()?, Pin { version: version.into(), integrity: integrity.parse()? }))
    })
    .collect()
}

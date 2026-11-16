#!/bin/sh
set -e
cd "$(dirname "$0")/../crates/sofi-codegen"
# The fixtures resolve dependency types from the checked-in package cache.
C="$PWD/tests/fixtures/cache"
cargo build -q -p sofi-cli
B=../../target/debug/sofi
g() { $B gen "$@" --cache "$C" >/dev/null; }
# `gd`/`gl`: run in the backend crate, for its own fixtures.
gd() { (cd ../sofi-dioxus && ../../target/debug/sofi gen "$@" --cache "$C" >/dev/null); }
gl() { (cd ../sofi-leptos && ../../target/debug/sofi gen "$@" --cache "$C" >/dev/null); }
F=tests/fixtures; G=tests/generated; M=../sofi-maud/tests/generated; L=../sofi-leptos/tests/generated; D=../sofi-dioxus/tests/generated
g $F/bare.json -o $G/bare.rs
g $F/reserved.json -o $G/reserved.rs
g $F/css.json -o $G/css.rs
g $F/json.json -o $G/json.rs
g $F/properties.json -o $G/properties.rs
g $F/button.json -o $G/button.rs
g $F/escaping.json -o $G/escaping.rs
g $F/scripts/shoelace/custom-elements.json -o $G/scripts_shoelace.rs
g $F/scripts/shoelace/custom-elements.json -o $G/scripts_dialog.rs --only sl-dialog
g $F/scripts/shoelace/custom-elements.json -o $G/scripts_acme.rs --rename 'sl-*=acme-*'
g $F/scripts/webawesome/custom-elements.json -o $G/scripts_webawesome.rs
g $F/scripts/material/custom-elements.json -o $G/scripts_material.rs
g $F/deprecated.json -o $G/deprecated.rs
g $F/deprecated.json -o $M/deprecated.rs --backend maud
g $F/events.json -o $G/events.rs --types $F/events
g $F/names.json -o $G/names.rs --types $F/names
g $F/lion-0.26.0.json -o $G/lion.rs --types $F/lion/dist-types
g $F/material-web-2.5.0.json -o $G/material_web.rs
g $F/shoelace-2.20.1.json -o $G/shoelace.rs
g $F/webawesome-3.14.0.json -o $G/webawesome.rs --types $F/webawesome
g $F/button.json -o $M/button.rs --backend maud
g $F/shoelace-2.20.1.json -o $M/shoelace.rs --backend maud
g $F/button.json -o $M/button_acme.rs --backend maud --rename 'sl-*=acme-*'
g $F/shoelace-2.20.1.json -o $M/shoelace_split --backend maud --layout modules
g $F/button.json -o $D/button.rs --backend dioxus
g $F/shoelace-2.20.1.json -o $D/shoelace.rs --backend dioxus
g $F/button.json -o $D/button_acme.rs --backend dioxus --rename 'sl-*=acme-*'
g $F/details.json -o $D/details.rs --backend dioxus
g $F/shoelace-2.20.1.json -o $D/shoelace_split --backend dioxus --layout modules
g $F/button.json -o $L/button.rs --backend leptos
g $F/shoelace-2.20.1.json -o $L/shoelace.rs --backend leptos
g $F/button.json -o $L/button_acme.rs --backend leptos --rename 'sl-*=acme-*'
g $F/details.json -o $L/details.rs --backend leptos
g $F/shoelace-2.20.1.json -o $L/shoelace_split --backend leptos --layout modules
for f in clash plain raw property slot-and-property; do
  gd tests/fixtures/$f.json -o tests/generated/$(echo $f | tr - _).rs --backend dioxus
done
for f in clash plain raw; do
  gl tests/fixtures/$f.json -o tests/generated/$f.rs --backend leptos
done

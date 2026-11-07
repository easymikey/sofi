#!/bin/sh
set -e
cd "$(dirname "$0")/../crates/sofi-core"
cargo build -q -p sofi-cli
B=../../target/debug/sofi
g() { $B gen "$@" >/dev/null; }
F=tests/fixtures; G=tests/generated
g $F/bare.json -o $G/bare.rs
g $F/css.json -o $G/css.rs
g $F/json.json -o $G/json.rs
g $F/properties.json -o $G/properties.rs
g $F/button.json -o $G/button.rs
g $F/deprecated.json -o $G/deprecated.rs
g $F/deprecated.json -o $G/maud/deprecated.rs --backend maud
g $F/events.json -o $G/events.rs --package $F/events
g $F/names.json -o $G/names.rs --package $F/names
g $F/lion-0.26.0.json -o $G/lion.rs --package $F/lion/dist-types
g $F/material-web-2.5.0.json -o $G/material_web.rs
g $F/shoelace-2.20.1.json -o $G/shoelace.rs
g $F/webawesome-3.14.0.json -o $G/webawesome.rs --package $F/webawesome
for b in maud dioxus leptos; do
  g $F/button.json -o $G/$b/button.rs --backend $b
  g $F/shoelace-2.20.1.json -o $G/$b/shoelace.rs --backend $b
  g $F/button.json -o $G/$b/button_acme.rs --backend $b --tag-prefix-from sl- --tag-prefix-to acme-
done
g $F/shoelace-2.20.1.json -o $G/maud/shoelace_split --backend maud --split
for b in dioxus leptos; do
  g $F/details.json -o $G/$b/details.rs --backend $b
done

# Errors

Each `sofi_core::Error` variant, its text and how to fix it. Only the variants listed here are documented so far.

- `Glob`: `tag glob "SL-BUTTON" has 'S', which a custom element name cannot have; did you mean "sl-button"?`. Write the glob in lower case; the suggestion appears when the lower-case glob matches a tag.
- `RenamedTag`: `renaming <sl-button> with "sl-*" = "Acme-*" gives "Acme-button", which is not a custom element name`. Fix the `to` pattern of the named rule so the result is lower case, starts with a letter and has a `-`.
- `Placement`: `cannot place "": is empty`. Give a non-empty path relative to the output root, without `..`, that overlaps no other placement.
- `NoElements`: `nothing to generate: "custom-elements.json" declares no custom element`. Check the manifest path and that the manifest lists custom elements.
- `NothingSelected`: `nothing to generate: no element of "custom-elements.json" is left after only and except`. Loosen `only` or `except`, or check the manifest has the elements.

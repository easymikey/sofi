# Changelog

<!-- next-header -->
## [Unreleased] - ReleaseDate

### Features

- **cli:** Set or move one npm scope with `sofi registry set @scope URL`

### Fixes

- **cli:** Use the validated Rust output path even if a package name changes during generation
- **cli:** Honor nested registry TLS settings and select npm tokens for the request URL
- **core:** Reject malformed Cargo metadata before editing pins and preserve the document when pins are unchanged

## [0.2.0] - 2026-12-03

### Breaking

- **core:** Construct a registry with `Registry::new(url, tokens)` instead of a struct literal

### Features

- **cli:** Configure default and scope-specific npm registries in `sofi.toml` or `Cargo.toml`
- **cli:** Set the default npm registry with `sofi registry default` and write named scope routes with `sofi registry add`
- **cli:** Configure certificate verification per named npm registry

### Fixes

- **cli:** Trust operating system certificates when connecting to npm registries

## [0.1.0] - 2026-12-03

### Features

- **codegen:** Generate typed HTML, Maud, Leptos, and Dioxus bindings from `custom-elements.json` and `.d.ts` files
- **codegen:** Emit union enums, slots, CSS parts and custom properties, event detail readers, `bind_value` props, and mounted handles
- **codegen:** Support `file`, `modules`, and per-tag `features` layouts, tag filtering, renaming, prefix stripping, and HTML/CSS custom data
- **build:** Add `sofi::Elements`, `sofi::Codegen`, `sofi::reconcile`, and `sofi::build()` for `build.rs` codegen
- **cli:** Add `init`, `add`, `update`, `remove`, `prune`, `pins`, `why`, `fetch`, and `vendor` with SHA-512 pins and `.npmrc` tokens
- **cli:** Add `lint`, `diff`, `outdated`, `audit`, `--format json`, `completions`, and `man`

<!-- next-url -->
[Unreleased]: https://github.com/easymikey/sofi/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/easymikey/sofi/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/easymikey/sofi/releases/tag/v0.1.0

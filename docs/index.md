# sofi documentation

## Tutorial

- [From a web components library to maud markup](tutorial/web-components-to-maud.md): init, generate, vendor and render a page with the import map.

## How-to

- [Use a library from a private registry](how-to/private-registry.md): `--registry` and the `.npmrc` token line.
- [Use your own library from a folder](how-to/library-from-a-folder.md): a path dependency.
- [Update a library and see what changed](how-to/update-a-library.md): `sofi update` and `sofi diff`.
- [Regenerate from build.rs](how-to/regenerate-from-build-rs.md): `sofi init --build-rs` and `OUT_DIR`.
- [Silence dead-code warnings](how-to/silence-dead-code-warnings.md): `#[allow(dead_code)]`, `[lints.rust]` or the `features` layout.

- [Use a library through its own bundle](how-to/use-a-library-bundle.md): the library's loader instead of the import map.

New pages start from the `_template.md` of their section.

## Reference

- [CLI](reference/cli.md): every subcommand with its flags and examples, generated from the clap definitions.
- [sofi.toml](reference/sofi-toml.md): the keys of a `[dependencies]` entry.
- [Type mapping](reference/type-mapping.md): TypeScript types to Rust.
- [Errors](reference/errors.md): the errors sofi reports.
- [Glossary](reference/glossary.md): the vocabulary of the CLI, `sofi.toml`, the docs and the API.

## Explanation

- [The public API](explanation/api.md): what, where and effect.
- [Server render](explanation/server-render.md): what the HTML output can set.

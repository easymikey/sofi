# sofi documentation

## Tutorial

Nothing yet; pages start from [`_template.md`](tutorial/_template.md).

## How-to

Nothing yet; pages start from [`_template.md`](how-to/_template.md).

## Reference

- [CLI](reference/cli.md): every subcommand, its flags and the JSON lines.
- [sofi.toml](reference/sofi-toml.md): the keys of a `[dependencies]` entry.
- [Type mapping](reference/type-mapping.md): TypeScript types to Rust.
- [Errors](reference/errors.md): the errors sofi reports.
- [Glossary](../GLOSSARY.md): the vocabulary of the CLI, `sofi.toml`, the docs and the API.

## Explanation

- [The public API](explanation/api.md): what, where and effect.
- [Server render](explanation/server-render.md): what the HTML output can set.
- [Decisions](explanation/decisions/0001-record-decisions-in-the-repo.md): why the code is shaped this way ([0002](explanation/decisions/0002-layer-rules-in-clippy-toml.md), [0003](explanation/decisions/0003-generated-items-allow-dead-code.md), [0004](explanation/decisions/0004-one-facade-crate.md), [0005](explanation/decisions/0005-swc-parser-msrv-1-88.md), [0006](explanation/decisions/0006-own-dts-resolver.md), [0007](explanation/decisions/0007-dependencies-and-pins-in-sofi-toml.md), [0008](explanation/decisions/0008-registries-and-tokens-from-npmrc.md), [0009](explanation/decisions/0009-vendored-js-with-import-map.md), [0010](explanation/decisions/0010-generated-code-has-no-runtime-dependencies.md)).

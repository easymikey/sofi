# Fixtures

- `button.json`: hand-written sample.
- `lion-0.26.0.json`: `@lion/ui` 0.26.0, MIT, https://registry.npmjs.org/@lion/ui/-/ui-0.26.0.tgz
- `material-web-2.5.0.json`: `@material/web` 2.5.0, Apache-2.0, https://registry.npmjs.org/@material/web/-/web-2.5.0.tgz
- `shoelace-2.20.1.json`: `@shoelace-style/shoelace` 2.20.1, MIT, https://registry.npmjs.org/@shoelace-style/shoelace/-/shoelace-2.20.1.tgz
- `webawesome-3.14.0.json`: `@awesome.me/webawesome` 3.14.0, MIT, https://registry.npmjs.org/@awesome.me/webawesome/-/webawesome-3.14.0.tgz
- `named.json` and `named/`: hand-written sample for named types.
- `lion/dist-types/`: `.d.ts` files from `@lion/ui` 0.26.0 (MIT), same tarball as `lion-0.26.0.json`; package-relative paths kept. Pass `--types tests/fixtures/lion/dist-types`, the directory the manifest's module paths map onto; next to a `package.json` whose `types` points into `dist-types/`, `sofi gen` finds it without the flag.
- `webawesome/`: `.d.ts` files from `dist/` of `@awesome.me/webawesome` 3.14.0 (MIT), same tarball as `webawesome-3.14.0.json`. Pass `--types tests/fixtures/webawesome`.
- `names.json` and `names/`: hand-written sample for awkward names. Pass `--types tests/fixtures/names`.
- `css.json`: hand-written sample for slots, CSS parts, custom properties and states.
- `sync-kit/` and `sync-helper/`: hand-written packages for `sofi sync`, `--used`, and `--bundle` integration tests.
- `chunked-package/`: hand-written package with `dist/` entrypoints and hashed chunk `.d.ts` re-exports.
- `cem/`, `client-ref/`, and `dts/`: hand-written manifests and `.d.ts` samples for declaration scoping, client refs, and recursive design-token types.

The generated code of these fixtures is compared with insta snapshots in `tests/snapshots/`; `cargo insta review` accepts a change.

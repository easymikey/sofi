# 0009: Serve vendored JavaScript through an import map

- Status: accepted
- Date: 2026-11-12

## Context

Generated Rust writes `<script type="module">import "@shoelace-style/shoelace/dist/components/button/button.js";</script>` for the tags a page uses. The browser must turn that bare specifier, and the bare imports inside the library's own files, into URLs. The JavaScript comes from the cache (0007), not from a bundler step.

## Options

- Import map: sofi copies each package to `static/vendor/<name>@<version>/`, and the generated module exposes `IMPORT_MAP` and an `importmap()` tag that maps every package to `/vendor/...`; the files stay untouched.
- Rewrite: while vendoring, rewrite every bare import in the copied files to a relative path and give files hashed names; no import map and no package names in the browser, but each file is transformed with a parser.
- Bundle: one file per page or library; a bundler in sofi and a build step the user never asked for.

## Decision

The import map is the only mode today. It needs no transformation of the library's files, so what the browser loads is what the registry published, and the integrity hash in `[pins]` describes it. The default directory is `static/vendor` with URL prefix `/vendor`; `ImportBase` lets the generated map point at another prefix; there is no CDN mode, so the page never loads code the project did not pin.

## Consequences

The page carries an import map, so every page that uses the elements includes `importmap()` before the module scripts. Import maps cannot serve two versions of one package, which 0007 rules out anyway. The rewrite mode is deferred: when it comes, it is `[assets] mode = "rewrite"` and swc, already a dependency, does the rewriting. Bundling is out of scope.

# 0006: Resolve `.d.ts` specifiers in sofi, not with `oxc_resolver`

- Status: accepted
- Date: 2026-11-12

## Context

Named types come from `.d.ts` files that import each other by relative path, by the library's own package name and by bare specifiers into other packages. `oxc_resolver` implemented Node's algorithm and found those files under `node_modules`. Two things changed at once: the minimum Rust went to 1.88 (0005), which `oxc_resolver` 11.24 no longer builds on, and sofi stopped reading `node_modules` at all (0007): a library's packages live in sofi's cache, laid out by name and version.

## Options

- Pin `oxc_resolver` to 11.23.0, the last release on 1.88: no API change, but Node's walk up the directory tree finds nothing in a cache that has no `node_modules`, so a cache-aware layer would wrap it anyway.
- Deno's `node_resolver`: builds on 1.88, but takes four generic collaborators and works in URLs; 80 to 120 lines of glue for a crate whose only consumer is the Deno CLI.
- A resolver in sofi: relative files, the library's own name through its `exports` map, and the packages its `package-lock.json` names, read from the cache.

## Decision

sofi resolves specifiers itself. Node's algorithm answers a question sofi no longer asks: which copy of a package sits nearest in the directory tree. With one version per package in a cache keyed by name and version, resolution is a lookup in the library's lock plus the `exports` map of the target package, and the `.js` to `.d.ts` mapping was already sofi's job.

## Consequences

The resolver covers the cases the fixtures exercise and no more: no `tsconfig` paths, no `typesVersions`, no `node_modules` fallback. A library that imports a package its lock does not name fails with a diagnostic instead of finding a stray copy on disk. `oxc_resolver` and its tree left the build graph.

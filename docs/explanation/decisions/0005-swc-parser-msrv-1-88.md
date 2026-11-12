# 0005: Parse TypeScript with swc and keep the minimum Rust at 1.88

- Status: accepted
- Date: 2026-11-12

## Context

sofi reads `.d.ts` files and the type texts of a manifest through a TypeScript parser. The parser in use, `oxc_parser` 0.157, declared `rust-version = "1.97"`; oxc raises its minimum Rust to the current stable almost every month. A build.rs dependency inherits that floor, so every sofi user would have had to track oxc's toolchain. The target was a floor of 1.88 with maintained dependencies that still build there.

## Options

- Pin `oxc_parser` to 0.96.0, the newest version built on 1.88: the smallest code change (10 to 30 lines), but a frozen snapshot of a 0.x crate; every later fix needs a higher Rust.
- `swc_ecma_parser` 47 with `swc_ecma_ast` 30 and `swc_common` 27: current releases build on 1.88, no declared `rust-version`; about 250 lines of AST walk to rewrite, 8 more crates, a slower clean build.
- `deno_ast`: the same swc AST with a convenience layer, 25 more crates and swc pinned a year behind.
- `biome_js_parser`: builds on 1.88 but is a lossless CST with a different error shape; a full rewrite, and its crates are declared internal.
- `tree-sitter` with the TypeScript grammar: the lightest tree, but it produced error nodes in 3 of 7 real `.d.ts` files, so sofi would read partial classes.

## Decision

The AST walk moved to swc, and the workspace declares `rust-version = "1.88"`, checked by `just msrv`. swc wins because it is the only parser that is current, correct on every fixture and builds on 1.88 without a pin. On the fixtures it rejects 10 type texts that oxc accepted: JSDoc-style `function` used as a type, which TypeScript itself rejects; those texts already rendered as unknown before.

## Consequences

The dependency build gains about 8 crates and 15 seconds of clean debug build. swc publishes a major of each crate about twice a month, mostly lockstep bumps, so the pinned versions fall behind unless updated. Node spans are global `BytePos` values relative to a `SourceMap`; sofi creates a fresh `SourceMap` per parse so that text slicing stays simple. Raising the floor above 1.88 is a decision to record, not a side effect of a dependency bump.

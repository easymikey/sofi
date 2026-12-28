# JS graphs and CSS vocabulary

Standalone benchmark for the public `reachable_package_files`, `bundle_esm`, and `bundle_source` APIs.
The `css` scenario also measures Rust code generation with `pretty`, not just CSS parsing.
Inputs and the registry are loaded before timing. `trace` and `bundle` reopen JS files,
but do not scan for tags or write outputs. Measure CLI wall time separately.

From the repository root with a warm Cargo cache and a Unix shell:

```sh
export CARGO_NET_OFFLINE=true
OUT=$(mktemp -d)
cargo build --release --locked --manifest-path benchmarks/Cargo.toml --bin sofi-assets-probe --target-dir "$OUT/time"
# Optional: Divan already pinned in benchmarks/Cargo.lock.
cargo build --release --locked --manifest-path benchmarks/Cargo.toml --bin sofi-assets-probe --features allocations --target-dir "$OUT/count"
```

For A/B runs, create separate `--target-dir` directories. In the scenario working directory, create three files (one value per line):

- `roots`: package directories containing `package.json`, including transitive dependencies, relative to `ASSET_ROOT`;
- `entries`: import specifiers, such as `@shoelace-style/shoelace/dist/components/button/button.js`;
- `styles`: CSS files relative to `ASSET_ROOT` in load order.

```sh
export ASSET_ROOT="$PWD/packages"
# Zero repeats prints the output for byte-for-byte verification.
"$OUT/time/release/sofi-assets-probe" trace 0 > "$OUT/files"
"$OUT/time/release/sofi-assets-probe" bundle 0 > "$OUT/bundle.js"
"$OUT/time/release/sofi-assets-probe" css 0 > "$OUT/bindings.rs"
# One warmup, then the specified repeat count. Output is ns per call.
"$OUT/time/release/sofi-assets-probe" trace 3
"$OUT/time/release/sofi-assets-probe" bundle 1
"$OUT/time/release/sofi-assets-probe" css 2
"$OUT/count/release/sofi-assets-probe" --bench --sample-count 3 --sample-size 1
```

Before comparing results, verify that all expected files appear in `files` and outputs are non-empty.
Do not mix allocation-profiled runs with normal timings. Alternate A/B and B/A runs
following the [protocol](../../docs/performance.md).

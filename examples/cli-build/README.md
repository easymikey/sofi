# Building through Cargo without the embedded generator

Build the CLI from the same repository checkout as the `sofi` library. From the repository root, run:

```sh
cargo build --locked -p sofi-cli
export SOFI_BIN="${CARGO_TARGET_DIR:-$PWD/target}/debug/sofi"
cd examples/cli-build
cargo run --offline --locked
cargo tree --offline --locked --edges normal,build
```

The program prints the head markup and a Maud button. The local package in `tests/fixtures/sync-kit` needs no npm access. The build script delegates generation to the CLI, keeping the bundler out of the application dependency graph.

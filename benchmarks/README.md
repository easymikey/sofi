# Sofi microbenchmarks

Run commands from the repository root. `benchmarks` is a separate workspace with its own `Cargo.lock`. The `just` recipes use `cargo bench --locked` and the optimized `bench` profile.

| Command | What it measures |
| --- | --- |
| `just bench` | Wall time of both suites without allocation profiling. |
| `just bench-memory` | Allocation count and bytes in `mentions` only (`allocations` feature). This is not process RSS. Do not compare profiled timings against normal runs. |
| `just bench-baseline` | Saves or **overwrites** the `before` baseline for `generation`. |
| `just bench-compare` | Compares `generation` against `before` without replacing the baseline. Fails if no baseline exists. |

- `mentions` (Divan): scans tags via `UsedMentions::scan` over HTML or Rust/Maud inputs. Sources are built in memory before timing.
- `generation` (Criterion): generates typed Maud and formats Rust via `included()` for a prepared 64-component module. This measures total time, not the cost of formatting alone.

Both suites verify their outputs before measuring. They do not measure application compilation or CLI execution.

## Setup and verification

If your local cache is empty and network access is available, run `cargo fetch --locked --manifest-path benchmarks/Cargo.toml` first. To fetch only for the host platform, pass `--target "$(rustc -vV | sed -n 's/^host: //p')"`. Do not regenerate the lockfile on every run.

```sh
export CARGO_NET_OFFLINE=true
export CARGO_TARGET_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/sofi-benchmarks/target"
cargo fmt --manifest-path benchmarks/Cargo.toml --all -- --check
cargo bench --locked --manifest-path benchmarks/Cargo.toml --no-run
cargo bench --locked --manifest-path benchmarks/Cargo.toml --features allocations --bench mentions --no-run
just bench
just bench-memory
```

## Comparing generation

By default, `just` places `target` and `criterion` under `${XDG_CACHE_HOME:-$HOME/.cache}/sofi-benchmarks`. Pick a fresh external directory for each series. Separate builds via `CARGO_TARGET_DIR`, while keeping one absolute `CRITERION_HOME` for A and B:

```sh
series=$(mktemp -d "${TMPDIR:-/tmp}/sofi-bench.XXXXXX")
export CRITERION_HOME="$series/criterion"
CARGO_TARGET_DIR="$series/A" just bench-baseline > "$series/A.log" 2>&1
# After switching to version B, in the same shell:
CARGO_TARGET_DIR="$series/B" just bench-compare > "$series/B.log" 2>&1
```

Keep the series directory until the next comparison: Criterion updates current results in place. For Divan, save each version's output separately. Repeat series in both orders as described in the [comparison protocol](../docs/performance.md).

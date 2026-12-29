//! Standalone resolver workload, using the core workspace's locked dependencies.
//! From the repository root, with an absolute `$CARGO_TARGET_DIR`:
//! ```text
//! cargo build --offline --locked --release --all-features -p sofi-core --lib
//! dir=$CARGO_TARGET_DIR/release
//! set -- -L "dependency=$dir/deps"
//! for d in "$dir"/build/*/*/out; do set -- "$@" -L "dependency=$d"; done
//! rustc --edition 2024 -O benchmarks/resolve.rs "$@" \
//!   --extern sofi_core=$dir/libsofi_core.rlib -o $dir/resolve
//! $dir/resolve fan 1024 10
//! $dir/resolve chain 32 2
//! ```
//! `shape size [iterations]`: omit iterations for a single checked trace. With
//! iterations, validate and warm up once before timing. Parsing, graph setup and
//! trace formatting are outside the timer.

use std::{hint::black_box, ops::ControlFlow, time::Instant};

use sofi_core::{
    diagnostics::Diagnostic,
    package_name::PackageName,
    pin::Pins,
    resolve::{
        Error, Packuments, PreferredVersions, Requester, Requirement, Requirements, resolve_wave,
    },
};

const DIST: &str = r#""dist":{"tarball":"https://r/x.tgz","integrity":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}"#;

fn document(versions: &[(u32, String)]) -> String {
    let rows = versions
        .iter()
        .map(|(major, deps)| format!(r#""{major}.0.0":{{{DIST},"dependencies":{{{deps}}}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    format!(r#"{{"versions":{{{rows}}}}}"#)
}

fn package(i: usize) -> PackageName {
    format!("p{i:05}").parse().unwrap()
}

fn root(name: PackageName) -> (PackageName, Requirement) {
    (name, Requirement { range: "*".parse().unwrap(), by: Requester::Project })
}

// p packages sort before the shared runtime. Thus the fan-in target stays
// pending until the end. In deep, every rejected v2 leaves a longer diagnostic
// while v1 introduces both the next choice and a compatible requirement.
fn node(shape: &str, i: usize, n: usize) -> String {
    let next = (i + 1 < n).then(|| format!(r#""{}":"^1 || ^2""#, package(i + 1)));
    let compatible = r#""runtime":"^1""#.to_owned();
    let rejected = r#""runtime":"^2""#.to_owned();
    match shape {
        "chain" => document(&[(1, next.unwrap_or_default())]),
        "wipeout" if next.is_none() => document(&[(1, rejected)]),
        "fan" | "wipeout" => document(&[(1, compatible)]),
        "deep" => match next {
            Some(dep) => document(&[(2, rejected), (1, format!("{dep},{compatible}"))]),
            None => document(&[(2, rejected)]),
        },
        _ => panic!("expected chain, fan, wipeout or deep"),
    }
}

fn wave(shape: &str, n: usize, iterations: Option<usize>) {
    let fan = matches!(shape, "fan" | "wipeout");
    let roots: Requirements = (0..if fan { n } else { 1 }).map(|i| root(package(i))).collect();
    let initial = if shape == "chain" {
        Packuments::default()
    } else {
        let runtime = document(&[(1, String::new())]);
        Packuments::default().with("runtime".parse().unwrap(), runtime.parse().unwrap())
    };
    let packages =
        (0..n).fold(initial, |known, i| known.with(package(i), node(shape, i, n).parse().unwrap()));
    let preferred = PreferredVersions::new();
    let run = || resolve_wave(&roots, &preferred, &packages);
    match run() {
        ControlFlow::Break(Ok(resolution)) => {
            assert!(matches!(shape, "chain" | "fan"));
            let pins = Pins::from(&resolution);
            assert_eq!(pins.iter().count(), n + usize::from(fan));
            for (name, pin) in pins {
                assert_eq!(pin.version.to_string(), "1.0.0");
                if iterations.is_none() {
                    println!("{name} {} {}", pin.version, pin.integrity);
                }
            }
        }
        ControlFlow::Break(Err(error)) => {
            assert!(matches!(shape, "wipeout" | "deep"));
            let Error::Conflict { name, requirements } = &error else { panic!("{error:?}") };
            assert_eq!(name.as_str(), "runtime");
            assert_eq!(requirements.len(), n);
            assert_eq!(error.code(), Some("SOFI0400"));
            if iterations.is_none() {
                println!("{error:?} {error}");
            }
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    if let Some(count) = iterations {
        timed(count, || drop(black_box(run())));
    }
}

fn timed(count: usize, run: impl Fn()) {
    let start = Instant::now();
    for _ in 0..count {
        run();
    }
    println!("{}", start.elapsed().as_nanos());
}

fn main() {
    let mut args = std::env::args().skip(1);
    let shape = args.next().expect("shape");
    let size: usize = args.next().expect("size").parse().unwrap();
    let iterations = args.next().map(|s| s.parse().unwrap());
    assert!(args.next().is_none() && size > 0 && iterations != Some(0));
    wave(&shape, size, iterations);
}

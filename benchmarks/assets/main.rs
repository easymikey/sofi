//! Release probes for the public Sofi graph and CSS generation interfaces.
#![forbid(unsafe_code)]

use std::{collections::BTreeMap, fs, hint::black_box, path::PathBuf};

use sofi::build::bundle::{PackageRegistry, bundle_esm, reachable_package_files};
use sofi_codegen::{Head, HeadMarkup, OutputMode, engine::bundle_source};

#[cfg(feature = "allocations")]
#[global_allocator]
static ALLOC: divan::AllocProfiler = divan::AllocProfiler::system();

struct Inputs {
    registry: PackageRegistry,
    entries: Vec<String>,
    styles: Vec<String>,
}

fn inputs() -> Inputs {
    let cache = PathBuf::from(std::env::var_os("ASSET_ROOT").expect("set ASSET_ROOT"));
    let files = |name| fs::read_to_string(name).expect("read input list");
    let paths = |name| files(name).lines().map(|line| cache.join(line)).collect::<Vec<_>>();
    let registry = PackageRegistry::new(&[], &paths("roots")).expect("registered package roots");
    let entries = files("entries").lines().map(str::to_owned).collect();
    let styles =
        paths("styles").iter().map(|path| fs::read_to_string(path).expect("read CSS")).collect();
    Inputs { registry, entries, styles }
}

fn css(styles: &[String]) -> String {
    let head = Head {
        mode: OutputMode::Plain,
        markup: HeadMarkup::Text,
        prefix: "/ui",
        styles: &[],
        tags: &[],
    };
    bundle_source(&BTreeMap::new(), styles, head, (&[], "bundle.js"))
        .expect("generate CSS vocabulary")
}

#[cfg(feature = "allocations")]
fn main() {
    divan::main();
}

#[cfg(feature = "allocations")]
#[divan::bench(args = ["trace", "bundle", "css"])]
fn assets(bencher: divan::Bencher, name: &str) {
    let Inputs { registry, entries, styles } = inputs();
    match name {
        "trace" => {
            bencher.bench(|| black_box(reachable_package_files(&registry, &entries).unwrap()))
        }
        "bundle" => bencher.bench(|| black_box(bundle_esm(&registry, &entries).unwrap())),
        "css" => bencher.bench(|| black_box(css(&styles))),
        _ => unreachable!(),
    }
}

#[cfg(not(feature = "allocations"))]
fn run<T>(mut f: impl FnMut() -> T, render: impl FnOnce(T) -> String) {
    let warmup = f();
    let mut args = std::env::args().skip(2);
    let repeats: u32 = args.next().expect("repeat count").parse().unwrap();
    if repeats == 0 {
        print!("{}", render(warmup));
        return;
    }
    drop(warmup);
    let start = std::time::Instant::now();
    for _ in 0..repeats {
        drop(black_box(f()));
    }
    println!("{}", start.elapsed().as_nanos() / u128::from(repeats));
}

#[cfg(not(feature = "allocations"))]
fn main() {
    let Inputs { registry, entries, styles } = inputs();
    match std::env::args().nth(1).as_deref() {
        Some("trace") => run(
            || reachable_package_files(&registry, &entries).unwrap(),
            |files| {
                let root = PathBuf::from(std::env::var_os("ASSET_ROOT").unwrap());
                files
                    .into_iter()
                    .flat_map(|(package, paths)| {
                        // Joining these paths hides which nested package owns the vendor URL.
                        let owner = package.strip_prefix(&root).unwrap().to_path_buf();
                        paths.into_iter().map(move |path| format!("{owner:?}\t{path:?}\n"))
                    })
                    .collect()
            },
        ),
        Some("bundle") => run(|| bundle_esm(&registry, &entries).unwrap(), |output| output.code),
        Some("css") => run(|| css(&styles), |code| code),
        _ => panic!("expected trace, bundle or css; then repeats (0 dumps the result)"),
    }
}

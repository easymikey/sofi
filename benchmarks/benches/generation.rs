//! Measures typed Maud emission and in-memory pretty printing for one complete module.

use std::hint::black_box;

use criterion::{Criterion, SamplingMode, Throughput};
use sofi_codegen::{
    TypedMaud,
    engine::PreparedModule,
    ir::{Element, Module, ModulePath, Slot},
};

const COMPONENTS: u64 = 64;

fn card(index: u64) -> Element {
    let tag = format!("bench-card-{index}");
    let module = Module::Path(ModulePath::new(&format!("./{tag}.js")));
    Element {
        slots: vec![
            Slot::Default,
            Slot::Named { name: "header".parse().expect("valid slot name"), description: None },
            Slot::Named { name: "footer".parse().expect("valid slot name"), description: None },
        ],
        ..Element::new(tag.parse().expect("valid component tag"), module)
    }
}

fn validate(input: &PreparedModule<'_>) {
    let output = input.emit(&TypedMaud).expect("typed Maud generation failed");
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert!(output.files.is_empty(), "expected a single module");
    let file = syn::parse_file(&output.root.included()).expect("generated invalid Rust");
    for index in 0..COMPONENTS {
        let name = format!("BenchCard{index}");
        let builders = file.items.iter().filter(
            |item| matches!(item, syn::Item::Struct(builder) if builder.ident == name.as_str()),
        );
        assert_eq!(builders.count(), 1, "expected one builder for {name}");
    }
}

fn main() {
    let mut criterion = Criterion::default().sample_size(10).configure_from_args();
    let elements: Vec<_> = (0..COMPONENTS).map(card).collect();
    let input = PreparedModule::new("bench.json", &elements);
    validate(&input);

    let mut group = criterion.benchmark_group("generation");
    group.sampling_mode(SamplingMode::Flat);
    group.throughput(Throughput::Elements(COMPONENTS));
    group.bench_function("typed_maud/emit_included_pretty/64", |bencher| {
        bencher.iter(|| {
            let output = black_box(&input).emit(&TypedMaud).expect("typed Maud generation failed");
            output.root.included()
        });
    });
    group.finish();
    criterion.final_summary();
}

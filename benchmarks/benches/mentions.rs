//! In-memory custom element discovery in HTML and Rust Maud sources.

use std::hint::black_box;

use divan::Bencher;
use sofi::used::{SourceFile, SourceKind, UsedMentions};

#[cfg(feature = "allocations")]
#[global_allocator]
static ALLOC: divan::AllocProfiler = divan::AllocProfiler::system();

fn main() {
    divan::main();
}

#[divan::bench(args = [1, 16, 128])]
fn html(bencher: Bencher, count: usize) {
    scan(bencher, SourceKind::Html, count);
}

#[divan::bench(args = [1, 16, 128])]
fn rust_maud(bencher: Bencher, count: usize) {
    scan(bencher, SourceKind::Rust, count);
}

fn scan(bencher: Bencher, kind: SourceKind, count: usize) {
    let files: Vec<_> = (0..count).map(|id| source(kind, id)).collect();
    let expected = ["sl-card".to_owned(), "sl-button".to_owned()]
        .into_iter()
        .chain((0..count).map(|id| format!("ui-report{id}")))
        .collect();
    assert_eq!(UsedMentions::scan(&files).tags(), &expected);

    bencher.bench(|| black_box(UsedMentions::scan(black_box(files.as_slice()))));
}

fn source(kind: SourceKind, id: usize) -> SourceFile {
    let text = match kind {
        SourceKind::Html => format!(
            r#"<section data-report="{id}">
    <sl-card>
        <h2>Report {id}</h2>
        <ui-report{id}></ui-report{id}>
        <sl-button variant="primary">Download</sl-button>
    </sl-card>
</section>"#
        ),
        SourceKind::Rust => format!(
            r#"fn report_{id}(title: &str) -> maud::Markup {{
    maud::html! {{
        section data-report="{id}" {{
            sl-card {{
                h2 {{ (title) }}
                ui-report{id} {{}}
                sl-button variant="primary" {{ "Download" }}
            }}
        }}
    }}
}}"#
        ),
    };
    SourceFile { kind, text }
}

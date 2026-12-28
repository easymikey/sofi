#![doc = include_str!("../README.md")]

use axum::{
    Router, body::Bytes, extract::Query, http::header, response::IntoResponse, routing::get,
};
use maud::DOCTYPE;
use serde::Deserialize;
use ui::{
    FileBadgeFormat as Format,
    prelude::{Markup, html},
};

mod ui {
    #![allow(
        dead_code,
        unreachable_pub,
        clippy::excessive_nesting,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        reason = "Sofi generates a full element API"
    )]
    sofi::include_ui!(crate::ui, "/elements.rs", htmx);
}

struct Document {
    title: &'static str,
    collection: &'static str,
    format: Format,
}

static DOCUMENTS: &[Document] = &[
    Document { title: "Coastal bird guide", collection: "Wildlife", format: Format::Pdf },
    Document { title: "Spring bird counts", collection: "Wildlife", format: Format::Csv },
    Document { title: "Wetland field notes", collection: "Wildlife", format: Format::Txt },
    Document { title: "Coastal trail map", collection: "Trails", format: Format::Pdf },
    Document { title: "Trail survey notes", collection: "Trails", format: Format::Txt },
    Document { title: "Monthly rainfall", collection: "Weather", format: Format::Csv },
];

fn search(query: &str) -> Vec<&'static Document> {
    let term = query.trim().to_ascii_lowercase();
    DOCUMENTS
        .iter()
        .filter(|doc| {
            [doc.title, doc.collection, doc.format.as_str()]
                .iter()
                .any(|field| field.to_ascii_lowercase().contains(&term))
        })
        .collect()
}

#[expect(clippy::disallowed_methods, reason = "Maud generates String::push_str")]
mod kit {
    use crate::{
        Document,
        ui::prelude::{Markup, Props, component, html},
    };

    #[derive(Props, Clone, Copy)]
    pub(crate) struct DocumentTableProps<'a> {
        rows: &'a [&'a Document],
        title: &'a str,
        empty_message: &'a str,
    }

    #[component(props)]
    pub(crate) fn document_table(props: DocumentTableProps<'_>) -> Markup {
        let DocumentTableProps { rows, title, empty_message } = props;
        html! {
            @if rows.is_empty() {
                p { (empty_message) }
            } @else {
                table {
                    caption { (title) ": " (rows.len()) }
                    thead { tr { th { "Title" } th { "Collection" } th { "Format" } } }
                    tbody {
                        @for doc in rows {
                            tr {
                                th scope="row" { (doc.title) }
                                td { (doc.collection) }
                                td { file-badge format=(doc.format.clone()) { (doc.format.as_str()) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Search {
    q: String,
}

fn results(query: &str) -> Markup {
    let rows = search(query);
    let title = if query.trim().is_empty() { "All documents" } else { "Search results" };
    html! {
        kit-document-table rows=(&rows) title=(title)
            empty-message="No documents found. Try a different search.";
    }
}

#[expect(clippy::disallowed_methods, reason = "Maud generates String::push_str")]
async fn page(Query(search): Query<Search>) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Document search" }
                link rel="stylesheet" href="/style.css";
                script defer src="/htmx.min.js" {}
                script type="module" src="/file-badge.js" {}
            }
            body { main {
                h1 { "Document search" }
                form role="search" action="/" method="get" hx-get="/results"
                    hx-trigger="input delay:250ms, submit" hx-sync="this:replace" hx-target="#results" {
                    input type="search" name="q" value=(search.q) aria-label="Search documents"
                        placeholder="Title, collection or format";
                    button { "Search" }
                }
                div id="results" aria-live="polite" { (results(&search.q)) }
            } }
        }
    }
}

async fn fragment(Query(search): Query<Search>) -> Markup {
    results(&search.q)
}

fn javascript(source: impl Into<Bytes>) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript")], source.into())
}

fn stylesheet() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css")], include_str!("../ui/style.css"))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let htmx =
        Bytes::from(tokio::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/ui/htmx.min.js")).await?);
    let app = Router::new()
        .route("/", get(page))
        .route("/results", get(fragment))
        .route("/htmx.min.js", get(move || std::future::ready(javascript(htmx))))
        .route(
            "/file-badge.js",
            get(|| std::future::ready(javascript(include_str!("../ui/file-badge.js")))),
        )
        .route("/style.css", get(|| std::future::ready(stylesheet())));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    axum::serve(listener, app).await
}

#[cfg(test)]
#[expect(clippy::disallowed_macros, reason = "Assertions belong in tests")]
mod tests {
    use crate::{DOCUMENTS, search};

    #[test]
    fn whitespace_clears_the_filter() {
        assert_eq!(search("  ").len(), DOCUMENTS.len());
    }

    #[test]
    fn finds_partial_titles_collections_and_formats() {
        assert_eq!(search("  bIrD ").len(), 2);
        assert_eq!(search("wildlife").len(), 3);
        assert_eq!(search("CSV").len(), 2);
        assert!(search("longitude").is_empty());
    }
}

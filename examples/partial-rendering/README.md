# Tea for two: partial rendering with HTMX

How much jasmine tea do you need for five cups? Start with two and press **+**
three times. Only the recipe changes: **15 g loose tea · 1000 ml water**.

![Jasmine tea calculator showing five cups, 15 g of tea and 1000 ml of water](preview.png)

```sh
cd examples/partial-rendering
cargo run --locked
```

Open [localhost:3000](http://127.0.0.1:3000/). The page loads a pinned copy of
HTMX from jsDelivr. Try disabling JavaScript: the same buttons still work
through normal GET requests.

Already using Maud? [Add Sofi to one view](../../docs/guides/existing-maud.md).
In this example `page` uses `maud::html!` and only `view` uses Sofi.

## The Elm Architecture in one request

[The program](src/main.rs) keeps the transition independent of Axum and HTML.

```rust
fn update(model: &mut Model, msg: Msg) {
    model.cups = match msg {
        Msg::Less => model.cups.saturating_sub(1).max(1),
        Msg::More => (model.cups + 1).min(8),
    };
}
```

1. **Model** holds the cup count. Water and tea quantities are derived from it.
2. **Msg** comes from the clicked submit button. The hidden `cups` field carries
   the previous count. `GET /?cups=2&msg=more` means “start at two, add one”.
3. **Update** applies that message once. A reload of the same URL still yields
   three cups. No server session or shared mutable state is needed.
4. **View** renders the form, including its new hidden value. Axum returns that
   form alone for HTMX or wraps it in a document for a normal visit.

The calculator has no external effects, so `update` needs no command queue.
For a database-backed screen, return a typed command from `update`, run it in
the handler and pass its result back as a message. Recheck access on the
server: form fields are user input.

See [Partial rendering](guide.md) for the HTTP
contract and examples of swaps outside the main target.

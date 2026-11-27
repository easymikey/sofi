# Server render

The `Display` and `maud::Render` output writes attributes only: an element's HTML is its tag, its attributes and its slotted children. JS properties without an attribute and event listeners exist only in the browser, so the server render cannot set or attach them; the leptos and Dioxus components set read-write properties and attach `on_<event>` handlers on the client.

A Leptos or Dioxus server can render a generated component's host, HTML attributes and slotted children. Hydration reuses those nodes. With Shoelace, loading the component module upgrades the host and creates its shadow controls. Hydrating the Rust app attaches the generated event listeners and applies JavaScript properties. An event fired before the app hydrates does not invoke its callback.

To hide an unstyled Shoelace button while its definition loads, place a scoped rule in the document head. The browser removes the rule's effect as soon as it registers the element.

```css
sl-button:not(:defined) { visibility: hidden; }
```

This rule also hides the button if its module fails to load. Apply it only where hiding the fallback content is acceptable.

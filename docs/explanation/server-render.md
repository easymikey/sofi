# Server render

The `Display` and `maud::Render` output writes attributes only: an element's HTML is its tag, its attributes and its slotted children. JS properties without an attribute and event listeners exist only in the browser, so the server render cannot set or attach them; the leptos and Dioxus components set read-write properties and attach `on_<event>` handlers on the client.

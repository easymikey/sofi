# generated-components Specification

## Purpose
The leptos and dioxus backends generate a `pub mod components` with one `#[component]` per element, wrapping the custom element for client-side rendering. Their element structs keep rendering and metadata but have no `new()` and no setters.

## Requirements

### Requirement: Backend profile
`Leptos` SHALL have `NAME = "leptos"`, `Interop::ClientReaders`, `Scripts::Omitted`, `Setters::Omitted`, `RESERVED_SUFFIXES = ["Props"]`. `Dioxus` SHALL have `NAME = "dioxus"`, `Scripts::Omitted`, `Setters::Omitted`, and reserve the field name `key`. The file header SHALL name the crates the output needs.

#### Scenario: Backend names itself
- **WHEN** a module is generated
- **THEN** the header names the backend and needed crates (crates/sofi-leptos/tests/leptos_backend.rs `code_names_itself_leptos`; crates/sofi-dioxus/tests/dioxus_backend.rs `code_names_itself_dioxus`)

### Requirement: Component per element
The module SHALL hold `pub mod components` with `use super::*` and one `#[component] pub fn <StructName>` per kept element whose tag is a valid markup tag. A tag that is no valid markup tag SHALL get no component (`Diagnostic::Unsupported` with `Unsupported::Tag`).

#### Scenario: Components module
- **WHEN** the button fixture is generated
- **THEN** `components::SlButton` exists (crates/sofi-leptos/tests/leptos_backend.rs `components`; crates/sofi-dioxus/tests/dioxus_backend.rs `components`; checked-in crates/sofi-leptos/tests/generated/button.rs, crates/sofi-dioxus/tests/generated/button.rs)

#### Scenario: Tags that splice code
- **WHEN** a manifest tag contains `{include_str!(..)}`
- **THEN** it is `InvalidTag` and no component is written (crates/sofi-leptos/tests/leptos_backend.rs, crates/sofi-dioxus/tests/dioxus_backend.rs `tags_that_splice_code_are_invalid_and_get_no_component`)

### Requirement: Leptos props
Each attribute and property SHALL be `#[prop(optional, into)] x: Option<leptos::prelude::Signal<T>>`; a boolean SHALL render as an empty attribute when true. The default slot SHALL be `children: Option<Children>`; each named slot SHALL be `Option<ViewFn>` rendered in `<span slot="name" style="display:contents">`. JS-only property types SHALL use `LocalStorage` signals.

#### Scenario: Shape
- **WHEN** the button fixture is generated for leptos
- **THEN** `label: Option<Signal<String>>`, `children: Option<Children>` and `prefix: Option<ViewFn>` exist (crates/sofi-leptos/tests/generated/button.rs)

### Requirement: Dioxus props
Each attribute SHALL be an `Option<T>` prop and the default slot `children: Element` and each named slot an `Option<Element>` prop rendered into `<span slot="name" style="display:contents">` after `children`; booleans SHALL render as an empty attribute when `Some(true)`. Events SHALL be `on_<event>` props attached on mount, and read-write properties SHALL be set on mount and again only when the value changed.

#### Scenario: Properties set only when changed
- **WHEN** a property prop is unchanged between renders
- **THEN** it is not set again (crates/sofi-dioxus/tests/dioxus_backend.rs `properties_are_set_only_when_changed`)

#### Scenario: Named slot prop
- **WHEN** the button fixture is generated for dioxus
- **THEN** `prefix: Option<Element>` exists and `SlButton { prefix: rsx! { "icon" }, "Go" }` compiles (crates/generated-dioxus/src/lib.rs `named_slot_example`)

#### Scenario: Slot named like a property
- **WHEN** a property has the same name as a slot
- **THEN** the slot field keeps its plain name (crates/sofi-dioxus/tests/dioxus_backend.rs `a_property_named_like_a_slot_does_not_rename_the_slot_field`)

### Requirement: Struct has no setters
Leptos and dioxus element structs SHALL have no `new()` and no setters; they remain `Display`-renderable and usable as slot content.

#### Scenario: No setters
- **WHEN** a module is generated for leptos or dioxus
- **THEN** there is no `pub fn new() -> Self` on the element struct (crates/sofi-leptos/tests/leptos_backend.rs, crates/sofi-dioxus/tests/dioxus_backend.rs `element_structs_have_no_setters`)

### Requirement: No name clashes
Generated types SHALL NOT clash with reserved names (`XProps` for leptos, `key` for dioxus).

#### Scenario: Reserved names
- **WHEN** an element is named so that a type would be `XProps`
- **THEN** names stay distinct (crates/sofi-leptos/tests/leptos_backend.rs, crates/sofi-dioxus/tests/dioxus_backend.rs `reserved_names_do_not_clash`)

### Requirement: Every layout works
Leptos and dioxus SHALL work with `Codegen::file`, `Codegen::modules` and `Codegen::features`; the split files SHALL keep the formatted `view!` / `rsx!` bodies of the one-file module.

#### Scenario: Modules keep bodies
- **WHEN** the shoelace manifest is placed with `Codegen::modules`
- **THEN** each component body equals the one-file body (crates/sofi-leptos/tests/leptos_backend.rs `modules_keep_formatted_view_bodies`; crates/sofi-dioxus/tests/dioxus_backend.rs `modules_layout_keeps_formatted_rsx_bodies`)

### Requirement: Raw values pass through
Enum and string values SHALL be passed to the custom element raw (the browser escapes them).

#### Scenario: Raw
- **WHEN** a value holds markup characters
- **THEN** the component passes it unmodified (crates/sofi-leptos/tests/leptos_backend.rs, crates/sofi-dioxus/tests/dioxus_backend.rs `passes_raw_values`)

# Sofi

Sofi resolves npm web-component packages and generates typed Rust bindings and browser asset maps from **Custom Elements Manifest** metadata. It separates pure package resolution, type projection, and **File Changes** planning from filesystem and network execution.

## Language

### Packages & Registries

**Package**:
A published npm library or local component directory containing JavaScript modules and package metadata.
_Avoid_: Library blob, module bundle

**Package Scope**:
The `@`-prefixed vendor qualifier of a scoped **Package** used to route registry lookups and authentication.
_Avoid_: Namespace, org

**Release**:
One published version of a **Package**. A usable registry record describes the release but does not prove that the downloaded archive matches its digest.
_Avoid_: Verified download

**Requirement**:
A package name and the range of versions accepted by the project or a dependent package.
_Avoid_: Ask, constraint string

**Preferred Version**:
A version tried first during resolution. It does not override an incompatible **Requirement**.
_Avoid_: Forced version, pin

**Resolution**:
A selection of one **Release** per package that satisfies the project's direct and transitive **Requirements**.
_Avoid_: Search frame, install plan

**Pin**:
An exact resolved version and tarball integrity digest recorded for a **Package** in project configuration or `sofi.lock`.
_Avoid_: Lock entry

**Packument**:
The registry metadata document describing every published release, distribution tag, and tarball digest of a **Package**.
_Avoid_: Registry metadata blob

**Export Subpath**:
A validated entry key (`"."` or `"./..."`) in a **Package** exports map through which consumers import modules.
_Avoid_: Import key

**Package Path**:
A validated relative file location inside a **Package** directory, guaranteed not to escape its root.
_Avoid_: Shipped target, relative target

**Browser Delivery**:
The strategy for loading **Package** JavaScript in the browser, either through a generated import map and script helpers or a standalone bundle.
_Avoid_: Loader mode, asset bundle

### Web Components & Codegen

**Custom Elements Manifest**:
The JSON schema describing each **Custom Element**, **Attribute**, **JavaScript Property**, event, and **Slot** in a component library.
_Avoid_: Schema file, metadata JSON

**Custom Element**:
A browser web component identified by a hyphenated tag name and projected into typed Rust builders or framework components.
_Avoid_: Widget, tag component

**Attribute**:
A declarative HTML attribute on a **Custom Element** represented as text, typed values, or presence flags in markup.
_Avoid_: Prop, HTML param

**JavaScript Property**:
A runtime field on a **Custom Element** DOM instance that cannot be configured purely through HTML **Attribute** markup.
_Avoid_: Field

**Attribute Reflection**:
The pairing of a **JavaScript Property** with its matching HTML **Attribute** so markup inputs stay authoritative without conflicting bindings.
_Avoid_: Field exposure, synced attribute

**Slot**:
A named or default content insertion point inside the shadow DOM template of a **Custom Element**.
_Avoid_: Child outlet, placeholder

**Backend**:
The generation target that determines how bindings render or interact with the browser: HTML, Maud, Leptos, or Dioxus.
_Avoid_: Port, frontend

**Prepared Module**:
The selected **Custom Elements**, resolved imports, and generation settings for one module. A **Backend** can emit it without reading the filesystem or contacting a registry.
_Avoid_: Raw manifest, job

**Name Reservation**:
Assigning a unique Rust name before emitting a declaration. Usage analysis and generation reserve builder names in the same order so that a collision never changes which element a reference selects.
_Avoid_: Renaming pass, name guess

**Fallback Variant**:
The variant of a generated enum that preserves an unrecognized literal value. Its name is `Other` unless a declared variant already uses that name.
_Avoid_: default value, unknown error

**Type Emitter**:
The part of generation that defines shared Rust types and their readers and writers. It uses the names left available after **Name Reservation**.
_Avoid_: JSON store, types bag

**Runtime Helper**:
Code emitted alongside bindings to perform a shared task in the consuming application. It belongs to the generated application, not the generator.
_Avoid_: Prelude shim

**Writer Helper**:
A **Runtime Helper** for encoding JSON strings, formatting numbers, or writing HTML. The global-attribute writer also requires the HTML escaping helper.
_Avoid_: Serializer, generic helper

**Component Support**:
Imports and **Runtime Helpers** required by specific Leptos or Dioxus components. When a module is split by feature, each support item follows the components that use it.
_Avoid_: Writer helper, backend utilities

**Local Component**:
A reusable piece of Maud markup defined by the application, not a **Custom Element** discovered in a manifest.
_Avoid_: Custom tag, browser component

**Component Prop**:
A typed input to a **Local Component**. The component decides how to render it; it does not automatically become an HTML **Attribute**.
_Avoid_: HTML attribute, JavaScript property

**Attribute Forwarding**:
Passing attributes such as `aria-label` or `hx-get` through a **Local Component** to its root element. The component must opt in and apply the collected attributes.
_Avoid_: Prop spreading, attribute reflection

**Component Builder**:
The value used to construct a **Local Component**. Its setters return a new builder; discarding that result does not render markup.
_Avoid_: DOM node, rendered component

### Project & File Reconciliation

**Placement**:
A declared mapping from one **Custom Elements Manifest** generation description and output layout to a relative path under an output root.
_Avoid_: Output job

**Placement Batch**:
The results of processing several **Placements** together, including their manifests, generated files, and errors. A failed placement remains part of the batch.
_Avoid_: File changes, job queue

**Managed Output**:
A file or directory declared by a **Placement**. A file owns only its path, even when named `mod.rs`. Only a directory placement permits cleanup of stale generated Rust files directly inside it.
_Avoid_: Owned scope, target root

**Foreign File**:
Any file inside a **Managed Output** directory lacking Sofi's generated banner, including non-UTF-8 files, which reconciliation always preserves.
_Avoid_: Untracked file, user file

**File Changes**:
The writes, copies, and removals a command plans without performing IO. Reconciliation also identifies paths to preserve.
_Avoid_: Effect plan, write batch

**Output Snapshot**:
The expected absence or content digest of a generated file at planning time. Reconciliation checks this expectation again before replacing or removing the file.
_Avoid_: Backup, lock

**Guarded Project File**:
A user-owned project file (`Cargo.toml`, `sofi.lock`, `sofi.toml`, `.npmrc`, or `build.rs`) edited under a cooperative Sofi lock. Sofi rechecks existing contents before replacement or creates a missing file without overwriting one that appeared meanwhile. The check and replacement are not an atomic compare-and-swap.
_Avoid_: CAS file, locked file

**Staged Write**:
Replacement content prepared in a temporary file before publication. Staging lets Sofi detect preparation errors before publishing changes; it does not make an entire batch atomic.
_Avoid_: Committed file, transaction

### Command Execution

**Plan**:
A pure, deterministic command state machine advancing through typed stages from already-fetched answers without performing IO.
_Avoid_: Runner, imperative workflow

**Vendor Request**:
A **Plan**'s instructions for selecting and copying or bundling browser modules. An empty list of generation jobs is final, not a request to reload configuration.
_Avoid_: Config lookup

**Requests**:
The deduplicated batch of missing reads, directory listings, registry queries, or generation tasks a **Plan** pauses to request from the shell.
_Avoid_: Wavefront, query batch

**Responses**:
Answers to **Requests**, including failures. A **Plan** uses these answers to resume without issuing the same requests again.
_Avoid_: HTTP responses, result batch

**Shell**:
The part of the CLI that answers **Requests** and applies **File Changes**. It owns filesystem and network access; the **Plan** does not.

**Presentation**:
The CLI output policy for JSON, plain text or an interactive terminal. Only the terminal shows progress and summaries of completed writes and removals.
_Avoid_: Command plan, terminal shell

**Report**:
The final pure summary of diagnostics, terminal output, exit status, and **File Changes** produced by a **Plan** for the shell to apply.
_Avoid_: Output summary, command result

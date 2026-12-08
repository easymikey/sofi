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

**Pin**:
An exact resolved version and tarball integrity digest recorded for a **Package** in project configuration.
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

**Runtime Helper**:
A generated support function or macro shared across **Custom Element** bindings and gated behind the elements that reference it.
_Avoid_: Component support, prelude shim

### Project & File Reconciliation

**Placement**:
A declared mapping from one **Custom Elements Manifest** generation description and output layout to a relative path under an output root.
_Avoid_: Output job

**Managed Output**:
The single generated file or module directory whose immediate Rust siblings fall under reconciliation ownership for a **Placement**.
_Avoid_: Owned scope, target root

**Foreign File**:
Any file inside a **Managed Output** directory lacking Sofi's generated banner, including non-UTF-8 files, which reconciliation always preserves.
_Avoid_: Untracked file, user file

**File Changes**:
The pure set of writes, removals, and preserved paths computed to align disk state with planned output without performing IO.
_Avoid_: Effect plan, write batch

**Guarded Project File**:
A user-owned project file (`sofi.toml`, `.npmrc`, or `build.rs`) committed via compare-and-swap against its initial snapshot to prevent overwriting concurrent edits.
_Avoid_: CAS file

### Command Execution

**Plan**:
A pure, deterministic command state machine advancing through typed stages from already-fetched answers without performing IO.
_Avoid_: Runner, imperative workflow

**Requests**:
The deduplicated batch of missing reads, directory listings, registry queries, or generation tasks a **Plan** pauses to request from the shell.
_Avoid_: Wavefront, query batch

**Report**:
The final pure summary of diagnostics, terminal output, exit status, and **File Changes** produced by a **Plan** for the shell to apply.
_Avoid_: Output summary, command result

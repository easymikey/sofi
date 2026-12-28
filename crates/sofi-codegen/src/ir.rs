//! Prepared element, module, style, and event records shared by all renderers.
//!
//! Callers resolve inheritance, type references, and validated [`TagName`], [`MarkupName`],
//! and [`CssCustomProperty`] inputs before rendering.

use core::{borrow::Borrow, fmt};

mod markup;
mod property;
mod value;

pub use markup::{Attribute, InvalidMarkupName, MarkupName, Slot, SlotKey};
pub use property::{Access, AttributeReflection, JsPropertyType, Property};
use sofi_types::element::TagName;
pub use value::{
    AttributeFormat, Field, HostKind, HostValue, JsonShape, Nullish, Presence, UnionMember,
    ValueKind, ValueType,
};

/// Describes one custom element after selection, inheritance, and renaming.
///
/// Rust names derive from [`Self::manifest_tag`], while [`Self::tag`] names the rendered HTML element.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::ir::{Element, Module, ModuleSpecifier};
/// # fn main() -> Result<(), sofi_types::element::InvalidTagName> {
/// let mut panel = Element::new("x-panel".parse()?, Module::Specifier(ModuleSpecifier::new("kit", "panel.js")));
/// panel.tag = "app-panel".parse()?;
/// assert_eq!(panel.manifest_tag.as_str(), "x-panel");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// The tag as written on the page.
    pub tag: TagName,
    /// The original tag, before any rename.
    pub manifest_tag: TagName,
    /// The short description.
    pub summary: Option<String>,
    /// The full description.
    pub description: Option<String>,
    /// The deprecation marker, when present.
    pub deprecated: Option<Deprecated>,
    /// Public instance methods.
    pub methods: Vec<Named>,
    /// Attributes, including those reflected by fields.
    pub attributes: Vec<Attribute>,
    /// Public fields with [`AttributeReflection::PropertyOnly`].
    pub properties: Vec<Property>,
    /// Public fields with [`AttributeReflection::ReflectedAttribute`].
    pub reflected_properties: Vec<Property>,
    /// Events the element fires.
    pub events: Vec<Event>,
    /// Slots available to page authors, including any implicit default slot.
    pub slots: Vec<Slot>,
    /// Reflection metadata and CSS names.
    pub style: Style,
    /// The module that registers this element.
    pub module: Module,
    /// Known tags rendered internally, in declaration order.
    pub dependency_tags: Vec<TagName>,
}

impl Element {
    /// Creates an unrenamed element without members or slots.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::element::InvalidTagName;
    /// # fn main() -> Result<(), InvalidTagName> {
    /// use sofi_codegen::ir::{Element, Module, ModulePath, Slot};
    /// let module = Module::Path(ModulePath::new("./card.js"));
    /// let card = Element { slots: vec![Slot::Default], ..Element::new("x-card".parse()?, module) };
    /// assert_eq!(card.tag, card.manifest_tag);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn new(tag: TagName, module: Module) -> Self {
        Self {
            manifest_tag: tag.clone(),
            tag,
            summary: None,
            description: None,
            deprecated: None,
            methods: Vec::new(),
            attributes: Vec::new(),
            properties: Vec::new(),
            reflected_properties: Vec::new(),
            events: Vec::new(),
            slots: Vec::new(),
            style: Style::default(),
            module,
            dependency_tags: Vec::new(),
        }
    }

    /// Visits property-only fields before reflected fields so existing getters
    /// have first choice of Rust names.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::ir::Element;
    /// fn getter_names(element: &Element) -> Vec<&str> {
    ///     element.js_fields().map(|field| field.name.as_str()).collect()
    /// }
    /// ```
    pub fn js_fields(&self) -> impl Iterator<Item = &Property> {
        self.properties.iter().chain(&self.reflected_properties)
    }

    /// Yields slot names and descriptions in input order, excluding the default slot.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::ir::Element;
    /// fn slot_docs<'a>(element: &'a Element, name: &str) -> Option<&'a str> {
    ///     element.named_slots().find(|(slot, _)| *slot == name)?.1
    /// }
    /// ```
    pub fn named_slots(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.slots.iter().filter_map(|slot| match slot {
            Slot::Named { name, description } => Some((name.as_str(), description.as_deref())),
            Slot::Default => None,
        })
    }
}

/// Preserves a deprecation flag or the author's migration advice.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::Deprecated;
/// let replacement = Deprecated::Note("Use open() instead.".to_owned());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deprecated {
    /// Marks an entry as deprecated when true.
    Flag(bool),
    /// Carries the original note, including an empty one.
    Note(String),
}

/// Retains a module path as supplied, before any package lookup.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::ModulePath;
/// let path = ModulePath::new("./components/button.js");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModulePath(String);

impl ModulePath {
    /// Stores the original text, including an empty path for an unnamed module.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::ModulePath;
    /// assert_eq!(ModulePath::new("").as_str(), "");
    /// ```
    #[must_use]
    pub fn new(path: &str) -> Self {
        Self(path.to_owned())
    }

    /// Borrows the path without normalizing its prefix or extension.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::ModulePath;
    /// assert_eq!(ModulePath::new("./button.ts").as_str(), "./button.ts");
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModulePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<str> for ModulePath {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for ModulePath {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<&str> for ModulePath {
    fn from(path: &str) -> Self {
        Self::new(path)
    }
}

impl From<String> for ModulePath {
    fn from(path: String) -> Self {
        Self(path)
    }
}

/// Represents a resolved package import, either a root or a subpath.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Module, ModuleSpecifier};
/// let button = Module::Specifier(ModuleSpecifier::new("@acme/ui", "button.js"));
/// assert_eq!(button.as_str(), "@acme/ui/button.js");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSpecifier(String);

impl ModuleSpecifier {
    /// Joins `package` and an already resolved `path` with one slash.
    ///
    /// Supply the subpath without a leading `./` or `/`. Use [`Self::root`]
    /// for the package's main export.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::ModuleSpecifier;
    /// let button = ModuleSpecifier::new("kit", "components/button.js");
    /// ```
    #[must_use]
    pub fn new(package: &str, path: &str) -> Self {
        Self(format!("{package}/{path}"))
    }

    /// Names a root export by the package alone, with no trailing slash.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{Module, ModuleSpecifier};
    /// let root = Module::Specifier(ModuleSpecifier::root("@acme/ui"));
    /// assert_eq!(root.as_str(), "@acme/ui");
    /// ```
    #[must_use]
    pub fn root(package: &str) -> Self {
        Self(package.to_owned())
    }

    /// Borrows the import specifier as a string slice.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::ModuleSpecifier;
    /// assert_eq!(ModuleSpecifier::root("@acme/ui").as_str(), "@acme/ui");
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModuleSpecifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<str> for ModuleSpecifier {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for ModuleSpecifier {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

/// Identifies the module that defines a tag.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Module, ModulePath};
/// let local = Module::Path(ModulePath::new("./card.js"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Module {
    /// A path supplied without package metadata.
    Path(ModulePath),
    /// The specifier a page imports.
    Specifier(ModuleSpecifier),
}

impl Module {
    /// Borrows the supplied path or import specifier verbatim.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{Module, ModulePath};
    /// let module = Module::Path(ModulePath::new("./card.js"));
    /// assert_eq!(module.as_str(), "./card.js");
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Path(ModulePath(text)) | Self::Specifier(ModuleSpecifier(text)) => text,
        }
    }
}

/// Groups names exposed for style helpers and reflection.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Named, Style};
/// let label = Named { name: "label".into(), description: "Text".into(), deprecated: None };
/// let style = Style { parts: vec![label], ..Style::default() };
/// ```
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Style {
    /// Declared slot metadata; `""` names the default slot.
    pub slots: Vec<Named>,
    /// CSS shadow parts.
    pub parts: Vec<Named>,
    /// CSS custom properties with names safe to write verbatim.
    pub css_custom_properties: Vec<CssCustomProperty>,
    /// Custom states.
    pub states: Vec<Named>,
}

/// Associates a method or style name with its documentation.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::Named;
/// let reset = Named {
///     name: "reset".into(), description: "Clear the field.".into(), deprecated: None,
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The original name.
    pub name: String,
    /// The first line of the description, empty when absent.
    pub description: String,
    /// The deprecation marker, when present.
    pub deprecated: Option<Deprecated>,
}

/// Describes a CSS custom property for a generated style setter.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::CssCustomProperty;
/// let gap = CssCustomProperty::new("--gap", "Spacing".into(), Some("<length>".into()), None);
/// assert!(gap.is_some());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CssCustomProperty {
    pub(crate) name: String,
    /// The first line of the description, empty when absent.
    pub description: String,
    /// The CSS syntax, such as `<length>`.
    pub syntax: Option<String>,
    /// The default value as CSS text.
    pub default: Option<String>,
}

impl CssCustomProperty {
    /// Returns the checked property name, including the `--` prefix.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::CssCustomProperty;
    /// let gap = CssCustomProperty::new("--gap", String::new(), None, None).unwrap();
    /// assert_eq!(gap.name(), "--gap");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Checks that `name` starts with `--` and has a nonempty suffix made of
    /// ASCII letters, digits, `-`, `_` or non-ASCII characters other than
    /// whitespace and controls. Returns `None` for all other names.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::CssCustomProperty;
    /// assert!(CssCustomProperty::new("--gap;", String::new(), None, None).is_none());
    /// ```
    #[must_use]
    pub fn new(
        name: &str,
        description: String,
        syntax: Option<String>,
        default: Option<String>,
    ) -> Option<Self> {
        let suffix = name.strip_prefix("--")?;
        let valid = !suffix.is_empty() && suffix.chars().all(css_ident_char);
        valid.then(|| Self { name: name.to_owned(), description, syntax, default })
    }
}

fn css_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(ch, '-' | '_')
        || (!ch.is_ascii() && !ch.is_whitespace() && !ch.is_control())
}

/// Describes an event fired by the element.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Detail, Event, JsonShape};
/// let change = Event {
///     name: "value-change".into(), text: "CustomEvent<number>".into(),
///     description: None, detail: Detail::Mapped(JsonShape::Number),
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The event name.
    pub name: String,
    /// The original TypeScript type, empty when absent.
    pub text: String,
    /// Documentation, including any deprecation note.
    pub description: Option<String>,
    /// What the event carries in `detail`.
    pub detail: Detail,
}

/// Distinguishes typed event payloads from JS-only and undeclared ones.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Detail, JsonShape};
/// let selection = Detail::Mapped(JsonShape::Array(Box::new(JsonShape::String)));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detail {
    /// A `CustomEvent<T>` whose `T` can be represented in Rust.
    Mapped(JsonShape),
    /// A DOM event or a `CustomEvent<T>` with an unsupported payload.
    JsOnly,
    /// No declared event type.
    None,
}

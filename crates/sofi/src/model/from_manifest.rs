//! Lowers a manifest to the element model: inheritance, slots, events,
//! dependencies.

use std::collections::btree_map::Entry;

use oxc_allocator::Allocator;
use oxc_ast::ast::{TSType, TSTypeName};
use sofi_codegen::ir::{
    Access, Attribute, AttributeReflection, CssCustomProperty, Deprecated, Detail, Element, Event,
    HostKind, HostValue, JsPropertyType, JsonShape, MarkupName, Module, ModulePath, Named, Nullish,
    Property, Slot, SlotKey, Style, ValueKind, ValueType,
};
use sofi_types::{
    codegen::Diagnostic,
    element::{InvalidTagName, TagName},
};

use crate::{
    manifest::{
        cem::{self, Manifest},
        declarations::{self, ArenaDeclarations},
    },
    model::{
        eval::{analyze_arms_in_arena, analyze_ast_in_arena},
        typescript::{
            TypeLookup, TypedAnalysis, UnmodelledPresence, parse_type_in_arena,
            parse_typed_analysis_in, type_arguments, union_members, unparen,
        },
        value_type::{has_host_member, split_host_arms, union_text},
    },
};

fn parse_markup_name(tag: &TagName, name: &str) -> Result<MarkupName, Diagnostic> {
    name.parse::<MarkupName>()
        .map_err(|_| Diagnostic::InvalidName { tag: tag.clone(), name: name.to_owned() })
}

/// The `Ok` values of `items`, and the diagnostics of the `Err` ones.
fn split<T>(items: impl Iterator<Item = Result<T, Diagnostic>>) -> (Vec<T>, Vec<Diagnostic>) {
    let (kept, rejected): (Vec<_>, Vec<_>) = items.partition(Result::is_ok);
    (kept.into_iter().flatten().collect(), rejected.into_iter().filter_map(Result::err).collect())
}

/// The first item of each key, in order.
fn first_by<T, K: Ord>(items: impl Iterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T> {
    items
        .scan(crate::Seen::default(), |seen, item| {
            Some(crate::record(seen, key(&item)).then_some(item))
        })
        .flatten()
        .collect()
}

/// The slots of `slots` whose names are markup names, or the default slot
/// when there are none, so `children` exists; with the diagnostics of the
/// others.
fn checked_slots(tag: &TagName, slots: Vec<&cem::Slot>) -> (Vec<Slot>, Vec<Diagnostic>) {
    if slots.is_empty() {
        return (vec![Slot::Default], Vec::new());
    }
    split(slots.into_iter().map(|item| slot(tag, item)))
}

/// The dependencies of `declaration` that are tags; the others become
/// diagnostics.
pub(in crate::model) fn parsed_dependencies(
    tag: &TagName,
    declaration: &cem::Declaration,
) -> (Vec<TagName>, Vec<Diagnostic>) {
    split(declaration.dependencies.iter().flatten().map(|entry| {
        entry.parse::<TagName>().map_err(|_| Diagnostic::InvalidDependency {
            tag: tag.clone(),
            dependency: entry.clone(),
        })
    }))
}

/// Elements by first declaration of each tag, with the diagnostics of the
/// rest. Attributes: own ones (from
/// `attributes`, then attribute-reflecting `members`), then inherited ones
/// from the superclass and mixins declared in the same manifest, parent-first;
/// the first attribute of each name wins. Later declarations of a tag are
/// diagnostics.
fn is_custom_element_definition(kind: &cem::ExportKind) -> bool {
    match kind {
        cem::ExportKind::CustomElementDefinition => true,
        cem::ExportKind::Js | cem::ExportKind::Other(_) => false,
    }
}

fn is_public(privacy: Option<cem::Privacy>) -> bool {
    match privacy {
        None | Some(cem::Privacy::Public) => true,
        Some(cem::Privacy::Protected | cem::Privacy::Private | cem::Privacy::Other) => false,
    }
}

#[cfg(test)]
pub(crate) fn elements(
    manifest: &Manifest,
    declarations: Option<&dyn declarations::DeclarationSource>,
) -> (Vec<Element>, Vec<Diagnostic>) {
    project(manifest, declarations, Projection::Bindings)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Projection {
    Bindings,
    #[default]
    Specifiers,
}

pub(crate) fn project(
    manifest: &Manifest,
    declarations: Option<&dyn declarations::DeclarationSource>,
    projection: Projection,
) -> (Vec<Element>, Vec<Diagnostic>) {
    let allocator = Allocator::default();
    let arena = declarations.map(|decls| decls.arena(&allocator));
    let local_packages = manifest.local_packages();
    let eval_env = EvalEnv {
        allocator: &allocator,
        arena: arena.as_ref(),
        local_packages: Some(&local_packages),
    };
    let index = DeclarationIndex::new(manifest, eval_env);
    let definitions: std::collections::BTreeMap<&str, &str> = manifest
        .modules
        .iter()
        .flat_map(|module| {
            module
                .exports
                .iter()
                .filter(|export| is_custom_element_definition(&export.kind))
                .map(|export| (export.name.as_str(), module.path.as_str()))
        })
        .collect();
    let tagged = manifest
        .modules
        .iter()
        .flat_map(|module| module.declarations.iter().map(move |d| (module.path.as_str(), d)))
        .filter(|(_, declaration)| declaration.custom_element)
        .filter_map(|(path, declaration)| {
            let text = declaration.tag_name.as_deref()?;
            let import = definitions.get(text).copied().unwrap_or(path);
            Some((path, import, declaration, text, text.parse::<TagName>()))
        });
    let registered = manifest
        .modules
        .iter()
        .flat_map(|module| module.exports.iter().map(move |export| (module, export)))
        .filter(|(_, export)| is_custom_element_definition(&export.kind))
        .filter_map(|(module, export)| Some((module, export, export.declaration.as_ref()?)))
        .filter(|(_, _, reference)| reference.package.is_none() && !reference.name.is_empty())
        .filter_map(|(module, export, reference)| {
            let &(path, declaration) = index.by_path.get(&(
                reference.module.as_deref().unwrap_or(&module.path),
                reference.name.as_str(),
            ))?;
            Some((path, module.path.as_str(), declaration, export.name.as_str()))
        })
        .filter(|(_, _, declaration, _)| {
            declaration.custom_element && declaration.tag_name.is_none()
        })
        .map(|(path, import, declaration, text)| {
            (path, import, declaration, text, text.parse::<TagName>())
        });
    let (elements, diagnostics): (Vec<_>, Vec<_>) = tagged
        .chain(registered)
        .scan(crate::Seen::default(), |seen_tags, candidate| {
            Some(candidate_element(&index, seen_tags, &candidate, projection))
        })
        .unzip();
    (elements.into_iter().flatten().collect(), diagnostics.into_iter().flatten().collect())
}

/// A custom element candidate: its class module path, runtime import path,
/// declaration, tag text and that text parsed.
type ElementCandidate<'m> =
    (&'m str, &'m str, &'m cem::Declaration, &'m str, Result<TagName, InvalidTagName>);

/// The element `candidate` declares, or the diagnostics why it declares none;
/// `seen_tags` records already-claimed tags in O(log N).
fn candidate_element(
    index: &DeclarationIndex<'_, '_, '_>,
    seen_tags: &mut crate::Seen<TagName>,
    &(path, import, declaration, text, ref parsed): &ElementCandidate<'_>,
    projection: Projection,
) -> (Option<Element>, Vec<Diagnostic>) {
    let Ok(tag) = parsed else {
        let invalid = Diagnostic::InvalidTag { tag: text.to_owned(), module: path.to_owned() };
        return (None, vec![invalid]);
    };
    if !crate::record(seen_tags, tag.clone()) {
        let duplicate = Diagnostic::DuplicateTag { tag: tag.clone(), module: path.to_owned() };
        return (None, vec![duplicate]);
    }
    let (dependency_tags, bad_dependencies) = parsed_dependencies(tag, declaration);
    if projection == Projection::Specifiers {
        // A named slot reserves `Sized` before builder names, even without metadata.
        let slots = declared_slots(&lineage(index, path, declaration));
        let (slots, _) = checked_slots(tag, slots);
        let module = Module::Path(ModulePath::new(import));
        let element = Element { dependency_tags, slots, ..Element::new(tag.clone(), module) };
        return (Some(element), bad_dependencies);
    }
    let members = members(index, path, declaration);
    let reflected_types: std::collections::BTreeMap<*const cem::TypeText, AnalyzedType<'_, '_>> =
        members
            .properties
            .iter()
            .filter(|(_, _, member)| member.attribute.is_some())
            .filter_map(|&(at, class, member)| {
                let ty = member.ty.as_ref()?;
                Some((std::ptr::from_ref(ty), analyze_type(index.eval_env, (at, class), ty)))
            })
            .collect();
    let (attributes, invalid) = split(members.attributes.into_iter().map(|declared| {
        let cached = declared.ty.and_then(|ty| reflected_types.get(&std::ptr::from_ref(ty)));
        attribute(tag, index.eval_env, &declared, cached)
    }));
    let (slots, bad_slots) = checked_slots(tag, members.slots);
    let properties = |exposure: AttributeReflection| {
        members
            .properties
            .iter()
            .filter(|(_, _, member)| matches_exposure(member, exposure))
            .map(|&entry| property(index.eval_env, entry, exposure, &reflected_types))
            .collect()
    };
    let element = Element {
        summary: declaration.summary.clone(),
        description: declaration.description.clone(),
        deprecated: declaration.deprecated.clone(),
        methods: members.methods,
        attributes,
        properties: properties(AttributeReflection::PropertyOnly),
        reflected_properties: properties(AttributeReflection::ReflectedAttribute),
        events: members.events,
        style: members.style,
        slots,
        module: Module::Path(ModulePath::new(import)),
        dependency_tags,
        manifest_tag: tag.clone(),
        tag: tag.clone(),
    };
    (Some(element), [invalid, bad_slots, bad_dependencies].concat())
}

/// Attributes, properties, events, methods and slots collected along the
/// inheritance walk; the first of each name wins.
pub(in crate::model) struct Members<'m> {
    attributes: Vec<DeclaredAttribute<'m>>,
    properties: Vec<(&'m str, &'m str, &'m cem::Member)>,
    events: Vec<Event>,
    methods: Vec<Named>,
    slots: Vec<&'m cem::Slot>,
    style: Style,
}

/// A manifest declaration with the path of the module declaring it.
type ModuleDeclaration<'m> = (&'m str, &'m cem::Declaration);

/// The slots, parts, CSS properties and states along `lineage`, the first of
/// each name.
fn style(lineage: &[ModuleDeclaration<'_>]) -> Style {
    let listed = |list: fn(&cem::Declaration) -> &[cem::Slot]| {
        first_by(lineage.iter().flat_map(|(_, node)| list(node)), |&item| item.name.as_str())
            .into_iter()
            .map(|item| Named {
                name: item.name.clone(),
                description: first_line(item.description.as_deref()),
                deprecated: item.deprecated.clone(),
            })
            .collect()
    };
    Style {
        slots: listed(|d| &d.slots),
        parts: listed(|d| &d.css_parts),
        css_custom_properties: first_by(
            lineage.iter().flat_map(|(_, node)| &node.css_properties),
            |&item| item.name.as_str(),
        )
        .into_iter()
        .filter_map(|item| {
            CssCustomProperty::new(
                &item.name,
                first_line(item.description.as_deref()),
                item.syntax.clone(),
                item.default.clone(),
            )
        })
        .collect(),
        states: listed(|d| &d.css_states),
    }
}

/// Stack-scoped Oxc arena + declaration index passed through lowering.
#[derive(Clone, Copy)]
struct EvalEnv<'ar, 'a> {
    allocator: &'a Allocator,
    arena: Option<&'ar ArenaDeclarations<'a>>,
    local_packages: Option<&'ar cem::LocalPackages<'ar>>,
}

/// Declarations by `(module path, name)` and by name alone.
pub(in crate::model) struct DeclarationIndex<'ar, 'a, 'm> {
    by_path: std::collections::BTreeMap<(&'m str, &'m str), ModuleDeclaration<'m>>,
    by_name: std::collections::BTreeMap<&'m str, ModuleDeclaration<'m>>,
    eval_env: EvalEnv<'ar, 'a>,
}

impl<'ar, 'a, 'm> DeclarationIndex<'ar, 'a, 'm> {
    fn new(manifest: &'m Manifest, eval_env: EvalEnv<'ar, 'a>) -> Self {
        let entries: Vec<_> = manifest
            .modules
            .iter()
            .flat_map(|module| module.declarations.iter().map(move |d| (module.path.as_str(), d)))
            .collect();
        // The first declaration of a name wins: collect the last one of the reversed list.
        Self {
            by_path: entries
                .iter()
                .rev()
                .map(|&entry| ((entry.0, entry.1.name.as_str()), entry))
                .collect(),
            by_name: entries.iter().rev().map(|&entry| (entry.1.name.as_str(), entry)).collect(),
            eval_env,
        }
    }

    fn is_local(&self, reference: &cem::Reference) -> bool {
        self.eval_env
            .local_packages
            .map(|lp| lp.is_local(reference))
            .unwrap_or_else(|| reference.package.is_none())
    }

    fn resolve(&self, reference: &cem::Reference) -> Option<ModuleDeclaration<'m>> {
        self.is_local(reference).then(|| self.resolve_local(reference)).flatten()
    }

    fn resolve_local(&self, reference: &cem::Reference) -> Option<ModuleDeclaration<'m>> {
        reference
            .module
            .as_ref()
            .map(|module| self.by_path.get(&(module.as_str(), reference.name.as_str())))
            .unwrap_or_else(|| self.by_name.get(reference.name.as_str()))
            .copied()
    }
}

/// Siblings to resume after a superclass or an earlier mixin's entire subtree.
struct Mixins<'m> {
    remaining: core::slice::Iter<'m, cem::Reference>,
    outer: Option<Box<Self>>,
}

fn next_mixin<'m>(pending: &mut Option<Box<Mixins<'m>>>) -> Option<&'m cem::Reference> {
    while pending.as_ref()?.remaining.as_slice().is_empty() {
        *pending = pending.take()?.outer;
    }
    pending.as_mut()?.remaining.next()
}

fn parents<'m, 'a>(
    current: &'m cem::Declaration,
    pending: &'a mut Option<Box<Mixins<'m>>>,
) -> impl Iterator<Item = &'m cem::Reference> + 'a {
    if !current.mixins.is_empty() {
        *pending =
            Some(Box::new(Mixins { remaining: current.mixins.iter(), outer: pending.take() }));
    }
    current.superclass.iter().chain(core::iter::from_fn(move || next_mixin(pending)))
}

fn first_visit<'m>(
    visited: &mut std::collections::BTreeMap<(&'m str, &'m str), &'m cem::Declaration>,
    (at, node): ModuleDeclaration<'m>,
) -> bool {
    let Entry::Vacant(slot) = visited.entry((at, node.name.as_str())) else { return false };
    slot.insert(node);
    true
}

/// Visit ancestors depth-first. Only suspend actual mixin lists: a straight
/// superclass chain needs no stack frames.
fn lineage<'m>(
    index: &DeclarationIndex<'_, '_, 'm>,
    path: &'m str,
    declaration: &'m cem::Declaration,
) -> Vec<ModuleDeclaration<'m>> {
    let mut pending = None;
    let mut visited =
        std::collections::BTreeMap::from([((path, declaration.name.as_str()), declaration)]);
    // Claim on visit, not discovery: a superclass can reach a later mixin first.
    core::iter::successors(Some((path, declaration)), |&(_, current)| {
        parents(current, &mut pending)
            .filter_map(|parent| index.resolve(parent))
            .find(|&node| first_visit(&mut visited, node))
    })
    .collect()
}

/// The instance fields `node` declares, each with the module path `at` and class name.
fn instance_fields<'m>(
    at: &'m str,
    node: &'m cem::Declaration,
) -> impl Iterator<Item = (&'m str, &'m str, &'m cem::Member)> {
    let class = node.name.as_str();
    node.members
        .iter()
        .filter(|member| match member.kind {
            cem::MemberKind::Field => !member.is_static,
            cem::MemberKind::Method | cem::MemberKind::Other(_) => false,
        })
        .map(move |member| (at, class, member))
}

/// The attributes `node` declares: its own, then the ones its public
/// fields reflect.
fn declared_attributes<'m>(
    at: &'m str,
    node: &'m cem::Declaration,
) -> impl Iterator<Item = DeclaredAttribute<'m>> {
    let class = node.name.as_str();
    let own = node.attributes.iter().map(move |own| DeclaredAttribute {
        at,
        class,
        name: &own.name,
        description: own.description.as_ref(),
        ty: own.ty.as_ref(),
        default: own.default.as_deref(),
        deprecated: own.deprecated.as_ref(),
    });
    let reflected = instance_fields(at, node)
        .filter(|(_, _, member)| is_public(member.privacy))
        .filter_map(move |(_, _, member)| reflected_attribute(at, class, member));
    own.chain(reflected)
}

/// The attribute a field reflects, when it reflects one.
fn reflected_attribute<'m>(
    at: &'m str,
    class: &'m str,
    member: &'m cem::Member,
) -> Option<DeclaredAttribute<'m>> {
    Some(DeclaredAttribute {
        at,
        class,
        name: member.attribute.as_deref()?,
        description: member.description.as_ref(),
        ty: member.ty.as_ref(),
        default: member.default.as_deref(),
        deprecated: member.deprecated.as_ref(),
    })
}

fn is_public_method(member: &cem::Member) -> bool {
    match member.kind {
        cem::MemberKind::Method => {
            !member.is_static && is_public(member.privacy) && !member.name.starts_with(['#', '_'])
        }
        cem::MemberKind::Field | cem::MemberKind::Other(_) => false,
    }
}

fn cem_slot_key(item: &cem::Slot) -> SlotKey<'_> {
    if item.name.is_empty() { SlotKey::Default } else { SlotKey::Named(item.name.as_str()) }
}

fn declared_slots<'m>(lineage: &[ModuleDeclaration<'m>]) -> Vec<&'m cem::Slot> {
    first_by(lineage.iter().flat_map(|(_, node)| &node.slots), |item| cem_slot_key(item))
}

fn members<'m>(
    index: &DeclarationIndex<'_, '_, 'm>,
    path: &'m str,
    declaration: &'m cem::Declaration,
) -> Members<'m> {
    let lineage = lineage(index, path, declaration);
    let attributes = lineage.iter().flat_map(|&(at, node)| declared_attributes(at, node));
    let methods =
        lineage.iter().flat_map(|(_, node)| &node.members).filter(|m| is_public_method(m));
    let properties = first_by(
        lineage
            .iter()
            .flat_map(|&(at, node)| instance_fields(at, node))
            .filter(|(_, _, member)| is_public(member.privacy) && !member.name.starts_with('#')),
        |&(_, _, member)| member.name.as_str(),
    );
    let events = lineage
        .iter()
        .flat_map(|&(at, node)| {
            let class = node.name.as_str();
            node.events.iter().map(move |event| (at, class, event))
        })
        .filter(|(_, _, event)| !event.name.is_empty());
    let slots = declared_slots(&lineage);
    Members {
        attributes: first_by(attributes, |declared| declared.name),
        properties,
        events: first_by(events, |&(_, _, event)| event.name.as_str())
            .into_iter()
            .map(|(at, class, declared)| event(index.eval_env, (at, class), declared))
            .collect(),
        methods: first_by(methods, |member| member.name.as_str())
            .into_iter()
            .map(|member| Named {
                name: member.name.clone(),
                description: first_line(member.description.as_deref()),
                deprecated: member.deprecated.clone(),
            })
            .collect(),
        slots,
        style: style(&lineage),
    }
}

/// The scope that resolves names in `ty`, declared on `class` in manifest module `path`.
fn type_scope<'p, 'ar: 'p, 'a: 'p>(
    env: EvalEnv<'ar, 'a>,
    (path, class): (&str, &'p str),
    ty: &'p cem::TypeText,
) -> Option<TypeLookup<'p>> {
    env.arena.map(|arena| {
        let declarations = arena.declarations();
        TypeLookup::new(declarations, declarations.entry(path), &ty.references)
            .for_declaration(class)
            .with_local_packages(env.local_packages)
    })
}

/// Single-pass type scope and evaluation result shared between a reflected
/// field's attribute and property lowering.
struct AnalyzedType<'p, 'a> {
    scope: Option<TypeLookup<'p>>,
    typed: TypedAnalysis<'a>,
}

fn analyze_type<'p, 'ar: 'p, 'a: 'p>(
    env: EvalEnv<'ar, 'a>,
    site: (&str, &'p str),
    ty: &'p cem::TypeText,
) -> AnalyzedType<'p, 'a> {
    let scope = type_scope(env, site, ty);
    let typed = parse_typed_analysis_in(env.allocator, env.arena, ty, scope.as_ref());
    AnalyzedType { scope, typed }
}

fn event(env: EvalEnv<'_, '_>, site: (&str, &str), event: &cem::Event) -> Event {
    let text = event.ty.as_ref().map(|ty| ty.text.trim()).unwrap_or_default();
    let detail = match &event.ty {
        None => Detail::None,
        Some(_) if text.is_empty() => Detail::None,
        Some(ty) => detail_shape(env, site, ty, text).map(Detail::Mapped).unwrap_or(Detail::JsOnly),
    };
    Event {
        name: event.name.clone(),
        text: text.to_owned(),
        description: noted(event.description.as_ref(), event.deprecated.as_ref()),
        detail,
    }
}

/// The JSON shape of event type `ty`, parsed once without re-parsing `CustomEvent<A>` arguments.
fn detail_shape(
    env: EvalEnv<'_, '_>,
    site: (&str, &str),
    ty: &cem::TypeText,
    text: &str,
) -> Option<JsonShape> {
    let scope = type_scope(env, site, ty).map(TypeLookup::in_package);
    let (ast, source) = parse_type_in_arena(env.allocator, text)?;
    let custom_args: Option<Vec<&TSType<'_>>> =
        union_members(ast).into_iter().map(custom_event_argument).collect();
    if let Some(args) = custom_args {
        return analyze_arms_in_arena(env.arena, &args, source, scope.as_ref())
            .ty
            .kind
            .into_shape(None);
    }
    let dom = text.ends_with("Event") && text.chars().all(|c| c.is_ascii_alphanumeric());
    (!dom)
        .then(|| {
            analyze_ast_in_arena(env.arena, ast, source, scope.as_ref()).ty.kind.into_shape(None)
        })
        .flatten()
}

fn matches_exposure(member: &cem::Member, exposure: AttributeReflection) -> bool {
    match exposure {
        AttributeReflection::PropertyOnly => member.attribute.is_none(),
        AttributeReflection::ReflectedAttribute => member.attribute.is_some(),
    }
}

fn property(
    env: EvalEnv<'_, '_>,
    (at, class, member): (&str, &str, &cem::Member),
    exposure: AttributeReflection,
    reflected: &std::collections::BTreeMap<*const cem::TypeText, AnalyzedType<'_, '_>>,
) -> Property {
    let text = member.ty.as_ref().map(|ty| ty.text.as_str()).unwrap_or_default();
    let access = if member.readonly { Access::ReadOnly } else { Access::ReadWrite };
    let ty = member
        .ty
        .as_ref()
        .map(|ty| {
            reflected
                .get(&std::ptr::from_ref(ty))
                .map(property_from_analysis)
                .unwrap_or_else(|| property_type(env, (at, class), ty))
        })
        .unwrap_or(JsPropertyType::Untyped);
    Property::new(member.name.clone(), text.trim().to_owned(), (exposure, access), ty)
}

fn property_type(env: EvalEnv<'_, '_>, site: (&str, &str), ty: &cem::TypeText) -> JsPropertyType {
    let analyzed = analyze_type(env, site, ty);
    property_from_analysis(&analyzed)
}

/// Preserves presence and treats an unmodelled type with a host part as JS-only.
fn property_from_analysis(analyzed: &AnalyzedType<'_, '_>) -> JsPropertyType {
    let typed = &analyzed.typed;
    if let Some(allowed) = typed.only_nullish {
        let fallback = (typed.effective.kind.unmodelled().is_none())
            .then(|| Box::new(typed.effective.clone()));
        return JsPropertyType::OnlyNullish { allowed, fallback };
    }
    match &typed.effective.kind {
        ValueKind::JsOnly(host) => {
            let (nullish, required_value) = typed.presence.into_ir_fields();
            JsPropertyType::JsOnly { host: host.clone(), nullish, required_value }
        }
        ValueKind::Unknown(unmodelled) => unmodelled_property_type(
            unmodelled.clone(),
            typed.declared_ast,
            typed.presence,
            analyzed.scope.as_ref(),
        ),
        ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_) => JsPropertyType::Modelled(typed.effective.clone()),
    }
}

fn unmodelled_property_type<'a>(
    unmodelled: String,
    declared_ast: Option<(&'a TSType<'a>, &'a str)>,
    presence: UnmodelledPresence,
    scope: Option<&TypeLookup<'_>>,
) -> JsPropertyType {
    let has_host =
        !unmodelled.is_empty() && declared_ast.is_some_and(|(ast, _)| has_host_member(ast, scope));
    if has_host {
        let (nullish, required_value) = presence.into_ir_fields();
        return JsPropertyType::JsOnly {
            host: HostValue { kind: HostKind::Opaque, text: unmodelled },
            nullish,
            required_value,
        };
    }
    if unmodelled.is_empty() && !matches!(presence, UnmodelledPresence::Nullable(_)) {
        return JsPropertyType::Untyped;
    }
    let (nullish, required_value) = presence.into_ir_fields();
    JsPropertyType::Unmodelled { text: unmodelled, nullish, required_value }
}

/// An attribute as the manifest declares it, on its own or through a field.
struct DeclaredAttribute<'m> {
    at: &'m str,
    class: &'m str,
    name: &'m str,
    description: Option<&'m String>,
    ty: Option<&'m cem::TypeText>,
    default: Option<&'m str>,
    deprecated: Option<&'m Deprecated>,
}

/// `declared.at` is the manifest module declaring the attribute; named types are
/// looked up from its declaration file.
fn attribute<'a>(
    tag: &TagName,
    env: EvalEnv<'_, 'a>,
    declared: &DeclaredAttribute<'_>,
    cached: Option<&AnalyzedType<'_, 'a>>,
) -> Result<Attribute, Diagnostic> {
    let &DeclaredAttribute { at, class, name, description, ty, default, deprecated } = declared;
    let name = parse_markup_name(tag, name)?;
    let default = default
        .map(str::trim)
        .filter(|text| !matches!(*text, "" | "undefined" | "null"))
        .map(str::to_owned);
    // Untyped: any string, server render needs it.
    let (ty, dropped) = ty
        .map(|ty| {
            cached
                .map(|analyzed| attribute_from_analysis(env, analyzed))
                .unwrap_or_else(|| typed_attribute(env, (at, class), ty))
        })
        .unwrap_or_else(|| {
            (ValueType { kind: ValueKind::String, nullish: Nullish::Neither }, None)
        });
    Ok(Attribute {
        name,
        description: description.cloned(),
        ty,
        dropped,
        default,
        deprecated: deprecated.cloned(),
    })
}

fn typed_attribute(
    env: EvalEnv<'_, '_>,
    site: (&str, &str),
    ty: &cem::TypeText,
) -> (ValueType, Option<String>) {
    let analyzed = analyze_type(env, site, ty);
    attribute_from_analysis(env, &analyzed)
}

/// The type of an attribute from its analyzed representation, and the host part
/// of it that server render drops, computed directly over parsed union arms
/// without string re-parsing.
fn attribute_from_analysis<'a>(
    env: EvalEnv<'_, 'a>,
    analyzed: &AnalyzedType<'_, 'a>,
) -> (ValueType, Option<String>) {
    let first = &analyzed.typed.effective;
    let rescued = first
        .kind
        .unmodelled()
        .is_some()
        .then_some(analyzed.typed.declared_ast)
        .flatten()
        .and_then(|(ast, source)| rescue_non_host_arms(ast, source, env, analyzed.scope.as_ref()))
        .filter(|(kept, _)| kept.kind.unmodelled().is_none());
    let (parsed, dropped) =
        rescued.map(|(kept, host)| (kept, Some(host))).unwrap_or_else(|| (first.clone(), None));
    // Nothing renderable: server render treats it as any unmodelled type.
    let kind = match parsed.kind {
        ValueKind::JsOnly(host) => ValueKind::Unknown(host.text),
        kind @ (ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::Unknown(_)) => kind,
    };
    (ValueType { kind, ..parsed }, dropped)
}

fn rescue_non_host_arms<'a>(
    ty: &'a TSType<'a>,
    source: &'a str,
    env: EvalEnv<'_, 'a>,
    scope: Option<&TypeLookup<'_>>,
) -> Option<(ValueType, String)> {
    let (host, rest) = split_host_arms(ty, scope);
    if host.is_empty() {
        return None;
    }
    let has_renderable = rest.iter().any(|member| {
        !matches!(unparen(member), TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_))
    });
    has_renderable.then(|| {
        (analyze_arms_in_arena(env.arena, &rest, source, scope).ty, union_text(&host, source))
    })
}

/// The detail type node `A` when `member` is `CustomEvent<A>`.
fn custom_event_argument<'a>(member: &'a TSType<'a>) -> Option<&'a TSType<'a>> {
    let TSType::TSTypeReference(reference) = unparen(member) else {
        return None;
    };
    match (&reference.type_name, type_arguments(reference)) {
        (TSTypeName::IdentifierReference(id), [detail]) if id.name == "CustomEvent" => Some(detail),
        _ => None,
    }
}

pub(in crate::model) fn first_line(description: Option<&str>) -> String {
    description.and_then(|text| text.split(['\r', '\n']).next()).unwrap_or("").trim().to_owned()
}

pub(in crate::model) fn slot(tag: &TagName, slot: &cem::Slot) -> Result<Slot, Diagnostic> {
    if slot.name.is_empty() {
        Ok(Slot::Default)
    } else {
        Ok(Slot::Named {
            name: parse_markup_name(tag, &slot.name)?,
            description: noted(slot.description.as_ref(), slot.deprecated.as_ref()),
        })
    }
}

/// `description` followed by the manifest's deprecation, if any.
pub(in crate::model) fn noted(
    description: Option<&String>,
    deprecated: Option<&Deprecated>,
) -> Option<String> {
    let note = match deprecated {
        Some(Deprecated::Note(note)) if !note.is_empty() => Some(format!("Deprecated: {note}")),
        Some(Deprecated::Note(_) | Deprecated::Flag(true)) => Some("Deprecated.".to_owned()),
        Some(Deprecated::Flag(false)) | None => None,
    };
    match (description, note) {
        (Some(description), Some(note)) => Some(format!("{description}\n\n{note}")),
        (description, note) => description.cloned().or(note),
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, path::Path};

    use proptest::{
        prelude::{Just, ProptestConfig, Strategy},
        prop_assert, prop_assert_eq, prop_oneof, proptest,
    };
    use sofi_codegen::ir::{Access, Element, ValueKind};
    use sofi_types::{codegen::Diagnostic, element::TagName};

    use crate::{
        manifest::{
            cem::{Attribute as CemAttribute, Declaration, Manifest, Module, TypeText},
            declarations::{self, DeclarationSource, Declarations},
        },
        model::from_manifest::{Projection, elements, project},
    };

    fn ascii_lower() -> impl Strategy<Value = char> {
        (b'a'..=b'z').prop_map(char::from)
    }

    fn ascii_digit() -> impl Strategy<Value = char> {
        (b'0'..=b'9').prop_map(char::from)
    }

    fn join_chars(chars: Vec<char>) -> String {
        chars.into_iter().collect()
    }

    fn tag_tail_char() -> impl Strategy<Value = char> {
        prop_oneof![ascii_lower(), ascii_digit(), Just('-'), Just('.'), Just('_'), Just('\u{e9}'),]
    }

    fn format_tag_name((head, prefix, suffix): (char, Vec<char>, Vec<char>)) -> String {
        format!("{head}{}-{}", join_chars(prefix), join_chars(suffix))
    }

    fn is_valid_tag(tag: &str) -> bool {
        tag.parse::<TagName>().is_ok()
    }

    fn valid_tag_name() -> impl Strategy<Value = String> {
        (
            ascii_lower(),
            proptest::collection::vec(tag_tail_char(), 0..5),
            proptest::collection::vec(tag_tail_char(), 1..6),
        )
            .prop_map(format_tag_name)
            .prop_filter("valid non-reserved custom element tag", |tag| is_valid_tag(tag))
    }

    fn valid_attr_name() -> impl Strategy<Value = String> {
        let tail_char = prop_oneof![ascii_lower(), ascii_digit(), Just('-'), Just('_')];
        (ascii_lower(), proptest::collection::vec(tail_char, 0..10))
            .prop_map(|(head, tail)| format!("{head}{}", join_chars(tail)))
    }

    fn attr_type_strategy() -> impl Strategy<Value = Option<String>> {
        proptest::option::of(
            prop_oneof![
                Just("string"),
                Just("number"),
                Just("boolean"),
                Just("'sm' | 'md'"),
                Just("HTMLElement"),
                Just("CustomAlias"),
                Just(""),
            ]
            .prop_map(str::to_owned),
        )
    }

    fn to_cem_attribute((name, ty_text): (String, Option<String>)) -> CemAttribute {
        let ty = ty_text.map(|text| TypeText { text, references: Box::default(), fallback: None });
        CemAttribute { name, description: None, default: None, ty, deprecated: None }
    }

    fn synthetic_declaration(
        idx: usize,
        tag: String,
        attrs: Vec<(String, Option<String>)>,
    ) -> Declaration {
        Declaration {
            name: format!("Element{idx}"),
            custom_element: true,
            tag_name: Some(tag),
            summary: None,
            description: None,
            deprecated: None,
            attributes: attrs.into_iter().map(to_cem_attribute).collect(),
            slots: Box::default(),
            members: Box::default(),
            events: Box::default(),
            css_parts: Box::default(),
            css_properties: Box::default(),
            css_states: Box::default(),
            superclass: None,
            mixins: Box::default(),
            dependencies: None,
        }
    }

    type ElementSpec = (String, Vec<(String, Option<String>)>);

    fn build_synthetic_module(
        (idx, (tag, attrs)): (usize, (String, BTreeMap<String, Option<String>>)),
    ) -> Module {
        let decl = synthetic_declaration(idx, tag, attrs.into_iter().collect());
        Module {
            path: format!("components/el_{idx}.js"),
            declarations: Box::new([decl]),
            exports: Box::default(),
        }
    }

    fn build_synthetic_manifest(raw: Vec<ElementSpec>) -> (Manifest, Vec<(String, Vec<String>)>) {
        let deduped: BTreeMap<String, BTreeMap<String, Option<String>>> =
            raw.into_iter().map(|(tag, attrs)| (tag, attrs.into_iter().collect())).collect();
        let expected: Vec<(String, Vec<String>)> = deduped
            .iter()
            .map(|(tag, attrs)| (tag.clone(), attrs.keys().cloned().collect()))
            .collect();
        let modules: Box<[Module]> =
            deduped.into_iter().enumerate().map(build_synthetic_module).collect();
        (Manifest { modules }, expected)
    }

    fn valid_manifest_strategy() -> impl Strategy<Value = (Manifest, Vec<(String, Vec<String>)>)> {
        proptest::collection::vec(
            (
                valid_tag_name(),
                proptest::collection::vec((valid_attr_name(), attr_type_strategy()), 0..6),
            ),
            0..6,
        )
        .prop_map(build_synthetic_manifest)
    }

    fn arbitrary_utf8_text() -> impl Strategy<Value = String> {
        proptest::collection::vec(proptest::char::any(), 0..32).prop_map(join_chars)
    }

    type ArbitraryElementSpec = (String, Vec<(String, Option<String>)>, Vec<String>);

    fn build_arbitrary_module((idx, (tag, attrs, deps)): (usize, ArbitraryElementSpec)) -> Module {
        let decl = Declaration {
            dependencies: Some(deps.into_boxed_slice()),
            ..synthetic_declaration(idx, tag, attrs)
        };
        Module {
            path: format!("mod_{idx}.js"),
            declarations: Box::new([decl]),
            exports: Box::default(),
        }
    }

    fn arbitrary_manifest_strategy() -> impl Strategy<Value = Manifest> {
        proptest::collection::vec(
            (
                valid_tag_name(),
                proptest::collection::vec(
                    (arbitrary_utf8_text(), proptest::option::of(arbitrary_utf8_text())),
                    0..4,
                ),
                proptest::collection::vec(arbitrary_utf8_text(), 0..3),
            ),
            0..5,
        )
        .prop_map(|entries| Manifest {
            modules: entries.into_iter().enumerate().map(build_arbitrary_module).collect(),
        })
    }

    fn summarize_element(el: &Element) -> (String, Vec<String>) {
        let attrs = el.attributes.iter().map(|attr| attr.name.as_str().to_owned()).collect();
        (el.tag.as_str().to_owned(), attrs)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn lowering_synthetic_manifest_preserves_tags_and_attributes_deterministically(
            (manifest, expected) in valid_manifest_strategy(),
        ) {
            let first = elements(&manifest, None);
            let second = elements(&manifest, None);
            prop_assert_eq!(&first, &second);
            let (lowered, diagnostics) = first;
            prop_assert!(diagnostics.is_empty(), "unexpected diagnostics: {diagnostics:?}");
            let actual: Vec<(String, Vec<String>)> =
                lowered.iter().map(summarize_element).collect();
            prop_assert_eq!(actual, expected);
        }

        #[test]
        fn lowering_arbitrary_manifest_attributes_never_panics_and_is_deterministic(
            manifest in arbitrary_manifest_strategy(),
        ) {
            let bindings_a = project(&manifest, None, Projection::Bindings);
            let bindings_b = project(&manifest, None, Projection::Bindings);
            prop_assert_eq!(bindings_a, bindings_b);

            let specs_a = project(&manifest, None, Projection::Specifiers);
            let specs_b = project(&manifest, None, Projection::Specifiers);
            prop_assert_eq!(specs_a, specs_b);
        }
    }

    fn elements_from(
        json: &str,
        declarations: Option<&dyn DeclarationSource>,
    ) -> (Vec<Element>, Vec<Diagnostic>) {
        let manifest: Manifest = serde_json::from_str(json).unwrap();
        elements(&manifest, declarations)
    }

    #[test]
    fn inherits_members_and_parents() {
        let (elements, _) = elements_from(
            r#"{"modules": [
                {"path": "base.js", "declarations": [
                    {"name": "Base", "superclass": {"name": "Sub", "module": "sub.js"},
                     "attributes": [{"name": "size"}, {"name": "kind", "type": {"text": "number"}}]},
                    {"name": "Lit", "superclass": {"name": "LitElement", "package": "lit"}}
                ]},
                {"path": "mixin.js", "declarations": [
                    {"name": "Focusable", "members": [
                        {"kind": "field", "name": "tabbable", "attribute": "tabbable", "type": {"text": "boolean"}}
                    ]}
                ]},
                {"path": "sub.js", "declarations": [
                    {"name": "Sub", "customElement": true, "tagName": "x-sub",
                     "superclass": {"name": "Base", "module": "base.js"},
                     "mixins": [{"name": "Focusable", "module": "mixin.js"}, {"name": "Missing"}],
                     "attributes": [{"name": "kind", "type": {"text": "boolean"}}],
                     "members": [
                        {"kind": "field", "name": "label", "attribute": "label", "description": "Label."},
                        {"kind": "field", "name": "secret", "attribute": "secret", "privacy": "private"},
                        {"kind": "field", "name": "shared", "attribute": "shared", "static": true}
                     ]}
                ]}
            ]}"#,
            None,
        );
        assert_eq!(elements.len(), 1);
        let attributes = &elements[0].attributes;
        let names: Vec<_> = attributes.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["kind", "label", "size", "tabbable"]);
        assert_eq!(attributes[0].ty.kind, ValueKind::Boolean);
        assert_eq!(attributes[1].description.as_deref(), Some("Label."));
    }

    #[test]
    fn superclass_reaches_a_shared_mixin_before_direct_mixins() {
        let (elements, _) = elements_from(
            r#"{"modules": [{"path": "a.js", "declarations": [
                {"name": "Child", "customElement": true, "tagName": "x-child",
                 "superclass": {"name": "Base"}, "mixins": [{"name": "Direct"}, {"name": "Shared"}]},
                {"name": "Base", "mixins": [{"name": "Shared"}], "attributes": [{"name": "base"}]},
                {"name": "Shared", "superclass": {"name": "Child"},
                 "attributes": [{"name": "common", "type": {"text": "number"}}, {"name": "shared"}]},
                {"name": "Direct", "attributes": [{"name": "direct"}, {"name": "common", "type": {"text": "boolean"}}]}
            ]}]}"#,
            None,
        );
        let attributes = &elements[0].attributes;
        let names: Vec<_> = attributes.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["base", "common", "shared", "direct"]);
        assert_eq!(attributes[1].ty.kind, ValueKind::Number);
    }

    fn ancestor_json(id: usize) -> String {
        let next = id + 1;
        format!(
            r#"{{"name":"C{id}","superclass":{{"name":"C{next}"}},"mixins":[{{"name":"Shared"}}]}}"#
        )
    }

    #[test]
    fn deep_superclass_chain_resumes_pending_mixins_without_recursion() {
        let ancestors = (1..8192).map(ancestor_json).collect::<Vec<_>>().join(",");
        let source = format!(
            r#"{{"modules":[{{"path":"a.js","declarations":[
                {{"name":"Child","customElement":true,"tagName":"x-child","superclass":{{"name":"C1"}}}},
                {ancestors},
                {{"name":"Shared","attributes":[{{"name":"tail"}}]}},
                {{"name":"C8192","attributes":[{{"name":"inherited"}}]}}
            ]}}]}}"#
        );
        let (elements, _) = elements_from(&source, None);
        let names: Vec<_> = elements[0].attributes.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["inherited", "tail"]);
    }

    #[test]
    fn a_parents_mixin_contributes_to_the_child() {
        let (elements, _) = elements_from(
            r#"{"modules": [{"path": "a.js", "declarations": [
                {"name": "M", "members": [
                    {"kind": "field", "name": "tabbable", "attribute": "tabbable"}
                ]},
                {"name": "B", "superclass": {"name": "A", "module": "a.js"},
                 "mixins": [{"name": "M", "module": "a.js"}],
                 "attributes": [{"name": "size"}]},
                {"name": "A", "customElement": true, "tagName": "x-a",
                 "superclass": {"name": "B", "module": "a.js"}}
            ]}]}"#,
            None,
        );
        let names: Vec<_> = elements[0].attributes.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["size", "tabbable"]);
    }

    #[rstest::rstest]
    #[case::shadowed_and_inherited(
        r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "Base", "slots": [{"name": "header"}, {"name": ""}]},
            {"name": "Sub", "customElement": true, "tagName": "x-sub",
             "superclass": {"name": "Base", "module": "a.js"},
             "slots": [{"name": "footer"}, {"name": "header", "description": "Shadowed."}]}
        ]}]}"#,
        &[
            r#"Named { name: "footer", description: None }"#,
            r#"Named { name: "header", description: Some("Shadowed.") }"#,
            "Default",
        ],
    )]
    #[case::inherited_only(
        r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "Base", "slots": [{"name": "header"}]},
            {"name": "Sub", "customElement": true, "tagName": "x-sub",
             "superclass": {"name": "Base", "module": "a.js"}}
        ]}]}"#,
        &[r#"Named { name: "header", description: None }"#],
    )]
    #[case::none_uses_default(
        r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "Base"},
            {"name": "Sub", "customElement": true, "tagName": "x-sub",
             "superclass": {"name": "Base", "module": "a.js"}}
        ]}]}"#,
        &["Default"],
    )]
    fn subclass_slot_inheritance(#[case] json: &str, #[case] expected: &[&str]) {
        let slots: Vec<_> =
            elements_from(json, None).0[0].slots.iter().map(|slot| format!("{slot:?}")).collect();
        assert_eq!(slots, expected);
    }

    #[rstest::rstest]
    #[case::public_included("public", &["shown"], &["shown-attr"], &["act"])]
    #[case::protected_excluded("protected", &[], &[], &[])]
    #[case::private_excluded("private", &[], &[], &[])]
    fn member_privacy_filters_fields_attributes_and_methods_consistently(
        #[case] privacy: &str,
        #[case] expected_props: &[&str],
        #[case] expected_attrs: &[&str],
        #[case] expected_methods: &[&str],
    ) {
        let json = format!(
            r#"{{"modules":[{{"path":"a.js","declarations":[{{"name":"X","customElement":true,"tagName":"x-p","members":[
                {{"kind":"field","name":"shown","privacy":"{privacy}","type":{{"text":"string"}}}},
                {{"kind":"field","name":"shownAttr","attribute":"shown-attr","privacy":"{privacy}","type":{{"text":"string"}}}},
                {{"kind":"method","name":"act","privacy":"{privacy}"}}
            ]}}]}}]}}"#
        );
        let (elements, diagnostics) = elements_from(&json, None);
        assert_eq!(diagnostics.len(), 0, "{diagnostics:?}");
        let el = &elements[0];
        let props: Vec<_> = el.properties.iter().map(|p| p.name.as_str()).collect();
        let attrs: Vec<_> = el.attributes.iter().map(|a| a.name.as_str()).collect();
        let methods: Vec<_> = el.methods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(props, expected_props);
        assert_eq!(attrs, expected_attrs);
        assert_eq!(methods, expected_methods);
        assert_eq!(el.reflected_properties.len(), expected_attrs.len());
        assert!(el.reflected_properties.iter().all(|p| p.effective_access() == Access::ReadOnly));
    }

    #[rstest::fixture]
    fn external_vs_local_manifest() -> &'static str {
        r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "Base",
             "attributes": [{"name": "base-attr"}],
             "members": [{"kind": "field", "name": "baseProp", "type": {"text": "string"}}]},
            {"name": "Mixin",
             "attributes": [{"name": "mixin-attr"}],
             "members": [{"kind": "field", "name": "mixinProp", "type": {"text": "boolean"}}]},
            {"name": "ExternalChild", "customElement": true, "tagName": "x-external",
             "superclass": {"name": "Base", "package": "other"},
             "mixins": [{"name": "Mixin", "package": "other"}]},
            {"name": "LocalChild", "customElement": true, "tagName": "x-local",
             "superclass": {"name": "Base"},
             "mixins": [{"name": "Mixin"}]}
        ]}]}"#
    }

    #[rstest::rstest]
    #[case::external("x-external", &[], &[])]
    #[case::local("x-local", &["base-attr", "mixin-attr"], &["baseProp", "mixinProp"])]
    fn external_superclass_and_mixin_do_not_resolve_to_local_declarations(
        external_vs_local_manifest: &str,
        #[case] tag: &str,
        #[case] expected_attrs: &[&str],
        #[case] expected_props: &[&str],
    ) {
        let (elements, diagnostics) = elements_from(external_vs_local_manifest, None);
        assert_eq!(diagnostics, []);
        let el = elements.iter().find(|e| e.tag.as_str() == tag).unwrap();
        let attrs: Vec<_> = el.attributes.iter().map(|a| a.name.as_str()).collect();
        let props: Vec<_> = el.properties.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(attrs, expected_attrs);
        assert_eq!(props, expected_props);
    }

    #[test]
    fn reflected_field_shares_analysis_and_respects_attribute_override() {
        let nowhere = |_: &str| declarations::Resolution::Nowhere(None);
        let defs = declarations::parse("export type Choice<T> = T;", nowhere);
        let package =
            Declarations::new(Path::new("").into(), [("a.d.ts".into(), defs)].into(), None, None);
        let (elements, diagnostics) = elements_from(
            r#"{"modules": [{"path": "a.js", "declarations": [
                {"name": "Card", "customElement": true, "tagName": "x-card",
                 "attributes": [{"name": "anchor", "type": {"text": "string"}}],
                 "members": [
                    {"kind": "field", "name": "placement", "attribute": "placement",
                     "type": {"text": "Choice<'top' | 'bottom'> | HTMLElement"}},
                    {"kind": "field", "name": "anchor", "attribute": "anchor",
                     "type": {"text": "Choice<'left' | 'right'> | HTMLElement"}}
                 ]}
            ]}]}"#,
            Some(&package),
        );
        assert_eq!(diagnostics, []);
        let card = &elements[0];
        insta::assert_debug_snapshot!(
            "reflected_field_shares_analysis",
            (&card.attributes, &card.reflected_properties)
        );
    }
}

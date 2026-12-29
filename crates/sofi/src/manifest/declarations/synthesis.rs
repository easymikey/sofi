//! Lower reachable DOM tag maps directly from the declaration arena. No synthetic
//! CEM or type-text round trip: each member keeps its declaring file's scope.

use std::{collections::BTreeMap, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Class, ClassElement, Expression, FormalParameters, ImportDeclarationSpecifier,
    MethodDefinition, MethodDefinitionKind, PropertyKey, Statement, TSAccessibility,
    TSImportTypeQualifier, TSLiteral, TSNamespaceDeclarationBody, TSSignature, TSType, TSTypeName,
    TSTypeOperatorOperator, TSTypeParameterDeclaration,
};
use oxc_span::GetSpan as _;
use sofi_codegen::ir::{
    Attribute, Detail, Element, Event, Module, ModulePath, ModuleSpecifier, Slot, ValueKind,
};
use sofi_types::{codegen::Diagnostic, element::TagName};

use crate::{
    manifest::declarations::{
        ArenaDeclarations, BindingTarget, Chain, DeclarationSource as _, LoadedDeclarations,
        MAX_CHAIN_DEPTH, Namespace, class_declaration, global_statements, import_source,
        interface_declaration, lookup_binding, module_statement,
    },
    model::{eval::analyze_ast_in_arena, from_manifest::Projection, typescript::TypeLookup},
};

type Key<'a> = (&'a Path, Option<&'a str>, &'a str);

struct Index<'a> {
    arena: ArenaDeclarations<'a>,
    definitions: BTreeMap<Key<'a>, Vec<&'a Statement<'a>>>,
    globals: BTreeMap<&'a str, Key<'a>>,
    imports: BTreeMap<(&'a Path, &'a str), &'a str>,
}

#[derive(Clone, Copy)]
enum Origin {
    Module,
    Global,
}

pub(crate) fn elements<'a>(
    allocator: &'a Allocator,
    loaded: &'a LoadedDeclarations<'a>,
    package: Option<&str>,
    projection: Projection,
) -> (Vec<Element>, Vec<Diagnostic>) {
    let mut index = Index {
        arena: loaded.arena(allocator),
        definitions: BTreeMap::new(),
        globals: BTreeMap::new(),
        imports: BTreeMap::new(),
    };
    let mut tags = BTreeMap::new();
    let mut issues = Vec::new();
    let statements = loaded.modules.iter().flat_map(|(path, module)| {
        let body = module.program.body.iter().map(module_statement);
        let globals = body.clone().flat_map(global_statements).map(module_statement);
        body.map(|stmt| (Origin::Module, stmt))
            .chain(globals.map(|stmt| (Origin::Global, stmt)))
            .map(move |(origin, stmt)| (path.as_path(), origin, stmt))
    });
    for site in statements {
        register(&mut index, site, &mut tags, &mut issues);
    }
    let module = package
        .map(|name| Module::Specifier(ModuleSpecifier::root(name)))
        .unwrap_or_else(|| Module::Path(ModulePath::new("index.js")));
    let elements = tags
        .into_iter()
        .filter_map(|(tag, (file, ty))| {
            let key = reference(&index, file, ty)?;
            Some(element(&index, (tag, module.clone()), key, projection))
        })
        .collect();
    (elements, issues)
}

fn element<'a>(
    index: &Index<'a>,
    (tag, module): (TagName, Module),
    key: Key<'a>,
    projection: Projection,
) -> Element {
    let mut element = Element::new(tag, module);
    // Declaration files have no HTML slot metadata.
    element.slots = vec![Slot::Default];
    if projection == Projection::Bindings {
        let mut members = Members::default();
        visit(&mut members, index, (key, Kind::Element), MAX_CHAIN_DEPTH);
        element.attributes = members.attributes.into_values().flatten().collect();
        element.events = members.events.into_values().collect();
    }
    element
}

fn register<'a>(
    index: &mut Index<'a>,
    (file, origin, stmt): (&'a Path, Origin, &'a Statement<'a>),
    tags: &mut BTreeMap<TagName, (&'a Path, &'a TSType<'a>)>,
    issues: &mut Vec<Diagnostic>,
) {
    if let Statement::ImportDeclaration(import) = stmt
        && let Some(name) = import.specifiers.iter().flatten().find_map(namespace_name)
    {
        index.imports.entry((file, name)).or_insert(import.source.value.as_str());
        return;
    }
    if let Statement::TSNamespaceDeclaration(namespace) = stmt
        && let TSNamespaceDeclarationBody::TSModuleBlock(block) = &namespace.body
    {
        register_namespace(index, file, namespace.id.name.as_str(), &block.body);
        return;
    }
    let Some(name) = declaration_name(stmt) else { return };
    let key = (file, None, name);
    if matches!(origin, Origin::Global) {
        index.globals.entry(name).or_insert(key);
    }
    let _definition = index.definitions.entry(key).or_default().push_mut(stmt);
    let Some(interface) = interface_declaration(stmt).filter(|_| name == "HTMLElementTagNameMap")
    else {
        return;
    };
    for (tag, ty) in interface.body.body.iter().filter_map(property) {
        register_tag(tags, issues, (file, ty), tag);
    }
}

fn namespace_name<'a>(spec: &'a ImportDeclarationSpecifier<'a>) -> Option<&'a str> {
    let ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) = spec else { return None };
    Some(namespace.local.name.as_str())
}

fn register_tag<'a>(
    tags: &mut BTreeMap<TagName, (&'a Path, &'a TSType<'a>)>,
    issues: &mut Vec<Diagnostic>,
    (file, ty): (&'a Path, &'a TSType<'a>),
    key: &PropertyKey<'_>,
) {
    let Some(raw) = key.static_name() else { return };
    match raw.parse::<TagName>() {
        Ok(tag) => {
            tags.entry(tag).or_insert((file, ty));
        }
        Err(_) => {
            let _issue = issues.push_mut(Diagnostic::InvalidTag {
                tag: raw.into_owned(),
                module: file.display().to_string(),
            });
        }
    }
}

fn register_namespace<'a>(
    index: &mut Index<'a>,
    file: &'a Path,
    namespace: &'a str,
    body: &'a [Statement<'a>],
) {
    let declarations =
        body.iter().map(module_statement).filter_map(|stmt| Some((declaration_name(stmt)?, stmt)));
    for (name, stmt) in declarations {
        let key = (file, Some(namespace), name);
        let _definition = index.definitions.entry(key).or_default().push_mut(stmt);
    }
}

fn declaration_name<'a>(stmt: &'a Statement<'a>) -> Option<&'a str> {
    if let Some(interface) = interface_declaration(stmt) {
        return Some(interface.id.name.as_str());
    }
    if let Some((name, _)) = class_declaration(stmt) {
        return Some(name);
    }
    let Statement::TSTypeAliasDeclaration(alias) = stmt else { return None };
    Some(alias.id.name.as_str())
}

fn property<'a>(sig: &'a TSSignature<'a>) -> Option<(&'a PropertyKey<'a>, &'a TSType<'a>)> {
    let TSSignature::TSPropertySignature(field) = sig else { return None };
    if field.computed {
        return None;
    }
    Some((&field.key, &field.type_annotation.as_ref()?.type_annotation))
}

impl<'a> Index<'a> {
    fn resolve(&self, file: &'a Path, name: &str) -> Option<Key<'a>> {
        self.binding(file, name, Namespace::Lexical)
    }

    fn binding(&self, file: &'a Path, name: &str, namespace: Namespace) -> Option<Key<'a>> {
        let link = Chain { file, name, arguments: &[], parent: None, namespace };
        let key = match lookup_binding(self.arena.declarations, &link, &[]) {
            Some(BindingTarget::Local { target, .. }) => (target.file, None, target.name),
            Some(BindingTarget::Opaque(path, local)) => (path, None, local),
            None if namespace == Namespace::Lexical => return self.globals.get(name).copied(),
            None | Some(BindingTarget::CutOff) => return None,
        };
        self.definitions.contains_key(&key).then_some(key)
    }
}

fn qualified<'a>(
    index: &Index<'a>,
    file: &'a Path,
    prefix: &'a str,
    name: &'a str,
) -> Option<Key<'a>> {
    let key = (file, Some(prefix), name);
    if index.definitions.contains_key(&key) {
        return Some(key);
    }
    let specifier = index.imports.get(&(file, prefix))?;
    let target = index.arena.declarations.resolve_import(file, specifier)?;
    index.binding(target, name, Namespace::Exported)
}

fn type_name<'a>(index: &Index<'a>, file: &'a Path, name: &'a TSTypeName<'a>) -> Option<Key<'a>> {
    if let TSTypeName::IdentifierReference(id) = name {
        return index.resolve(file, id.name.as_str());
    }
    let TSTypeName::QualifiedName(access) = name else { return None };
    let TSTypeName::IdentifierReference(prefix) = &access.left else { return None };
    qualified(index, file, prefix.name.as_str(), access.right.name.as_str())
}

fn class_base<'a>(index: &Index<'a>, file: &'a Path, expr: &'a Expression<'a>) -> Option<Key<'a>> {
    if let Some(id) = expr.get_identifier_reference() {
        return index.resolve(file, id.name.as_str());
    }
    let Expression::StaticMemberExpression(access) = expr.get_inner_expression() else {
        return None;
    };
    let name = access.property.name.as_str();
    if let Some(id) = access.object.get_identifier_reference() {
        return qualified(index, file, id.name.as_str(), name);
    }
    let Expression::ImportExpression(import) = access.object.get_inner_expression() else {
        return None;
    };
    let target = index.arena.declarations.resolve_import(file, import_source(import)?)?;
    index.binding(target, name, Namespace::Exported)
}

fn reference<'a>(index: &Index<'a>, file: &'a Path, ty: &'a TSType<'a>) -> Option<Key<'a>> {
    let ty = ty.without_parenthesized();
    if let TSType::TSTypeReference(reference) = ty {
        return type_name(index, file, &reference.type_name);
    }
    let TSType::TSImportType(import) = ty else { return None };
    let path = index.arena.declarations.resolve_import(file, import.source.value.as_str())?;
    let qualifier = import.qualifier.as_ref()?;
    if let TSImportTypeQualifier::Identifier(id) = qualifier {
        return index.binding(path, id.name.as_str(), Namespace::Exported);
    }
    let TSImportTypeQualifier::QualifiedName(access) = qualifier else { return None };
    let TSImportTypeQualifier::Identifier(prefix) = &access.left else { return None };
    qualified(index, path, prefix.name.as_str(), access.right.name.as_str())
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Element,
    EventMap,
}

#[derive(Default)]
struct Members<'a> {
    visited: crate::Seen<(Key<'a>, Kind)>,
    attributes: BTreeMap<String, Option<Attribute>>,
    events: BTreeMap<String, Event>,
}

struct Scope<'i, 'a> {
    index: &'i Index<'a>,
    file: &'a Path,
    source: &'a str,
    lookup: TypeLookup<'a>,
    kind: Kind,
    remaining: usize,
}

// Derived members win, even when readonly or not representable in markup.
fn visit<'a>(
    members: &mut Members<'a>,
    index: &Index<'a>,
    (key, kind): (Key<'a>, Kind),
    depth: usize,
) {
    let Some(remaining) = depth.checked_sub(1) else { return };
    if !crate::record(&mut members.visited, (key, kind)) {
        return;
    }
    let (file, _, name) = key;
    let Some(module) = index.arena.modules.get(file) else { return };
    let scope = Scope {
        index,
        file,
        source: module.source,
        kind,
        remaining,
        lookup: TypeLookup::new(index.arena.declarations, file, &[]),
    };
    for stmt in index.definitions.get(&key).into_iter().flatten() {
        declaration(members, &scope, stmt);
    }
    if kind == Kind::Element
        && let Some(map) = index.resolve(file, &format!("{name}EventMap"))
    {
        visit(members, index, (map, Kind::EventMap), remaining);
    }
}

fn declaration<'a>(members: &mut Members<'a>, scope: &Scope<'_, 'a>, stmt: &'a Statement<'a>) {
    if let Some(interface) = interface_declaration(stmt) {
        signatures(members, scope, &interface.body.body);
        inherit(members, scope, interface.extends.iter().map(|base| &base.type_name));
    }
    if let Some((_, class)) = class_declaration(stmt) {
        class_members(members, scope, class);
    }
    if let Statement::TSTypeAliasDeclaration(alias) = stmt {
        alias_members(members, scope, &alias.type_annotation, scope.remaining);
    }
}

fn alias_members<'a>(
    members: &mut Members<'a>,
    scope: &Scope<'_, 'a>,
    ty: &'a TSType<'a>,
    depth: usize,
) {
    let ty = ty.without_parenthesized();
    if let TSType::TSTypeLiteral(literal) = ty {
        signatures(members, scope, &literal.members);
    } else if let Some(base) = reference(scope.index, scope.file, ty) {
        visit(members, scope.index, (base, scope.kind), depth);
    }
    let TSType::TSIntersectionType(intersection) = ty else { return };
    let Some(remaining) = depth.checked_sub(1) else { return };
    for part in &intersection.types {
        alias_members(members, scope, part, remaining);
    }
}

fn inherit<'a>(
    members: &mut Members<'a>,
    scope: &Scope<'_, 'a>,
    names: impl Iterator<Item = &'a TSTypeName<'a>>,
) {
    for base in names.filter_map(|name| type_name(scope.index, scope.file, name)) {
        visit(members, scope.index, (base, scope.kind), scope.remaining);
    }
}

fn public_instance(member: &ClassElement<'_>) -> bool {
    let access = match member {
        ClassElement::AccessorProperty(prop) => prop.accessibility,
        ClassElement::MethodDefinition(_) | ClassElement::PropertyDefinition(_) => {
            member.accessibility()
        }
        ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => return false,
    };
    !member.r#static()
        && !member.computed()
        && matches!(access, None | Some(TSAccessibility::Public))
}

fn class_members<'a>(members: &mut Members<'a>, scope: &Scope<'_, 'a>, class: &'a Class<'a>) {
    // Visit setter types first. A setter without an annotation inherits its getter's type.
    let public = class.body.body.iter().filter(|item| public_instance(item));
    let setters: crate::Seen<_> = public
        .clone()
        .filter(|item| item.method_definition_kind() == Some(MethodDefinitionKind::Set))
        .filter_map(ClassElement::static_name)
        .collect();
    for item in public.clone() {
        class_member(members, scope, item);
    }
    for (key, ty) in public.filter_map(getter) {
        let readonly = key.static_name().is_none_or(|name| !setters.contains(&name));
        field(members, scope, (key, ty), readonly);
    }
    if let Some(heritage) = &class.heritage
        && let Some(base) = class_base(scope.index, scope.file, &heritage.expression)
    {
        visit(members, scope.index, (base, scope.kind), scope.remaining);
    }
    inherit(members, scope, class.implements.iter().map(|base| &base.expression));
}

fn getter<'a>(member: &'a ClassElement<'a>) -> Option<(&'a PropertyKey<'a>, &'a TSType<'a>)> {
    let ClassElement::MethodDefinition(method) = member else { return None };
    if method.kind != MethodDefinitionKind::Get {
        return None;
    }
    Some((&method.key, &method.value.return_type.as_ref()?.type_annotation))
}

fn class_member<'a>(
    members: &mut Members<'a>,
    scope: &Scope<'_, 'a>,
    member: &'a ClassElement<'a>,
) {
    match member {
        ClassElement::PropertyDefinition(prop) if let Some(ty) = &prop.type_annotation => {
            field(members, scope, (&prop.key, &ty.type_annotation), prop.readonly);
        }
        ClassElement::AccessorProperty(prop) if let Some(ty) = &prop.type_annotation => {
            field(members, scope, (&prop.key, &ty.type_annotation), false);
        }
        ClassElement::MethodDefinition(method) => method_member(members, scope, method),
        ClassElement::StaticBlock(_)
        | ClassElement::PropertyDefinition(_)
        | ClassElement::AccessorProperty(_)
        | ClassElement::TSIndexSignature(_) => {}
    }
}

fn method_member<'a>(
    members: &mut Members<'a>,
    scope: &Scope<'_, 'a>,
    method: &'a MethodDefinition<'a>,
) {
    let function = &method.value;
    if method.kind == MethodDefinitionKind::Method
        && method.key.is_specific_static_name("addEventListener")
    {
        listener(members, scope, &function.params, function.type_parameters.as_deref());
        return;
    }
    if method.kind == MethodDefinitionKind::Set
        && let Some(ty) = function.params.items.first().and_then(|arg| arg.type_annotation.as_ref())
    {
        field(members, scope, (&method.key, &ty.type_annotation), false);
    }
}

fn signatures<'a>(members: &mut Members<'a>, scope: &Scope<'_, 'a>, items: &'a [TSSignature<'a>]) {
    for sig in items {
        signature(members, scope, sig);
    }
}

fn signature<'a>(members: &mut Members<'a>, scope: &Scope<'_, 'a>, sig: &'a TSSignature<'a>) {
    if let TSSignature::TSPropertySignature(prop) = sig
        && let Some(pair) = property(sig)
    {
        field(members, scope, pair, prop.readonly);
    } else if let TSSignature::TSMethodSignature(method) = sig
        && !method.computed
        && method.key.is_specific_static_name("addEventListener")
    {
        listener(members, scope, &method.params, method.type_parameters.as_deref());
    }
}

fn field<'a>(
    members: &mut Members<'a>,
    scope: &Scope<'_, 'a>,
    (key, ty): (&PropertyKey<'a>, &'a TSType<'a>),
    readonly: bool,
) {
    let Some(name) = key.static_name() else { return };
    match scope.kind {
        Kind::EventMap => event(members, scope, &name, ty),
        Kind::Element => {
            let hidden = readonly || key.is_private_identifier();
            let slot = members.attributes.entry(name.to_ascii_lowercase());
            slot.or_insert_with_key(|raw| attribute(scope, raw, ty, hidden));
        }
    }
}

fn attribute<'a>(
    scope: &Scope<'_, 'a>,
    raw: &str,
    ty: &'a TSType<'a>,
    hidden: bool,
) -> Option<Attribute> {
    if hidden {
        return None;
    }
    let ty =
        analyze_ast_in_arena(Some(&scope.index.arena), ty, scope.source, Some(&scope.lookup)).ty;
    if !matches!(
        ty.kind,
        ValueKind::String
            | ValueKind::Boolean
            | ValueKind::Number
            | ValueKind::Union(_)
            | ValueKind::Alias { .. }
    ) {
        return None;
    }
    Some(Attribute {
        name: raw.parse().ok()?,
        ty,
        dropped: None,
        default: None,
        description: None,
        deprecated: None,
    })
}

fn listener<'a>(
    members: &mut Members<'a>,
    scope: &Scope<'_, 'a>,
    params: &'a FormalParameters<'a>,
    generics: Option<&'a TSTypeParameterDeclaration<'a>>,
) {
    if let Some(TSType::TSTypeOperatorType(op)) =
        generics.and_then(|g| g.params.first()).and_then(|param| param.constraint.as_ref())
        && op.operator == TSTypeOperatorOperator::Keyof
        && let Some(map) = reference(scope.index, scope.file, &op.type_annotation)
    {
        visit(members, scope.index, (map, Kind::EventMap), scope.remaining);
    }
    let mut args =
        params.items.iter().map(|arg| arg.type_annotation.as_ref().map(|ann| &ann.type_annotation));
    if let Some(Some(TSType::TSLiteralType(lit))) = args.next()
        && let TSLiteral::StringLiteral(name) = &lit.literal
        && let Some(Some(TSType::TSFunctionType(listener))) = args.next()
        && let Some(arg) =
            listener.params.items.first().and_then(|arg| arg.type_annotation.as_ref())
    {
        event(members, scope, name.value.as_str(), &arg.type_annotation);
    }
}

fn event<'a>(members: &mut Members<'a>, scope: &Scope<'_, 'a>, name: &str, ty: &'a TSType<'a>) {
    members.events.entry(name.to_owned()).or_insert_with(|| Event {
        name: name.to_owned(),
        description: None,
        text: ty.span().source_text(scope.source).to_owned(),
        detail: detail(scope, ty).unwrap_or(Detail::JsOnly),
    });
}

fn detail<'a>(scope: &Scope<'_, 'a>, ty: &'a TSType<'a>) -> Option<Detail> {
    let detail = crate::model::from_manifest::custom_event_argument(ty)?;
    analyze_ast_in_arena(Some(&scope.index.arena), detail, scope.source, Some(&scope.lookup))
        .ty
        .kind
        .into_shape(None)
        .map(Detail::Mapped)
}

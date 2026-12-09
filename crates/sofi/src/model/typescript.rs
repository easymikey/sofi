//! Parses CEM `type.text` with SWC for single-pass model lowering.

use std::{
    borrow::Cow,
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use swc_common::{FileName, SourceMap, Span, Spanned};
use swc_ecma_ast::{
    Decl, EsVersion, Module, ModuleItem, Stmt, TsEntityName, TsFnOrConstructorType, TsFnParam,
    TsKeywordTypeKind, TsLit, TsType, TsTypeElement, TsTypeOperatorOp, TsTypeParamDecl, TsTypeRef,
    TsUnionOrIntersectionType,
};
use swc_ecma_parser::{Parser, StringInput, Syntax, TsSyntax, error::Error, lexer::Lexer};

use super::{
    Nullish, TypeCertainty, UnionMember, ValueKind, ValueType, value_type::analyze_ast_value,
};
use crate::{
    manifest::cem,
    manifest::declarations::{self, Argument, LookupOutcome, TypePrecedence},
};

/// A parsed TypeScript type paired with the exact source string its AST spans index into.
#[derive(Debug, Clone)]
pub(crate) struct ParsedType {
    pub(crate) ty: TsType,
    pub(crate) source: String,
}

/// Combined single-pass catamorphism result: modelled value type and expansion lattice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeAnalysis {
    pub(crate) ty: ValueType,
    pub(crate) lattice: TypeCertainty,
    pub(crate) is_fn_type: bool,
    pub(crate) is_never: bool,
}

/// Result of analyzing a manifest `TypeText` (and at most once its fallback).
pub(super) struct TypedAnalysis {
    pub(super) declared_ast: Option<ParsedType>,
    pub(super) effective: ValueType,
    pub(super) only_nullish: Option<Nullish>,
    pub(super) required_value: bool,
}

/// A persistent parent-linked lexical frame binding one type parameter name.
#[derive(Debug)]
pub(crate) struct Frame<'p> {
    pub(crate) name: &'p str,
    pub(crate) argument: Argument,
    pub(crate) parent: Option<&'p Frame<'p>>,
}

/// Where type names are looked up: a declaration file of the package, the
/// manifest's `type.references`, and lexical type parameter bindings.
#[derive(Debug)]
pub(crate) struct TypeLookup<'p> {
    declarations: &'p declarations::Declarations,
    file: Cow<'p, Path>,
    declaration_file: Option<PathBuf>,
    references: &'p [cem::Reference],
    /// The lookups that led here, when this scope reads an alias's body.
    chain: Option<&'p declarations::Chain<'p>>,
    range: LookupRange,
    frame: Option<&'p Frame<'p>>,
    class_bindings: Vec<(String, Argument)>,
}

/// How far a name the file does not import is looked up.
#[derive(Debug, Clone, Copy)]
enum LookupRange {
    /// Only the file and what it imports.
    File,
    /// Also every declaration of the package.
    Package,
}

impl<'p> TypeLookup<'p> {
    pub(crate) fn new(
        declarations: &'p declarations::Declarations,
        file: &Path,
        references: &'p [cem::Reference],
    ) -> Self {
        Self {
            declarations,
            file: Cow::Owned(file.to_path_buf()),
            declaration_file: None,
            references,
            chain: None,
            range: LookupRange::File,
            frame: None,
            class_bindings: Vec::new(),
        }
    }

    /// Also resolves type names in the declaration file defining `name`, when
    /// `self.file` re-exports `name` from a chunk that keeps field types private.
    pub(super) fn for_declaration(self, name: &str) -> Self {
        let declaration_file = self.declarations.declaration_file(&self.file, name);
        Self { declaration_file, ..self }
    }

    /// Binds class generic parameters (`<Value = unknown>`) from `class`'s
    /// declaration for lowering its attributes, fields, and events.
    pub(super) fn with_class_params(self, class: &str) -> Self {
        bind_class_scope(self, class)
    }

    /// This scope, also finding names declared anywhere in the package.
    pub(super) fn in_package(self) -> Self {
        Self { range: LookupRange::Package, ..self }
    }

    /// The scope of the body that the lookup `chain` found in `file`.
    pub(crate) fn in_lookup(
        declarations: &'p declarations::Declarations,
        file: &'p Path,
        chain: &'p declarations::Chain<'p>,
    ) -> Self {
        Self {
            declarations,
            file: Cow::Borrowed(file),
            declaration_file: None,
            references: &[],
            chain: Some(chain),
            range: LookupRange::File,
            frame: None,
            class_bindings: Vec::new(),
        }
    }

    /// Minimal lexical scope anchored at `file` for AST evaluation without a lookup chain.
    pub(super) fn at_file(declarations: &'p declarations::Declarations, file: &'p Path) -> Self {
        Self {
            declarations,
            file: Cow::Borrowed(file),
            declaration_file: None,
            references: &[],
            chain: None,
            range: LookupRange::File,
            frame: None,
            class_bindings: Vec::new(),
        }
    }

    pub(super) fn file(&self) -> &Path {
        &self.file
    }

    /// The file whose public exports a local manifest reference names.
    fn referenced_file(&self, name: &str) -> Option<PathBuf> {
        self.references
            .iter()
            .find(|reference| reference.name == name && reference.package.is_none())
            .and_then(|reference| reference.module.as_deref())
            .map(|module| self.declarations.entry(module))
    }

    pub(crate) fn frame(&self) -> Option<&'p Frame<'p>> {
        self.frame
    }

    pub(crate) fn with_frame<'a>(&'a self, frame: &'a Frame<'a>) -> TypeLookup<'a> {
        TypeLookup {
            declarations: self.declarations,
            file: Cow::Borrowed(&self.file),
            declaration_file: self.declaration_file.clone(),
            references: self.references,
            chain: self.chain,
            range: self.range,
            frame: Some(frame),
            class_bindings: self.class_bindings.clone(),
        }
    }

    pub(super) fn declarations(&self) -> &'p declarations::Declarations {
        self.declarations
    }

    pub(super) fn has_class_bindings(&self) -> bool {
        !self.class_bindings.is_empty()
    }

    pub(super) fn bound(&self, reference: &TsTypeRef) -> Option<&Argument> {
        match (&reference.type_name, &reference.type_params) {
            (TsEntityName::Ident(name), None) => self.bound_name(&name.sym),
            _ => None,
        }
    }

    pub(super) fn bound_name(&self, name: &str) -> Option<&Argument> {
        core::iter::successors(self.frame, |frame| frame.parent)
            .find(|frame| frame.name == name)
            .map(|frame| &frame.argument)
            .or_else(|| self.class_bindings.iter().rfind(|(n, _)| n == name).map(|(_, arg)| arg))
    }

    pub(crate) fn argument_ast(&self, ty: &TsType, source: &str) -> Argument {
        build_argument(self, ty, source)
    }

    pub(crate) fn definition_scope<'a>(
        &'a self,
        link: &'a declarations::Chain<'a>,
    ) -> TypeLookup<'a> {
        TypeLookup::in_lookup(self.declarations, link.file, link)
    }

    pub(super) fn lookup_analysis(&self, name: &str, arguments: &[Argument]) -> LookupOutcome {
        lookup_in_scope(self, name, arguments)
    }

    pub(super) fn resolve_type_ast_with_packages(
        &self,
        name: &str,
        packages: &[&Path],
    ) -> Option<declarations::ResolvedAstTarget<'p>> {
        resolve_ast_for(
            self,
            name,
            (declarations::Namespace::Lexical, declarations::Namespace::Exported),
            packages,
        )
    }

    pub(super) fn resolve_value_ast_with_packages(
        &self,
        name: &str,
        packages: &[&Path],
    ) -> Option<declarations::ResolvedAstTarget<'p>> {
        resolve_ast_for(
            self,
            name,
            (declarations::Namespace::ValueLexical, declarations::Namespace::ValueExported),
            packages,
        )
    }

    pub(super) fn chain_packages(&self) -> Vec<&'p Path> {
        chain_packages_of(self.declarations, &self.file, self.chain)
    }

    pub(super) fn declares(&self, name: &str) -> bool {
        self.referenced_file(name)
            .map(|file| self.declarations.declares_exported(&file, name, self.chain))
            .unwrap_or_else(|| self.declares_local(name))
    }

    fn declares_local(&self, name: &str) -> bool {
        self.declarations.declares(&self.file, name, self.chain)
            || self
                .declaration_file
                .as_deref()
                .is_some_and(|file| self.declarations.declares(file, name, self.chain))
            || self
                .declarations
                .is_package_own(&self.file)
                .then(|| self.declarations.package_entry())
                .flatten()
                .filter(|entry| *entry != &*self.file)
                .is_some_and(|entry| self.declarations.declares_exported(entry, name, self.chain))
    }
}

fn bind_class_scope<'p>(scope: TypeLookup<'p>, class: &str) -> TypeLookup<'p> {
    let found = find_class_scope(&scope, class);
    let Some((decl_file, params, decl_source)) = found else {
        return scope;
    };
    let decl_scope = TypeLookup::new(scope.declarations, decl_file, scope.references);
    let class_bindings = bind_class_defaults(&decl_scope, params, decl_source);
    TypeLookup { class_bindings, ..scope }
}

fn find_class_scope<'a>(
    scope: &'a TypeLookup<'a>,
    class: &str,
) -> Option<(&'a Path, &'a [declarations::Param], &'a str)> {
    let decl = scope.declarations;
    decl.class_type_scope(&scope.file, class)
        .or_else(|| class_scope_in(decl, scope.declaration_file.as_deref(), class))
        .or_else(|| class_scope_in(decl, decl.package_entry(), class))
}

fn class_scope_in<'a>(
    declarations: &'a declarations::Declarations,
    file: Option<&'a Path>,
    class: &str,
) -> Option<(&'a Path, &'a [declarations::Param], &'a str)> {
    declarations.class_type_scope(file?, class)
}

fn chain_packages_of<'p>(
    declarations: &'p declarations::Declarations,
    file: &Path,
    chain: Option<&declarations::Chain<'_>>,
) -> Vec<&'p Path> {
    let from_chain = core::iter::successors(chain, |node| node.parent)
        .filter_map(|step| declarations.dependency_package(step.file));
    let from_file = declarations.dependency_package(file);
    let set: BTreeSet<&'p Path> = from_chain.chain(from_file).collect();
    set.into_iter().collect()
}

fn resolve_ast_for<'p>(
    scope: &TypeLookup<'p>,
    name: &str,
    (lexical, exported): (declarations::Namespace, declarations::Namespace),
    packages: &[&Path],
) -> Option<declarations::ResolvedAstTarget<'p>> {
    resolve_referenced_ast(scope, name, exported, packages)
        .or_else(|| resolve_ast_in_files(scope, name, (lexical, exported), packages))
}

fn resolve_referenced_ast<'p>(
    scope: &TypeLookup<'p>,
    name: &str,
    exported: declarations::Namespace,
    packages: &[&Path],
) -> Option<declarations::ResolvedAstTarget<'p>> {
    let file = scope.referenced_file(name)?;
    let link = declarations::Chain {
        file: &file,
        name,
        arguments: &[],
        parent: scope.chain,
        namespace: exported,
    };
    scope.declarations.resolve_ast_with_packages(&link, packages)
}

fn resolve_ast_in_files<'p>(
    scope: &TypeLookup<'p>,
    name: &str,
    (lexical, exported): (declarations::Namespace, declarations::Namespace),
    packages: &[&Path],
) -> Option<declarations::ResolvedAstTarget<'p>> {
    let local = declarations::Chain {
        file: &scope.file,
        name,
        arguments: &[],
        parent: scope.chain,
        namespace: lexical,
    };
    let in_entry = scope
        .declarations
        .package_entry()
        .filter(|entry| *entry != &*scope.file && scope.declarations.is_package_own(&scope.file));
    resolve_chain_in(
        scope.declarations,
        (&local, packages),
        (scope.declaration_file.as_deref(), in_entry, exported),
    )
    .or_else(|| resolve_package_declared_ast(scope, name, lexical, packages))
}

fn resolve_chain_in<'p>(
    declarations: &'p declarations::Declarations,
    (local, packages): (&declarations::Chain<'_>, &[&Path]),
    (chunk, entry, exported): (Option<&Path>, Option<&Path>, declarations::Namespace),
) -> Option<declarations::ResolvedAstTarget<'p>> {
    declarations
        .resolve_ast_with_packages(local, packages)
        .or_else(|| {
            declarations.resolve_ast_with_packages(
                &declarations::Chain { file: chunk?, ..*local },
                packages,
            )
        })
        .or_else(|| {
            declarations.resolve_ast_with_packages(
                &declarations::Chain { file: entry?, namespace: exported, ..*local },
                packages,
            )
        })
}

fn resolve_package_declared_ast<'p>(
    scope: &TypeLookup<'p>,
    name: &str,
    lexical: declarations::Namespace,
    packages: &[&Path],
) -> Option<declarations::ResolvedAstTarget<'p>> {
    match scope.range {
        LookupRange::Package => scope.declarations.resolve_declared_ast_with_packages(
            name,
            (lexical, scope.chain),
            packages,
        ),
        LookupRange::File => None,
    }
}

fn bind_class_defaults(
    base_scope: &TypeLookup<'_>,
    params: &[declarations::Param],
    decl_source: &str,
) -> Vec<(String, Argument)> {
    params.iter().fold(Vec::new(), |mut bound, param| {
        let mut current = TypeLookup {
            declarations: base_scope.declarations,
            file: Cow::Borrowed(&base_scope.file),
            declaration_file: base_scope.declaration_file.clone(),
            references: base_scope.references,
            chain: base_scope.chain,
            range: base_scope.range,
            frame: base_scope.frame,
            class_bindings: bound.clone(),
        };
        let arg = param
            .default
            .as_deref()
            .map(|default| current.argument_ast(default, decl_source))
            .unwrap_or_else(unknown_argument);
        current.class_bindings.clear();
        #[expect(
            clippy::disallowed_methods,
            reason = "collect sequential class generic defaults one by one while scoping earlier defaults"
        )]
        bound.push((param.name.clone(), arg));
        bound
    })
}

fn unknown_argument() -> Argument {
    Argument {
        text: "unknown".to_owned(),
        ty: ValueType { kind: ValueKind::Unknown("unknown".to_owned()), nullish: Nullish::Neither },
        lattice: TypeCertainty::OPAQUE_OR_ANY,
        is_fn_type: false,
        is_never: false,
        prec: TypePrecedence::Atomic,
    }
}

fn build_argument(scope: &TypeLookup<'_>, ty: &TsType, source: &str) -> Argument {
    if let Some(bound) = unparen_bound(ty, scope) {
        return bound.clone();
    }
    let analysis = analyze_ast(ty, source, Some(scope));
    let text = render_type(ty, source, Some(scope));
    let prec = precedence_of(ty, Some(scope));
    Argument {
        text,
        ty: analysis.ty,
        lattice: analysis.lattice,
        is_fn_type: analysis.is_fn_type,
        is_never: analysis.is_never,
        prec,
    }
}

fn lookup_in_scope(scope: &TypeLookup<'_>, name: &str, arguments: &[Argument]) -> LookupOutcome {
    let referenced = scope.referenced_file(name);
    let file = referenced.as_deref().unwrap_or(&scope.file);
    let link = declarations::Chain {
        file,
        name,
        arguments,
        parent: scope.chain,
        namespace: declarations::Namespace::Lexical,
    };
    if referenced.is_some() {
        return scope.declarations.lookup_exported_analysis(&link, scope);
    }
    let outcome = match scope.declarations.lookup_analysis(&link, scope) {
        LookupOutcome::Unresolved => lookup_in_declaration_file(scope, &link),
        outcome @ (LookupOutcome::Resolved { .. } | LookupOutcome::OpaqueOrCutoff) => outcome,
    };
    let outcome = match outcome {
        LookupOutcome::Unresolved => lookup_in_package_entry(scope, &link),
        other @ (LookupOutcome::Resolved { .. } | LookupOutcome::OpaqueOrCutoff) => other,
    };
    match (outcome, scope.range) {
        (LookupOutcome::Unresolved, LookupRange::Package) => {
            scope.declarations.lookup_declared_analysis(&link, scope)
        }
        (outcome, _) => outcome,
    }
}

fn lookup_in_package_entry(
    scope: &TypeLookup<'_>,
    link: &declarations::Chain<'_>,
) -> LookupOutcome {
    let Some(entry) = scope
        .declarations
        .package_entry()
        .filter(|entry| *entry != &*scope.file && scope.declarations.is_package_own(&scope.file))
    else {
        return LookupOutcome::Unresolved;
    };
    let next = declarations::Chain {
        file: entry,
        name: link.name,
        arguments: link.arguments,
        parent: link.parent,
        namespace: declarations::Namespace::Exported,
    };
    scope.declarations.lookup_analysis(&next, scope)
}

fn lookup_in_declaration_file(
    scope: &TypeLookup<'_>,
    link: &declarations::Chain<'_>,
) -> LookupOutcome {
    let Some(file) = scope.declaration_file.as_deref() else {
        return LookupOutcome::Unresolved;
    };
    let next = declarations::Chain {
        file,
        name: link.name,
        arguments: link.arguments,
        parent: link.parent,
        namespace: link.namespace,
    };
    scope.declarations.lookup_analysis(&next, scope)
}

fn unparen_bound<'a>(ty: &TsType, scope: &'a TypeLookup<'_>) -> Option<&'a Argument> {
    let TsType::TsTypeRef(reference) = unparen(ty) else { return None };
    scope.bound(reference)
}

#[derive(Clone, Copy)]
enum ParentContext {
    Loose,
    Union,
    Intersection,
    Tight,
}

struct Shadow<'a> {
    name: &'a str,
    parent: Option<&'a Shadow<'a>>,
}

impl Shadow<'_> {
    fn contains(shadow: Option<&Self>, name: &str) -> bool {
        core::iter::successors(shadow, |node| node.parent).any(|node| node.name == name)
    }
}

struct RenderCtx<'a, 'p> {
    scope: &'a TypeLookup<'p>,
    edits: Vec<(usize, usize, String)>,
}

fn visit_type(
    ctx: &mut RenderCtx<'_, '_>,
    ty: &TsType,
    parent: ParentContext,
    shadow: Option<&Shadow<'_>>,
) {
    match ty {
        TsType::TsTypeRef(reference) => visit_ref(ctx, reference, parent, shadow),
        TsType::TsArrayType(array) => {
            visit_type(ctx, &array.elem_type, ParentContext::Tight, shadow);
        }
        TsType::TsOptionalType(opt) => visit_type(ctx, &opt.type_ann, ParentContext::Tight, shadow),
        TsType::TsRestType(rest) => visit_type(ctx, &rest.type_ann, ParentContext::Tight, shadow),
        TsType::TsParenthesizedType(p) => {
            visit_type(ctx, &p.type_ann, ParentContext::Loose, shadow);
        }
        TsType::TsTypeOperator(op) => visit_type(ctx, &op.type_ann, ParentContext::Tight, shadow),
        TsType::TsUnionOrIntersectionType(ui) => visit_union_or_intersection(ctx, ui, shadow),
        TsType::TsTupleType(tuple) => visit_tuple(ctx, &tuple.elem_types, shadow),
        TsType::TsConditionalType(cond) => visit_conditional(ctx, cond, shadow),
        TsType::TsIndexedAccessType(access) => visit_indexed(ctx, access, shadow),
        TsType::TsTypeLit(lit) => visit_type_lit(ctx, &lit.members, shadow),
        TsType::TsFnOrConstructorType(f) => visit_fn_or_ctor(ctx, f, shadow),
        TsType::TsMappedType(mapped) => visit_mapped(ctx, mapped, shadow),
        TsType::TsLitType(lit) => visit_lit(ctx, lit, shadow),
        TsType::TsTypePredicate(pred) => visit_opt_ann(ctx, pred.type_ann.as_deref(), shadow),
        TsType::TsTypeQuery(query) => visit_type_args(ctx, query.type_args.as_deref(), shadow),
        TsType::TsImportType(imp) => visit_type_args(ctx, imp.type_args.as_deref(), shadow),
        TsType::TsKeywordType(_) | TsType::TsThisType(_) | TsType::TsInferType(_) => {}
    }
}

fn visit_ref(
    ctx: &mut RenderCtx<'_, '_>,
    reference: &TsTypeRef,
    parent: ParentContext,
    shadow: Option<&Shadow<'_>>,
) {
    if let Some(arg) = bound_unshadowed(ctx.scope, reference, shadow) {
        let text = wrap_if_needed(&arg.text, arg.prec, parent);
        push_edit(ctx, reference.span(), text);
        return;
    }
    visit_type_args(ctx, reference.type_params.as_deref(), shadow);
}

fn bound_unshadowed<'a>(
    scope: &'a TypeLookup<'_>,
    reference: &TsTypeRef,
    shadow: Option<&Shadow<'_>>,
) -> Option<&'a Argument> {
    let (TsEntityName::Ident(id), None) = (&reference.type_name, &reference.type_params) else {
        return None;
    };
    (!Shadow::contains(shadow, &id.sym)).then(|| scope.bound_name(&id.sym)).flatten()
}

fn visit_tuple(
    ctx: &mut RenderCtx<'_, '_>,
    elements: &[swc_ecma_ast::TsTupleElement],
    shadow: Option<&Shadow<'_>>,
) {
    for elem in elements {
        visit_type(ctx, &elem.ty, ParentContext::Loose, shadow);
    }
}

fn visit_indexed(
    ctx: &mut RenderCtx<'_, '_>,
    access: &swc_ecma_ast::TsIndexedAccessType,
    shadow: Option<&Shadow<'_>>,
) {
    visit_type(ctx, &access.obj_type, ParentContext::Tight, shadow);
    visit_type(ctx, &access.index_type, ParentContext::Loose, shadow);
}

fn visit_lit(
    ctx: &mut RenderCtx<'_, '_>,
    lit: &swc_ecma_ast::TsLitType,
    shadow: Option<&Shadow<'_>>,
) {
    if let TsLit::Tpl(tpl) = &lit.lit {
        tpl.types.iter().for_each(|part| visit_type(ctx, part, ParentContext::Loose, shadow));
    }
}

fn visit_opt_ann(
    ctx: &mut RenderCtx<'_, '_>,
    ann: Option<&swc_ecma_ast::TsTypeAnn>,
    shadow: Option<&Shadow<'_>>,
) {
    if let Some(ann) = ann {
        visit_type(ctx, &ann.type_ann, ParentContext::Loose, shadow);
    }
}

fn visit_opt_ty(ctx: &mut RenderCtx<'_, '_>, ty: Option<&TsType>, shadow: Option<&Shadow<'_>>) {
    if let Some(ty) = ty {
        visit_type(ctx, ty, ParentContext::Loose, shadow);
    }
}

fn visit_union_or_intersection(
    ctx: &mut RenderCtx<'_, '_>,
    ui: &TsUnionOrIntersectionType,
    shadow: Option<&Shadow<'_>>,
) {
    let (types, parent) = match ui {
        TsUnionOrIntersectionType::TsUnionType(u) => (&u.types, ParentContext::Union),
        TsUnionOrIntersectionType::TsIntersectionType(i) => (&i.types, ParentContext::Intersection),
    };
    for member in types {
        visit_type(ctx, member, parent, shadow);
    }
}

fn visit_conditional(
    ctx: &mut RenderCtx<'_, '_>,
    cond: &swc_ecma_ast::TsConditionalType,
    shadow: Option<&Shadow<'_>>,
) {
    visit_type(ctx, &cond.check_type, ParentContext::Tight, shadow);
    visit_type(ctx, &cond.extends_type, ParentContext::Tight, shadow);
    visit_type(ctx, &cond.true_type, ParentContext::Loose, shadow);
    visit_type(ctx, &cond.false_type, ParentContext::Loose, shadow);
}

fn visit_type_args(
    ctx: &mut RenderCtx<'_, '_>,
    args: Option<&swc_ecma_ast::TsTypeParamInstantiation>,
    shadow: Option<&Shadow<'_>>,
) {
    args.into_iter()
        .flat_map(|a| &a.params)
        .for_each(|arg| visit_type(ctx, arg, ParentContext::Loose, shadow));
}

fn visit_type_lit(
    ctx: &mut RenderCtx<'_, '_>,
    members: &[TsTypeElement],
    shadow: Option<&Shadow<'_>>,
) {
    for member in members {
        visit_type_element(ctx, member, shadow);
    }
}

fn visit_type_element(
    ctx: &mut RenderCtx<'_, '_>,
    member: &TsTypeElement,
    shadow: Option<&Shadow<'_>>,
) {
    match member {
        TsTypeElement::TsPropertySignature(p) => visit_opt_ann(ctx, p.type_ann.as_deref(), shadow),
        TsTypeElement::TsMethodSignature(m) => {
            visit_with_params(
                ctx,
                m.type_params.as_deref(),
                (&m.params, m.type_ann.as_deref()),
                shadow,
            );
        }
        TsTypeElement::TsGetterSignature(g) => visit_opt_ann(ctx, g.type_ann.as_deref(), shadow),
        TsTypeElement::TsSetterSignature(s) => visit_fn_param(ctx, &s.param, shadow),
        TsTypeElement::TsIndexSignature(ix) => visit_index_sig(ctx, ix, shadow),
        TsTypeElement::TsCallSignatureDecl(c) => {
            visit_with_params(
                ctx,
                c.type_params.as_deref(),
                (&c.params, c.type_ann.as_deref()),
                shadow,
            );
        }
        TsTypeElement::TsConstructSignatureDecl(c) => {
            visit_with_params(
                ctx,
                c.type_params.as_deref(),
                (&c.params, c.type_ann.as_deref()),
                shadow,
            );
        }
    }
}

fn visit_index_sig(
    ctx: &mut RenderCtx<'_, '_>,
    ix: &swc_ecma_ast::TsIndexSignature,
    shadow: Option<&Shadow<'_>>,
) {
    ix.params.iter().for_each(|p| visit_fn_param(ctx, p, shadow));
    visit_opt_ann(ctx, ix.type_ann.as_deref(), shadow);
}

fn visit_fn_or_ctor(
    ctx: &mut RenderCtx<'_, '_>,
    fn_or_ctor: &TsFnOrConstructorType,
    shadow: Option<&Shadow<'_>>,
) {
    match fn_or_ctor {
        TsFnOrConstructorType::TsFnType(f) => {
            visit_with_params(
                ctx,
                f.type_params.as_deref(),
                (&f.params, Some(&f.type_ann)),
                shadow,
            );
        }
        TsFnOrConstructorType::TsConstructorType(c) => {
            visit_with_params(
                ctx,
                c.type_params.as_deref(),
                (&c.params, Some(&c.type_ann)),
                shadow,
            );
        }
    }
}

fn visit_with_params(
    ctx: &mut RenderCtx<'_, '_>,
    type_params: Option<&TsTypeParamDecl>,
    (params, return_type): (&[TsFnParam], Option<&swc_ecma_ast::TsTypeAnn>),
    shadow: Option<&Shadow<'_>>,
) {
    with_shadow_params(type_params, 0, shadow, &mut |inner| {
        visit_fn_params(ctx, params, inner);
        visit_opt_ann(ctx, return_type, inner);
    });
}

fn visit_fn_params(ctx: &mut RenderCtx<'_, '_>, params: &[TsFnParam], shadow: Option<&Shadow<'_>>) {
    for p in params {
        visit_fn_param(ctx, p, shadow);
    }
}

fn visit_mapped(
    ctx: &mut RenderCtx<'_, '_>,
    mapped: &swc_ecma_ast::TsMappedType,
    shadow: Option<&Shadow<'_>>,
) {
    visit_opt_ty(ctx, mapped.type_param.constraint.as_deref(), shadow);
    let next = Shadow { name: &mapped.type_param.name.sym, parent: shadow };
    visit_opt_ty(ctx, mapped.name_type.as_deref(), Some(&next));
    visit_opt_ty(ctx, mapped.type_ann.as_deref(), Some(&next));
}

fn visit_fn_param(ctx: &mut RenderCtx<'_, '_>, param: &TsFnParam, shadow: Option<&Shadow<'_>>) {
    let ann = match param {
        TsFnParam::Ident(id) => id.type_ann.as_deref(),
        TsFnParam::Array(arr) => arr.type_ann.as_deref(),
        TsFnParam::Rest(rest) => rest.type_ann.as_deref(),
        TsFnParam::Object(obj) => obj.type_ann.as_deref(),
    };
    visit_opt_ann(ctx, ann, shadow);
}

fn push_edit(ctx: &mut RenderCtx<'_, '_>, span: Span, text: String) {
    let Some((lo, hi)) = span_offsets(span) else { return };
    #[expect(
        clippy::disallowed_methods,
        reason = "collect AST span substitutions in source order before splicing"
    )]
    ctx.edits.push((lo, hi, text));
}

fn with_shadow_params(
    type_params: Option<&TsTypeParamDecl>,
    index: usize,
    shadow: Option<&Shadow<'_>>,
    f: &mut impl FnMut(Option<&Shadow<'_>>),
) {
    let Some(param) = type_params.and_then(|tp| tp.params.get(index)) else {
        f(shadow);
        return;
    };
    let next = Shadow { name: &param.name.sym, parent: shadow };
    with_shadow_params(type_params, index + 1, Some(&next), f);
}

fn wrap_if_needed(text: &str, prec: TypePrecedence, parent: ParentContext) -> String {
    let needs = match parent {
        ParentContext::Loose => false,
        ParentContext::Union => prec == TypePrecedence::Low,
        ParentContext::Intersection => matches!(prec, TypePrecedence::Union | TypePrecedence::Low),
        ParentContext::Tight => prec != TypePrecedence::Atomic,
    };
    if needs { format!("({text})") } else { text.to_owned() }
}

fn precedence_of(ty: &TsType, scope: Option<&TypeLookup<'_>>) -> TypePrecedence {
    match ty {
        TsType::TsTypeRef(reference) => scope
            .and_then(|s| s.bound(reference))
            .map(|arg| arg.prec)
            .unwrap_or(TypePrecedence::Atomic),
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(_)) => {
            TypePrecedence::Union
        }
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsIntersectionType(_)) => {
            TypePrecedence::Intersection
        }
        TsType::TsFnOrConstructorType(_)
        | TsType::TsConditionalType(_)
        | TsType::TsTypeOperator(_) => TypePrecedence::Low,
        TsType::TsParenthesizedType(_)
        | TsType::TsKeywordType(_)
        | TsType::TsLitType(_)
        | TsType::TsArrayType(_)
        | TsType::TsTupleType(_)
        | TsType::TsTypeLit(_)
        | TsType::TsThisType(_)
        | TsType::TsTypeQuery(_)
        | TsType::TsOptionalType(_)
        | TsType::TsRestType(_)
        | TsType::TsInferType(_)
        | TsType::TsIndexedAccessType(_)
        | TsType::TsMappedType(_)
        | TsType::TsTypePredicate(_)
        | TsType::TsImportType(_) => TypePrecedence::Atomic,
    }
}

/// Renders `ty` with lexical type parameter substitutions applied only to actual `TsTypeRef` nodes.
pub(super) fn render_type(ty: &TsType, source: &str, scope: Option<&TypeLookup<'_>>) -> String {
    let Some(scope) = scope.filter(|s| s.frame.is_some() || s.has_class_bindings()) else {
        return text_of(ty, source).to_owned();
    };
    let mut ctx = RenderCtx { scope, edits: Vec::new() };
    visit_type(&mut ctx, ty, ParentContext::Loose, None);
    splice_edits(source, ty.span(), ctx.edits)
}

fn splice_edits(source: &str, span: Span, mut edits: Vec<(usize, usize, String)>) -> String {
    let Some((start, end)) = span_offsets(span) else {
        return String::new();
    };
    if edits.is_empty() {
        return source.get(start..end).unwrap_or_default().to_owned();
    }
    edits.sort_by_key(|(lo, ..)| *lo);
    let mut cursor = start;
    let body: String = edits
        .into_iter()
        .filter_map(|edit| take_edit(source, &mut cursor, end, edit))
        .flatten()
        .collect();
    format!("{body}{}", source.get(cursor..end).unwrap_or_default())
}

fn take_edit<'s>(
    source: &'s str,
    cursor: &mut usize,
    end: usize,
    (lo, hi, replacement): (usize, usize, String),
) -> Option<[Cow<'s, str>; 2]> {
    (lo >= *cursor && hi <= end && lo <= hi).then(|| {
        let prefix = source.get(*cursor..lo).unwrap_or_default();
        *cursor = hi;
        [Cow::Borrowed(prefix), Cow::Owned(replacement)]
    })
}

fn span_offsets(span: Span) -> Option<(usize, usize)> {
    let lo = usize::try_from(span.lo.0.checked_sub(1)?).ok()?;
    let hi = usize::try_from(span.hi.0.checked_sub(1)?).ok()?;
    Some((lo, hi))
}

/// Facts a lowering step needs about one union arm. Structured shapes use the SWC node.
#[derive(Debug, PartialEq)]
pub(super) enum Arm<'s> {
    String,
    Number,
    Boolean,
    Null,
    Undefined,
    StringLiteral(&'s swc_ecma_ast::Str),
    NumberLiteral(f64),
    Reference(&'s str),
    Other,
}

pub(super) const PREFIX: &str = "type __T = ";

/// Parses TypeScript type text into an AST + source pair once.
pub(crate) fn parse_type_ast(text: &str) -> Option<ParsedType> {
    let source = format!("{PREFIX}{text};");
    let ty = parse_alias(&source).or_else(|| parse_alias(&function_as_name(&source)))?;
    Some(ParsedType { ty: *ty, source })
}

/// Analyzes TypeScript type text in a single pass, returning both modelled type and lattice.
pub(crate) fn analyze_type(text: &str, scope: Option<&TypeLookup<'_>>) -> TypeAnalysis {
    parse_type_ast(text)
        .map(|ast| analyze_ast(&ast.ty, &ast.source, scope))
        .unwrap_or_else(|| unparsed_analysis(text))
}

pub(crate) fn analyze_ast(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    analyze_ast_value(ty, source, scope)
}

fn unparsed_analysis(text: &str) -> TypeAnalysis {
    let trimmed = text.trim();
    let lattice =
        if trimmed.is_empty() { TypeCertainty::UNRESOLVED } else { TypeCertainty::OPAQUE_OR_ANY };
    TypeAnalysis {
        ty: ValueType { kind: ValueKind::Unknown(trimmed.to_owned()), nullish: Nullish::Neither },
        lattice,
        is_fn_type: false,
        is_never: false,
    }
}

/// Parses TypeScript type text such as `'a' | 'b' | undefined`.
#[cfg(test)]
pub(crate) fn parse_type(text: &str) -> ValueType {
    parse_in(text, None)
}

/// Parses type text, resolving names through `scope`.
#[cfg(test)]
pub(crate) fn parse_in(text: &str, scope: Option<&TypeLookup<'_>>) -> ValueType {
    analyze_type(text, scope).ty
}

/// Single-pass analysis of a manifest `TypeText` (and at most once its fallback).
pub(super) fn parse_typed_analysis(
    ty: &cem::TypeText,
    scope: Option<&TypeLookup<'_>>,
) -> TypedAnalysis {
    let declared_ast = parse_type_ast(&ty.text);
    let parsed = declared_ast
        .as_ref()
        .map(|ast| analyze_ast(&ast.ty, &ast.source, scope))
        .unwrap_or_else(|| unparsed_analysis(&ty.text));
    let declared_only = (parsed.lattice.is_only_nullish() && parsed.ty.nullish != Nullish::Neither)
        .then_some(parsed.ty.nullish);
    let fallback = ty
        .fallback
        .as_deref()
        .filter(|_| parsed.ty.kind.is_unknown())
        .map(|fb| analyze_type(fb, scope));
    let Some(resolved) = fallback else {
        let required_value = is_required_value(&parsed.ty, parsed.lattice, None);
        return TypedAnalysis {
            declared_ast,
            effective: parsed.ty,
            only_nullish: declared_only,
            required_value,
        };
    };
    let nullish = parsed.ty.nullish.union(resolved.ty.nullish);
    let fallback_only = (resolved.lattice.is_only_nullish()
        && resolved.ty.nullish != Nullish::Neither
        && parsed.lattice.permits_fallback())
    .then_some(nullish);
    let kind = if resolved.ty.kind.is_unknown() { parsed.ty.kind } else { resolved.ty.kind };
    let effective = ValueType { kind, nullish };
    let required_value = is_required_value(&effective, parsed.lattice, Some(resolved.lattice));
    TypedAnalysis {
        declared_ast,
        effective,
        only_nullish: declared_only.or(fallback_only),
        required_value,
    }
}

fn is_required_value(
    effective: &ValueType,
    declared: TypeCertainty,
    fallback: Option<TypeCertainty>,
) -> bool {
    if effective.nullish != Nullish::Neither
        || !matches!(effective.kind, ValueKind::Unknown(_) | ValueKind::JsOnly(_))
    {
        return false;
    }
    declared.is_strictly_concrete()
        || (declared.permits_fallback()
            && declared.has_unresolved
            && fallback.is_some_and(TypeCertainty::is_strictly_concrete))
}

/// The aliased type when `source` is exactly one `type` alias that parses
/// without errors.
pub(super) fn parse_alias(source: &str) -> Option<Box<TsType>> {
    let (module, errors) = parse_module(source, false)?;
    if !errors.is_empty() {
        return None;
    }
    match <[ModuleItem; 1]>::try_from(module.body) {
        Ok([ModuleItem::Stmt(Stmt::Decl(Decl::TsTypeAlias(alias)))]) => Some(alias.type_ann),
        _ => None,
    }
}

/// The module `source` parses to (a declaration file when `dts`) and the
/// errors the parser recovered from; `None` when it does not parse. Spans
/// start at position 1: the map is fresh.
pub(crate) fn parse_module(source: &str, dts: bool) -> Option<(Module, Vec<Error>)> {
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Anon.into(), source.to_owned());
    let lexer = Lexer::new(
        Syntax::Typescript(TsSyntax { dts, ..TsSyntax::default() }),
        EsVersion::default(),
        StringInput::from(&*file),
        None,
    );
    let parser = &mut Parser::new_from(lexer);
    let module = parser.parse_module().ok()?;
    Some((module, parser.take_errors()))
}

/// `source` with every word `function` outside `'`, `"`, or `` ` `` string
/// literals replaced by `__func__` of equal byte length so spans stay exact.
pub(super) fn function_as_name(source: &str) -> String {
    let mut pos = 0usize;
    core::iter::from_fn(move || next_function_segment(source, &mut pos)).collect()
}

fn next_function_segment<'s>(source: &'s str, pos: &mut usize) -> Option<Cow<'s, str>> {
    let rest = source.get(*pos..).filter(|s| !s.is_empty())?;
    let Some(delim) = rest.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')) else {
        let end = rest.find(['\'', '"', '`']).unwrap_or(rest.len());
        *pos += end;
        return Some(Cow::Owned(function_words_renamed(rest.get(..end).unwrap_or_default())));
    };
    let head = delim.len_utf8();
    let end = head + closing_quote(rest.get(head..).unwrap_or_default(), delim);
    *pos += end;
    Some(Cow::Borrowed(rest.get(..end).unwrap_or_default()))
}

fn closing_quote(rest: &str, delim: char) -> usize {
    rest.char_indices()
        .try_fold(false, |escaped, (i, c)| match (escaped, c) {
            (false, '\\') => core::ops::ControlFlow::Continue(true),
            (false, c) if c == delim => core::ops::ControlFlow::Break(i + c.len_utf8()),
            _ => core::ops::ControlFlow::Continue(false),
        })
        .break_value()
        .unwrap_or(rest.len())
}

/// `text` with each whole word `function` replaced by `__func__`.
pub(super) fn function_words_renamed(text: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let end = |at: usize| at + "function".len();
    let mut last = 0usize;
    let prefix: String = text
        .match_indices("function")
        .map(|(at, _)| at)
        .filter(|&at| {
            !text.get(..at).unwrap_or_default().ends_with(word)
                && !text.get(end(at)..).unwrap_or_default().starts_with(word)
        })
        .flat_map(|at| {
            let slice = text.get(last..at).unwrap_or_default();
            last = end(at);
            [slice, "__func__"]
        })
        .collect();
    format!("{prefix}{}", text.get(last..).unwrap_or_default())
}

/// The members of union `ty`, or `ty` itself when it is not a union.
pub(super) fn union_members(ty: &TsType) -> Vec<&TsType> {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(union)) = ty {
        union.types.iter().map(|member| &**member).collect()
    } else {
        vec![ty]
    }
}

pub(super) fn type_arguments(reference: &TsTypeRef) -> Vec<&TsType> {
    reference
        .type_params
        .iter()
        .flat_map(|arguments| &arguments.params)
        .map(|argument| &**argument)
        .collect()
}

/// Union members, with resolved names spliced in; `None` when any member is
/// not modelled. Deduplicates in O(N log N) via `BTreeSet` while preserving order.
pub(super) fn union(
    arms: &[Arm<'_>],
    resolved: &[Option<declarations::ResolvedType>],
) -> Option<Vec<UnionMember>> {
    let expanded: Vec<Vec<UnionMember>> = arms
        .iter()
        .zip(resolved)
        .map(|(member, found)| member_values(member, found.as_ref()))
        .collect::<Option<Vec<_>>>()?;
    let out: Vec<UnionMember> = expanded
        .into_iter()
        .flatten()
        .scan(BTreeSet::new(), |seen, value| {
            Some(crate::claim(seen, value.clone()).then_some(value))
        })
        .flatten()
        .collect();
    (!out.is_empty()).then_some(out)
}

/// The union members one `member` stands for; `None` when it is not modelled.
fn member_values(
    member: &Arm<'_>,
    found: Option<&declarations::ResolvedType>,
) -> Option<Vec<UnionMember>> {
    Some(match (member, found) {
        (_, Some((_, ty))) => match &ty.kind {
            ValueKind::String => vec![UnionMember::String],
            ValueKind::Number => vec![UnionMember::Number],
            ValueKind::Boolean => vec![UnionMember::Boolean],
            ValueKind::Union(members) | ValueKind::Alias { members, .. } => members.clone(),
            ValueKind::Json(_) | ValueKind::JsOnly(_) | ValueKind::Unknown(_) => {
                return None;
            }
        },
        (Arm::StringLiteral(value), None) => {
            vec![UnionMember::StringLiteral {
                value: value.value.to_string_lossy().into_owned(),
                label: None,
            }]
        }
        (Arm::NumberLiteral(value), None) => {
            vec![UnionMember::NumberLiteral { text: format!("{value}"), label: None }]
        }
        (Arm::String, None) => vec![UnionMember::String],
        (Arm::Number, None) => vec![UnionMember::Number],
        (Arm::Boolean, None) => vec![UnionMember::Boolean],
        (Arm::Null | Arm::Undefined | Arm::Reference(_) | Arm::Other, None) => return None,
    })
}

pub(super) fn unparen(ty: &TsType) -> &TsType {
    if let TsType::TsParenthesizedType(inner) = ty {
        unparen(&inner.type_ann)
    } else if let TsType::TsTypeOperator(operator) = ty
        && operator.op == TsTypeOperatorOp::ReadOnly
    {
        unparen(&operator.type_ann)
    } else {
        ty
    }
}

/// The members of `ty`, splicing parenthesised nested unions in.
pub(super) fn flatten_union(ty: &TsType) -> Vec<&TsType> {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(union)) = ty {
        union.types.iter().flat_map(|member| flatten_union(member)).collect()
    } else {
        vec![ty]
    }
}

/// The source text of `node`, parsed from `source` in a fresh `SourceMap`,
/// where the first file starts at position 1.
pub(crate) fn text_of<'s>(node: &impl Spanned, source: &'s str) -> &'s str {
    span_offsets(node.span()).and_then(|(lo, hi)| source.get(lo..hi)).unwrap_or_default()
}

pub(super) fn arm<'s>(ty: &'s TsType, source: &'s str) -> Arm<'s> {
    match unparen(ty) {
        TsType::TsKeywordType(k) => match k.kind {
            TsKeywordTypeKind::TsStringKeyword => Arm::String,
            TsKeywordTypeKind::TsNumberKeyword => Arm::Number,
            TsKeywordTypeKind::TsBooleanKeyword => Arm::Boolean,
            TsKeywordTypeKind::TsNullKeyword => Arm::Null,
            TsKeywordTypeKind::TsUndefinedKeyword => Arm::Undefined,
            TsKeywordTypeKind::TsAnyKeyword
            | TsKeywordTypeKind::TsUnknownKeyword
            | TsKeywordTypeKind::TsObjectKeyword
            | TsKeywordTypeKind::TsBigIntKeyword
            | TsKeywordTypeKind::TsSymbolKeyword
            | TsKeywordTypeKind::TsVoidKeyword
            | TsKeywordTypeKind::TsNeverKeyword
            | TsKeywordTypeKind::TsIntrinsicKeyword => Arm::Other,
        },
        TsType::TsLitType(lit) => match &lit.lit {
            TsLit::Str(s) => Arm::StringLiteral(s),
            TsLit::Number(n) => Arm::NumberLiteral(n.value),
            TsLit::Bool(_) | TsLit::BigInt(_) | TsLit::Tpl(_) => Arm::Other,
        },
        TsType::TsTypeRef(reference) => reference_arm(reference, source),
        TsType::TsArrayType(_)
        | TsType::TsTupleType(_)
        | TsType::TsTypeLit(_)
        | TsType::TsThisType(_)
        | TsType::TsTypeQuery(_)
        | TsType::TsOptionalType(_)
        | TsType::TsRestType(_)
        | TsType::TsConditionalType(_)
        | TsType::TsInferType(_)
        | TsType::TsIndexedAccessType(_)
        | TsType::TsMappedType(_)
        | TsType::TsTypePredicate(_)
        | TsType::TsImportType(_)
        | TsType::TsParenthesizedType(_)
        | TsType::TsTypeOperator(_)
        | TsType::TsFnOrConstructorType(_)
        | TsType::TsUnionOrIntersectionType(_) => Arm::Other,
    }
}

pub(super) fn reference_arm<'s>(reference: &TsTypeRef, source: &'s str) -> Arm<'s> {
    let arity = reference.type_params.as_ref().map(|params| params.params.len()).unwrap_or(0);
    match (&reference.type_name, arity) {
        (TsEntityName::Ident(name), 1) if name.sym == "Array" || name.sym == "ReadonlyArray" => {
            Arm::Other
        }
        (TsEntityName::Ident(name), 0) if name.sym == "String" => Arm::String,
        (TsEntityName::Ident(name), 0) if name.sym == "Number" => Arm::Number,
        (TsEntityName::Ident(name), 0) if name.sym == "Boolean" => Arm::Boolean,
        (name, _) => Arm::Reference(text_of(name, source)),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::{
        manifest::{
            cem,
            declarations::{self, Declarations},
        },
        model::{Nullish, TypeLookup},
    };

    use super::{Frame, function_as_name, parse_type_ast, parse_typed_analysis, render_type};

    #[rstest::rstest]
    #[case::double_containing_single(r#""a'b" | function"#, r#""a'b" | __func__"#)]
    #[case::single_containing_double(r#"'a"b' | function"#, r#"'a"b' | __func__"#)]
    #[case::escaped_single_quote(r"'a\'b' | function", r"'a\'b' | __func__")]
    #[case::template_containing_single("`a'b` | function", "`a'b` | __func__")]
    #[case::word_boundaries(
        r#""function" | function | myfunction"#,
        r#""function" | __func__ | myfunction"#
    )]
    fn function_as_name_tracks_quote_delimiters_and_escapes(
        #[case] input: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(function_as_name(input), expected);
    }

    #[rstest::rstest]
    #[case::string_union_with_missing_blocks_null_fallback(
        "string | Missing",
        Some("null"),
        None,
        false
    )]
    #[case::generic_choice_with_missing_blocks_null_fallback(
        "Choice<Missing>",
        Some("null"),
        None,
        false
    )]
    #[case::only_undefined("undefined", None, Some(Nullish::Undefined), false)]
    #[case::host_is_required("HTMLElement", None, None, true)]
    #[case::concrete_with_unresolved_is_not_required("HTMLElement | Missing", None, None, false)]
    fn parse_typed_analysis_lattice_certainty(
        #[case] text: &str,
        #[case] fallback: Option<&str>,
        #[case] expected_only_nullish: Option<Nullish>,
        #[case] expected_required: bool,
    ) {
        let defs = declarations::parse("type Choice<T> = string | T;", |_| {
            declarations::Resolution::Nowhere(None)
        });
        let package =
            Declarations::new(Path::new("").into(), [("a.d.ts".into(), defs)].into(), None, None);
        let scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        let ty = cem::TypeText {
            text: text.to_owned(),
            fallback: fallback.map(str::to_owned),
            references: Vec::new(),
        };
        let analyzed = parse_typed_analysis(&ty, Some(&scope));
        assert_eq!(analyzed.only_nullish, expected_only_nullish);
        assert_eq!(analyzed.required_value, expected_required);
    }

    #[rstest::rstest]
    #[case::property_key_untouched(
        "number",
        "{ T: T; readonly [key: string]: T }",
        "{ T: number; readonly [key: string]: number }"
    )]
    #[case::string_lit_untouched("string", "T | 'T'", "string | 'T'")]
    #[case::shadowed_fn_param_untouched("number", "<T>(x: T) => T", "<T>(x: T) => T")]
    #[case::readonly_array_parenthesizes_union(
        "'a' | 'b'",
        "readonly T[]",
        "readonly ('a' | 'b')[]"
    )]
    #[case::rest_tuple_spread("string[]", "[...T]", "[...string[]]")]
    #[case::conditional_precedence(
        "string | number",
        "T extends null ? T : T[]",
        "(string | number) extends null ? string | number : (string | number)[]"
    )]
    #[case::qualified_namespace_ref_untouched("number", "T.Inner", "T.Inner")]
    fn ast_render_substitutes_only_unshadowed_type_refs(
        #[case] arg_text: &str,
        #[case] body_text: &str,
        #[case] expected: &str,
    ) {
        let package =
            Declarations::new(Path::new("").into(), std::collections::BTreeMap::new(), None, None);
        let root_scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        let arg_ast = parse_type_ast(arg_text).unwrap();
        let argument = root_scope.argument_ast(&arg_ast.ty, &arg_ast.source);
        let frame = Frame { name: "T", argument, parent: None };
        let scope = root_scope.with_frame(&frame);
        let body_ast = parse_type_ast(body_text).unwrap();
        assert_eq!(render_type(&body_ast.ty, &body_ast.source, Some(&scope)), expected);
    }
}

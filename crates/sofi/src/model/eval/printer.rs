//! Render source types with capture-avoiding substitution.

use core::fmt::{self, Write as _};
use std::{collections::BTreeMap, rc::Rc};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    TSConditionalType, TSIndexedAccessType, TSInferType, TSMappedType, TSOptionalType, TSSignature,
    TSType, TSTypeName, TSTypeParameterDeclaration, TSTypeReference,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};

use crate::model::{
    eval::{EnvFrame, EvalScope, env_lookup},
    typescript::parse_type_in_arena,
    value_type::write_separated,
};

/// Copy source spelling except at free type references identified by Oxc.
pub(in crate::model::eval) fn format_ts_type(
    ty: &TSType<'_>,
    scope: EvalScope<'_, '_, '_>,
) -> String {
    let mut output = String::with_capacity(ty.span().source_text(scope.ctx.source).len());
    let () = write_ts_type(&mut output, ty, scope).unwrap_or(());
    output
}

fn write_ts_type(
    output: &mut String,
    ty: &TSType<'_>,
    scope: EvalScope<'_, '_, '_>,
) -> fmt::Result {
    let source = scope.ctx.source;
    let span = ty.span();
    let Some(env) = scope.env else {
        return output.write_str(span.source_text(source));
    };
    let mut printer = TypePrinter {
        allocator: scope.ctx.allocator,
        source,
        env,
        cursor: span.start,
        output,
        arguments: BTreeMap::new(),
        context: Precedence::Loose,
        shadowed: BTreeMap::new(),
        inferred: crate::Seen::default(),
    };
    printer.visit_ts_type(ty);
    let tail = Span::new(printer.cursor, span.end).source_text(source);
    printer.output.write_str(tail)
}

pub(in crate::model::eval) fn format_union_arms<'a>(
    arms: &[&'a TSType<'a>],
    scope: EvalScope<'_, '_, 'a>,
) -> String {
    let mut output = String::new();
    let () = write_separated(&mut output, arms, " | ", |out, arm| write_ts_type(out, arm, scope))
        .unwrap_or(());
    output
}

struct TypePrinter<'s, 'a, 'env> {
    allocator: Option<&'s Allocator>,
    source: &'s str,
    env: &'s Rc<EnvFrame<'env>>,
    cursor: u32,
    output: &'s mut String,
    arguments: BTreeMap<&'a str, Precedence>,
    context: Precedence,
    shadowed: BTreeMap<&'a str, usize>,
    inferred: crate::Seen<&'a str>,
}

// Only the first live binding matters: shadowing a local again leaves it local.
fn shadow<'a>(locals: &mut BTreeMap<&'a str, usize>, names: impl IntoIterator<Item = &'a str>) {
    names.into_iter().for_each(|name| {
        let depth = locals.len();
        locals.entry(name).or_insert(depth);
    });
}

fn restore(locals: &mut BTreeMap<&str, usize>, depth: usize) {
    if locals.len() > depth {
        locals.retain(|_, slot| *slot < depth);
    }
}

impl<'a> Visit<'a> for TypePrinter<'_, 'a, '_> {
    fn visit_ts_type(&mut self, it: &TSType<'a>) {
        let depth = self.shadowed.len();
        let outer = self.context;
        self.context = type_context(it, outer);
        walk::walk_ts_type(self, it);
        self.context = outer;
        restore(&mut self.shadowed, depth);
    }

    fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'a>) {
        substitute_reference(self, it);
    }

    fn visit_ts_signature(&mut self, it: &TSSignature<'a>) {
        let depth = self.shadowed.len();
        walk::walk_ts_signature(self, it);
        restore(&mut self.shadowed, depth);
    }

    fn visit_ts_optional_type(&mut self, it: &TSOptionalType<'a>) {
        let outer = self.context;
        self.context = Precedence::Postfix;
        walk::walk_ts_optional_type(self, it);
        self.context = outer;
    }

    fn visit_ts_indexed_access_type(&mut self, it: &TSIndexedAccessType<'a>) {
        self.context = Precedence::Postfix;
        self.visit_ts_type(&it.object_type);
        self.context = Precedence::Loose;
        self.visit_ts_type(&it.index_type);
    }

    fn visit_ts_type_parameter_declaration(&mut self, it: &TSTypeParameterDeclaration<'a>) {
        shadow(&mut self.shadowed, it.params.iter().map(|p| p.name.name.as_str()));
        walk::walk_ts_type_parameter_declaration(self, it);
    }

    fn visit_ts_mapped_type(&mut self, it: &TSMappedType<'a>) {
        self.visit_ts_type(&it.constraint);
        shadow(&mut self.shadowed, [it.key.name.as_str()]);
        visit_mapped_body(self, it);
    }

    fn visit_ts_infer_type(&mut self, it: &TSInferType<'a>) {
        crate::record(&mut self.inferred, it.type_parameter.name.name.as_str());
        walk::walk_ts_infer_type(self, it);
    }

    fn visit_ts_conditional_type(&mut self, it: &TSConditionalType<'a>) {
        self.context = Precedence::Union;
        self.visit_ts_type(&it.check_type);
        // `infer` declarations in the pattern bind only in the true branch.
        let outer = core::mem::take(&mut self.inferred);
        self.visit_ts_type(&it.extends_type);
        self.context = Precedence::Loose;
        let depth = self.shadowed.len();
        let bindings = core::mem::replace(&mut self.inferred, outer);
        shadow(&mut self.shadowed, bindings);
        self.visit_ts_type(&it.true_type);
        restore(&mut self.shadowed, depth);
        self.visit_ts_type(&it.false_type);
    }
}

fn visit_mapped_body<'a>(printer: &mut TypePrinter<'_, 'a, '_>, mapped: &TSMappedType<'a>) {
    mapped.name_type.iter().chain(&mapped.type_annotation).for_each(|ty| printer.visit_ts_type(ty));
}

fn substitute_reference<'a>(
    printer: &mut TypePrinter<'_, 'a, '_>,
    reference: &TSTypeReference<'a>,
) {
    if reference.type_arguments.is_some() {
        walk::walk_ts_type_reference(printer, reference);
        return;
    }
    let TSTypeName::IdentifierReference(id) = &reference.type_name else { return };
    let name = id.name.as_str();
    let Some(bound) = env_lookup(Some(printer.env), name) else { return };
    if printer.shadowed.contains_key(name) || bound.text.is_empty() {
        return;
    }
    let before = Span::new(printer.cursor, id.span.start).source_text(printer.source);
    // The environment is fixed for this visit; only the use-site context varies.
    let group = printer.context != Precedence::Loose
        && *printer
            .arguments
            .entry(name)
            .or_insert_with(|| argument_precedence(printer.allocator, &bound.text))
            < printer.context;
    let (open, close) = if group { ("(", ")") } else { ("", "") };
    let () = write!(printer.output, "{before}{open}{}{close}", bound.text).unwrap_or(());
    printer.cursor = id.span.end;
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Precedence {
    Loose,
    Union,
    Intersection,
    Operator,
    Postfix,
}

fn type_context(ty: &TSType<'_>, outer: Precedence) -> Precedence {
    if matches!(ty, TSType::TSTypeReference(r) if r.type_arguments.is_none()) {
        return outer;
    }
    type_precedence(ty, Precedence::Loose)
}

fn type_precedence(ty: &TSType<'_>, fallback: Precedence) -> Precedence {
    if matches!(ty, TSType::TSArrayType(_)) {
        Precedence::Postfix
    } else if matches!(ty, TSType::TSTypeOperatorType(_)) {
        Precedence::Operator
    } else if matches!(ty, TSType::TSIntersectionType(_)) {
        Precedence::Intersection
    } else if matches!(ty, TSType::TSUnionType(_)) {
        Precedence::Union
    } else if matches!(
        ty,
        TSType::TSConditionalType(_) | TSType::TSFunctionType(_) | TSType::TSConstructorType(_)
    ) {
        Precedence::Loose
    } else {
        fallback
    }
}

fn argument_precedence(allocator: Option<&Allocator>, text: &str) -> Precedence {
    // Leading separators are legal at the start of a type, not after another separator.
    if text.starts_with(['|', '&']) {
        return Precedence::Loose;
    }
    if oxc_syntax::identifier::is_identifier_name(text) {
        return Precedence::Postfix;
    }
    let fallback;
    let allocator = if let Some(allocator) = allocator {
        allocator
    } else {
        fallback = Allocator::default();
        &fallback
    };
    parse_type_in_arena(allocator, text)
        .map(|(ty, _)| type_precedence(ty, Precedence::Postfix))
        .unwrap_or(Precedence::Loose)
}

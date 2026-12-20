//! Lowers CEM declarations and TypeScript types into the engine's prepared IR.

mod eval;
mod from_manifest;
mod specifier;
mod typescript;
mod value_type;

#[cfg(test)]
pub(crate) use eval::{lookup_analysis_in, lookup_resolved};
pub(crate) use from_manifest::elements;
pub(crate) use specifier::with_specifiers;
pub(crate) use typescript::TypeAnalysis;
#[cfg(test)]
pub(crate) use typescript::{TypeLookup, parse_in};

pub(crate) use sofi_codegen::ir::{
    Access, Attribute, AttributeFormat, AttributeReflection, CssCustomProperty, Detail, Element,
    Event, Field, HostKind, HostValue, JsPropertyType, JsonShape, MarkupName, Module, ModulePath,
    ModuleSpecifier, Named, Nullish, Presence, Property, Slot, SlotKey, Style, UnionMember,
    ValueKind, ValueType,
};

/// Join-semilattice summarizing whether a TypeScript type can yield concrete
/// non-nullish values, unresolved references, or opaque/`any`/`unknown` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TypeCertainty {
    pub(crate) has_concrete: bool,
    pub(crate) has_unresolved: bool,
    pub(crate) has_opaque_or_any: bool,
}

impl TypeCertainty {
    pub(crate) const NULLISH: Self =
        Self { has_concrete: false, has_unresolved: false, has_opaque_or_any: false };
    pub(crate) const CONCRETE: Self =
        Self { has_concrete: true, has_unresolved: false, has_opaque_or_any: false };
    pub(crate) const UNRESOLVED: Self =
        Self { has_concrete: false, has_unresolved: true, has_opaque_or_any: false };
    pub(crate) const OPAQUE_OR_ANY: Self =
        Self { has_concrete: false, has_unresolved: false, has_opaque_or_any: true };

    #[cfg(test)]
    #[must_use]
    pub(crate) const fn join(self, other: Self) -> Self {
        Self {
            has_concrete: self.has_concrete || other.has_concrete,
            has_unresolved: self.has_unresolved || other.has_unresolved,
            has_opaque_or_any: self.has_opaque_or_any || other.has_opaque_or_any,
        }
    }

    #[must_use]
    pub(crate) const fn is_only_nullish(self) -> bool {
        !self.has_concrete && !self.has_unresolved && !self.has_opaque_or_any
    }

    #[must_use]
    pub(crate) const fn permits_fallback(self) -> bool {
        !self.has_concrete && !self.has_opaque_or_any
    }

    #[must_use]
    pub(crate) const fn is_strictly_concrete(self) -> bool {
        self.has_concrete && !self.has_unresolved && !self.has_opaque_or_any
    }
}

#[cfg(test)]
mod tests {
    #[rstest::rstest]
    #[case::nullish(crate::model::TypeCertainty::NULLISH, true, true, false)]
    #[case::concrete(crate::model::TypeCertainty::CONCRETE, false, false, true)]
    #[case::unresolved(crate::model::TypeCertainty::UNRESOLVED, false, true, false)]
    #[case::opaque(crate::model::TypeCertainty::OPAQUE_OR_ANY, false, false, false)]
    #[case::concrete_unresolved(
        crate::model::TypeCertainty::CONCRETE.join(crate::model::TypeCertainty::UNRESOLVED),
        false,
        false,
        false,
    )]
    fn type_certainty_predicates_and_identity(
        #[case] lattice: super::TypeCertainty,
        #[case] only_nullish: bool,
        #[case] permits_fallback: bool,
        #[case] strictly_concrete: bool,
    ) {
        assert_eq!(lattice.is_only_nullish(), only_nullish);
        assert_eq!(lattice.permits_fallback(), permits_fallback);
        assert_eq!(lattice.is_strictly_concrete(), strictly_concrete);
        assert_eq!(super::TypeCertainty::NULLISH.join(lattice), lattice);
        assert_eq!(lattice.join(super::TypeCertainty::NULLISH), lattice);
        assert_eq!(lattice.join(lattice), lattice);
    }

    fn pair_laws(
        basis: &[super::TypeCertainty],
        a: super::TypeCertainty,
        b: super::TypeCertainty,
    ) -> bool {
        a.join(b) == b.join(a) && basis.iter().all(|&c| a.join(b).join(c) == a.join(b.join(c)))
    }

    #[test]
    fn type_certainty_join_is_commutative_and_associative() {
        let basis = [
            super::TypeCertainty::NULLISH,
            super::TypeCertainty::CONCRETE,
            super::TypeCertainty::UNRESOLVED,
            super::TypeCertainty::OPAQUE_OR_ANY,
            super::TypeCertainty::CONCRETE.join(super::TypeCertainty::UNRESOLVED),
        ];
        assert!(basis.iter().all(|&a| basis.iter().all(|&b| pair_laws(&basis, a, b))));
    }
}

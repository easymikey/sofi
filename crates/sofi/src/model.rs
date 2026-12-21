//! Lowers CEM declarations and TypeScript types into the engine's prepared IR.

pub(crate) mod eval;
pub(crate) mod from_manifest;
pub(crate) mod specifier;
pub(crate) mod typescript;
mod value_type;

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
    use crate::model::TypeCertainty;

    #[rstest::rstest]
    #[case::nullish(TypeCertainty::NULLISH, true, true, false)]
    #[case::concrete(TypeCertainty::CONCRETE, false, false, true)]
    #[case::unresolved(TypeCertainty::UNRESOLVED, false, true, false)]
    #[case::opaque(TypeCertainty::OPAQUE_OR_ANY, false, false, false)]
    #[case::concrete_unresolved(
        TypeCertainty::CONCRETE.join(TypeCertainty::UNRESOLVED),
        false,
        false,
        false,
    )]
    fn type_certainty_predicates_and_identity(
        #[case] lattice: TypeCertainty,
        #[case] only_nullish: bool,
        #[case] permits_fallback: bool,
        #[case] strictly_concrete: bool,
    ) {
        assert_eq!(lattice.is_only_nullish(), only_nullish);
        assert_eq!(lattice.permits_fallback(), permits_fallback);
        assert_eq!(lattice.is_strictly_concrete(), strictly_concrete);
        assert_eq!(TypeCertainty::NULLISH.join(lattice), lattice);
        assert_eq!(lattice.join(TypeCertainty::NULLISH), lattice);
        assert_eq!(lattice.join(lattice), lattice);
    }

    fn pair_laws(basis: &[TypeCertainty], a: TypeCertainty, b: TypeCertainty) -> bool {
        a.join(b) == b.join(a) && basis.iter().all(|&c| a.join(b).join(c) == a.join(b.join(c)))
    }

    #[test]
    fn type_certainty_join_is_commutative_and_associative() {
        let basis = [
            TypeCertainty::NULLISH,
            TypeCertainty::CONCRETE,
            TypeCertainty::UNRESOLVED,
            TypeCertainty::OPAQUE_OR_ANY,
            TypeCertainty::CONCRETE.join(TypeCertainty::UNRESOLVED),
        ];
        assert!(basis.iter().all(|&a| basis.iter().all(|&b| pair_laws(&basis, a, b))));
    }
}

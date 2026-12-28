//! Lowers CEM declarations and TypeScript types into the engine's prepared IR.

pub(crate) mod eval;
pub(crate) mod from_manifest;
pub(crate) mod specifier;
pub(crate) mod typescript;
mod value_type;

/// What a union permits after removing `null` and `undefined`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TypeCertainty {
    Nullish,
    Concrete,
    Unresolved,
    /// Opaque values and mixed concrete/unresolved unions both block fallback.
    Indeterminate,
}

impl TypeCertainty {
    const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nullish, value) | (value, Self::Nullish) => value,
            (Self::Concrete, Self::Concrete) => Self::Concrete,
            (Self::Unresolved, Self::Unresolved) => Self::Unresolved,
            (Self::Indeterminate, _)
            | (_, Self::Indeterminate)
            | (Self::Concrete, Self::Unresolved)
            | (Self::Unresolved, Self::Concrete) => Self::Indeterminate,
        }
    }

    const fn permits_fallback(self) -> bool {
        matches!(self, Self::Nullish | Self::Unresolved)
    }
}

#[cfg(test)]
mod tests {
    use crate::model::TypeCertainty;

    #[rstest::rstest]
    #[case::nullish(TypeCertainty::Nullish, true, true, false)]
    #[case::concrete(TypeCertainty::Concrete, false, false, true)]
    #[case::unresolved(TypeCertainty::Unresolved, false, true, false)]
    #[case::opaque(TypeCertainty::Indeterminate, false, false, false)]
    #[case::concrete_unresolved(
        TypeCertainty::Concrete.join(TypeCertainty::Unresolved),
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
        assert_eq!(lattice == TypeCertainty::Nullish, only_nullish);
        assert_eq!(lattice.permits_fallback(), permits_fallback);
        assert_eq!(lattice == TypeCertainty::Concrete, strictly_concrete);
        assert_eq!(TypeCertainty::Nullish.join(lattice), lattice);
        assert_eq!(lattice.join(TypeCertainty::Nullish), lattice);
        assert_eq!(lattice.join(lattice), lattice);
    }

    fn pair_laws(basis: &[TypeCertainty], a: TypeCertainty, b: TypeCertainty) -> bool {
        a.join(b) == b.join(a) && basis.iter().all(|&c| a.join(b).join(c) == a.join(b.join(c)))
    }

    #[test]
    fn type_certainty_join_is_commutative_and_associative() {
        let basis = [
            TypeCertainty::Nullish,
            TypeCertainty::Concrete,
            TypeCertainty::Unresolved,
            TypeCertainty::Indeterminate,
        ];
        assert!(basis.iter().all(|&a| basis.iter().all(|&b| pair_laws(&basis, a, b))));
    }
}

//! Limits for final, uncompressed bundle bytes.

use serde::{Deserialize, Deserializer, de::Error as _};

/// Sets inclusive byte limits for `[build.budget]`. Omitted limits are unrestricted.
/// Accepts nonnegative integers or whole sizes with B, KB, MB, GB (decimal),
/// KiB, MiB or GiB (binary) units.
///
/// # Examples
///
/// ```
/// # use sofi_core::config::BundleBudget;
/// let budget = BundleBudget { total: Some(100), ..BundleBudget::default() };
/// assert!(budget.check(80, 21).is_err());
/// ```
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BundleBudget {
    /// Maximum final JavaScript bytes.
    #[serde(deserialize_with = "limit")]
    pub js: Option<usize>,
    /// Maximum final stylesheet bytes.
    #[serde(deserialize_with = "limit")]
    pub css: Option<usize>,
    /// Maximum combined JavaScript and stylesheet bytes, excluding package copies.
    #[serde(deserialize_with = "limit")]
    pub total: Option<usize>,
}

fn limit<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged, expecting = "a nonnegative byte count or a size such as '150 KB'")]
    enum Size {
        Bytes(usize),
        Text(String),
    }
    match Size::deserialize(deserializer)? {
        Size::Bytes(bytes) => Ok(Some(bytes)),
        Size::Text(text) => parse_bytes(text.trim()).map(Some).ok_or_else(|| {
            D::Error::custom(
                "expected an in-range whole size in bytes, B, KB, MB, GB, KiB, MiB or GiB",
            )
        }),
    }
}

fn parse_bytes(text: &str) -> Option<usize> {
    let unit = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let count = text.strip_suffix(unit)?.parse::<usize>().ok()?;
    let scale = match unit.trim_start().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "kb" => 1_000,
        "mb" => 1_000_000,
        "gb" => 1_000_000_000,
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        _ => return None,
    };
    count.checked_mul(scale)
}

/// Explains why a bundle failed its configured limits.
///
/// # Examples
///
/// ```
/// # use sofi_core::config::{BundleBudget, BudgetError};
/// let budget = BundleBudget { css: Some(0), ..BundleBudget::default() };
/// assert!(matches!(budget.check(0, 1), Err(BudgetError::Exceeded { .. })));
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BudgetError {
    /// A final output exceeded its configured maximum.
    #[error("bundle budget exceeded: build.budget.{kind} is {limit} bytes, got {actual} bytes")]
    Exceeded {
        /// Budget key.
        kind: &'static str,
        /// Configured limit in bytes.
        limit: usize,
        /// Final size in bytes.
        actual: usize,
    },
    /// The combined byte count is not representable.
    #[error("combined bundle byte count overflowed")]
    Overflow,
}

impl crate::diagnostics::Diagnostic for BudgetError {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Exceeded { .. } => Details::coded("SOFI0823")
                .with_help("Reduce the final bundle size or review [build.budget] limits."),
            Self::Overflow => Details::coded("SOFI0823").with_help("Reduce the final bundle size."),
        }
    }
}

impl BundleBudget {
    /// Returns the total size of the final JS and CSS after checking all limits.
    ///
    /// # Errors
    ///
    /// Returns a [`BudgetError`] for an exceeded limit or an overflowing sum.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::config::{BundleBudget, BudgetError};
    /// let budget = BundleBudget { js: Some(42), ..BundleBudget::default() };
    /// assert_eq!(budget.check(42, 8)?, 50);
    /// # Ok::<(), BudgetError>(())
    /// ```
    pub fn check(self, js: usize, css: usize) -> Result<usize, BudgetError> {
        let total = js.checked_add(css).ok_or(BudgetError::Overflow)?;
        check_limit("js", js, self.js)?;
        check_limit("css", css, self.css)?;
        check_limit("total", total, self.total)?;
        Ok(total)
    }
}

fn check_limit(kind: &'static str, actual: usize, bound: Option<usize>) -> Result<(), BudgetError> {
    if let Some(limit) = bound
        && actual > limit
    {
        return Err(BudgetError::Exceeded { kind, limit, actual });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::{BudgetError, BundleBudget, read_file};

    #[rstest::rstest]
    #[case("sofi.toml", "")]
    #[case("Cargo.toml", "package.metadata.sofi.")]
    fn config_reads_whole_sizes_and_enforces_exact_limits(
        #[case] file: &str,
        #[case] prefix: &str,
    ) {
        let toml = format!(
            "[{prefix}dependencies]\n[{prefix}build]\nminify_css = true\n[{prefix}build.budget]\njs = '150 KB'\ncss = ' 2kiB '\ntotal = 152_000"
        );
        let (_, config) = read_file(Path::new(file), &toml).unwrap();
        assert!(config.build.minify_css);
        let budget = config.build.budget;
        assert_eq!(budget.check(150_000, 2_000).unwrap(), 152_000);
        assert_eq!(budget.check(0, 2_048).unwrap(), 2_048);
        assert!(matches!(budget.check(150_001, 0), Err(BudgetError::Exceeded { kind: "js", .. })));
        assert!(matches!(budget.check(0, 2_049), Err(BudgetError::Exceeded { kind: "css", .. })));
        assert!(matches!(
            budget.check(150_000, 2_001),
            Err(BudgetError::Exceeded { kind: "total", .. })
        ));
        assert!(matches!(BundleBudget::default().check(usize::MAX, 1), Err(BudgetError::Overflow)));
    }

    #[rstest::rstest]
    #[case("budget = [10, 20]")]
    #[case("budget.js = -1")]
    #[case("budget.js = true")]
    #[case("budget.css = 1.5")]
    #[case("budget.css = ''")]
    #[case("budget.css = '4 KB extra'")]
    #[case("budget.total = '-3 B'")]
    #[case("budget.total = '18446744073709551615 GiB'")]
    #[case("budget.typo = 12")]
    fn malformed_limits_are_not_treated_as_unbounded(#[case] invalid: &str) {
        let toml = format!("[dependencies]\n[build]\n{invalid}");
        let errors = read_file(Path::new("sofi.toml"), &toml).unwrap_err();
        assert_eq!(errors.len(), 1, "{invalid}");
    }
}

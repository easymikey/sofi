//! Checks htmx intervals without converting the original decimal to a machine number.

#[derive(Clone, Copy)]
enum DecimalPart {
    Integer,
    Fraction,
}

pub(in crate::htmx) const fn valid(value: &[u8]) -> bool {
    let digits = match value {
        [digits @ .., b'm', b's'] | [digits @ .., b's' | b'm'] => digits,
        bare => bare,
    };
    matches!(digits, [.., b'0'..=b'9']) && valid_digits(digits, DecimalPart::Integer)
}

const fn valid_digits(bytes: &[u8], part: DecimalPart) -> bool {
    match (bytes, part) {
        ([], _) => true,
        ([b'0'..=b'9', rest @ ..], current) => valid_digits(rest, current),
        ([b'.', rest @ ..], DecimalPart::Integer) => valid_digits(rest, DecimalPart::Fraction),
        ([_, ..], DecimalPart::Integer | DecimalPart::Fraction) => false,
    }
}

//! Value validation for schema types.
//!
//! `TypeDef` is a `kind + args` pair, so new semantic types can be added by
//! extending the dispatch here without changing the parser.

use std::error::Error;
use std::fmt;

use crate::command::{TypeDef, TypeKind};
use crate::regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeError {
    Invalid(String),
    UnknownType(String),
    Io(String),
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TypeError::Invalid(message) => write!(f, "{message}"),
            TypeError::UnknownType(kind) => write!(f, "unknown type: {kind}"),
            TypeError::Io(message) => write!(f, "{message}"),
        }
    }
}

impl Error for TypeError {}

/// Validate `value` against `type_def`.
///
/// Returns `Ok(Some(transformed))` when the type transforms the value (regex),
/// `Ok(None)` when it passes unchanged, and `Err` when it is invalid.
pub fn validate(type_def: &TypeDef, value: &str) -> Result<Option<String>, TypeError> {
    match type_def.kind {
        TypeKind::Enum => {
            if type_def.args.iter().any(|allowed| *allowed == value) {
                Ok(None)
            } else {
                Err(TypeError::Invalid(enum_message(&type_def.args)))
            }
        }
        TypeKind::Range => {
            let min = parse_i64(type_def.args.first(), "range min")?;
            let max = parse_i64(type_def.args.get(1), "range max")?;
            let number = value
                .parse::<i64>()
                .map_err(|_| TypeError::Invalid("expected an integer".to_string()))?;

            if number >= min && number <= max {
                Ok(None)
            } else {
                Err(TypeError::Invalid(format!(
                    "expected a value in {min}..{max}"
                )))
            }
        }
        TypeKind::Regex => {
            let pattern = type_def.args.first().copied().unwrap_or("");
            let template = type_def.args.get(1).copied().unwrap_or("");
            let regex = Regex::new(pattern).map_err(|e| TypeError::Invalid(e.to_string()))?;
            let caps = regex
                .captures_whole(value)
                .ok_or_else(|| TypeError::Invalid(format!("expected a match for /{pattern}/")))?;

            Ok(Some(caps.expand(template)))
        }
        TypeKind::List => Err(TypeError::Invalid(
            "list types cannot be used as positional arguments".to_string(),
        )),
    }
}

const ENUM_DISPLAY_LIMIT: usize = 5;

fn enum_message(values: &[&str]) -> String {
    let shown = values.len().min(ENUM_DISPLAY_LIMIT);
    let mut message = format!("expected one of: {}", values[..shown].join(", "));
    let remaining = values.len() - shown;

    if remaining > 0 {
        let noun = if remaining == 1 { "item" } else { "items" };
        message.push_str(&format!(" ... {remaining} {noun} more"));
    }

    message
}

fn parse_i64(value: Option<&&str>, what: &str) -> Result<i64, TypeError> {
    value
        .ok_or_else(|| TypeError::Invalid(format!("missing {what}")))?
        .parse::<i64>()
        .map_err(|_| TypeError::Invalid(format!("invalid {what}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(kind: TypeKind, args: &[&'static str]) -> TypeDef<'static> {
        TypeDef {
            name: "test",
            kind,
            args: args.to_vec(),
            descs: Vec::new(),
            element: None,
        }
    }

    #[test]
    fn enum_membership() {
        let t = ty(TypeKind::Enum, &["jpeg", "png"]);

        assert_eq!(validate(&t, "png"), Ok(None));
        assert!(validate(&t, "gif").is_err());
    }

    #[test]
    fn enum_error_limits_display() {
        let five = ty(TypeKind::Enum, &["a", "b", "c", "d", "e"]);
        assert_eq!(
            validate(&five, "z").unwrap_err().to_string(),
            "expected one of: a, b, c, d, e"
        );

        let six = ty(TypeKind::Enum, &["a", "b", "c", "d", "e", "f"]);
        assert_eq!(
            validate(&six, "z").unwrap_err().to_string(),
            "expected one of: a, b, c, d, e ... 1 item more"
        );

        let seven = ty(TypeKind::Enum, &["a", "b", "c", "d", "e", "f", "g"]);
        assert_eq!(
            validate(&seven, "z").unwrap_err().to_string(),
            "expected one of: a, b, c, d, e ... 2 items more"
        );
    }

    #[test]
    fn range_bounds() {
        let t = ty(TypeKind::Range, &["70", "100"]);

        assert_eq!(validate(&t, "85"), Ok(None));
        assert!(validate(&t, "69").is_err());
        assert!(validate(&t, "101").is_err());
        assert!(validate(&t, "abc").is_err());
    }

    #[test]
    fn regex_transform() {
        let t = ty(TypeKind::Regex, &[r"(\d+)x(\d+)", "({1}, {2})"]);

        assert_eq!(
            validate(&t, "1920x1080"),
            Ok(Some("(1920, 1080)".to_string()))
        );
        assert!(validate(&t, "nope").is_err());
    }
}

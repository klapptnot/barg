//! Value validation for schema types.
//!
//! `TypeDef` is a `kind + args` pair, so new semantic types can be added by
//! extending the dispatch here without changing the parser.

use std::error::Error;
use std::fmt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::command::TypeDef;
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
        "enum" => {
            if type_def.args.iter().any(|allowed| *allowed == value) {
                Ok(None)
            } else {
                Err(TypeError::Invalid(format!(
                    "expected one of: {}",
                    type_def.args.join(", ")
                )))
            }
        }
        "range" => {
            let min = parse_i64(type_def.args.first(), "range min")?;
            let max = parse_i64(type_def.args.get(1), "range max")?;
            let number = value
                .parse::<i64>()
                .map_err(|_| TypeError::Invalid(format!("expected integer, got {value}")))?;

            if number >= min && number <= max {
                Ok(None)
            } else {
                Err(TypeError::Invalid(format!(
                    "expected {min}..{max}, got {number}"
                )))
            }
        }
        "regex" => {
            let pattern = type_def.args.first().copied().unwrap_or("");
            let template = type_def.args.get(1).copied().unwrap_or("");
            let regex = Regex::new(pattern).map_err(|e| TypeError::Invalid(e.to_string()))?;
            let caps = regex
                .captures_whole(value)
                .ok_or_else(|| TypeError::Invalid(format!("does not match /{pattern}/")))?;

            Ok(Some(caps.expand(template)))
        }
        "files" => {
            let must_exist = type_def.args.first().copied() == Some("true");

            if must_exist && !Path::new(value).is_file() {
                Err(TypeError::Invalid(format!("file does not exist: {value}")))
            } else {
                Ok(None)
            }
        }
        "folder" => {
            let must_exist = type_def.args.first().copied() == Some("true");

            if must_exist && !Path::new(value).is_dir() {
                Err(TypeError::Invalid(format!(
                    "folder does not exist: {value}"
                )))
            } else {
                Ok(None)
            }
        }
        "git" => match type_def.args.first().copied() {
            Some("commits") => validate_git_commit(value),
            Some(other) => Err(TypeError::UnknownType(format!("git {other}"))),
            None => Err(TypeError::UnknownType("git".to_string())),
        },
        "path" => match type_def.args.first().copied() {
            Some("exec") => validate_executable(value),
            Some(other) => Err(TypeError::UnknownType(format!("path {other}"))),
            None => Err(TypeError::UnknownType("path".to_string())),
        },
        other => Err(TypeError::UnknownType(other.to_string())),
    }
}

fn parse_i64(value: Option<&&str>, what: &str) -> Result<i64, TypeError> {
    value
        .ok_or_else(|| TypeError::Invalid(format!("missing {what}")))?
        .parse::<i64>()
        .map_err(|_| TypeError::Invalid(format!("invalid {what}")))
}

fn validate_git_commit(value: &str) -> Result<Option<String>, TypeError> {
    let spec = format!("{value}^{{commit}}");
    let status = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &spec])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| TypeError::Io(format!("failed to run git: {e}")))?;

    if status.success() {
        Ok(None)
    } else {
        Err(TypeError::Invalid(format!("not a git commit: {value}")))
    }
}

#[cfg(unix)]
fn validate_executable(value: &str) -> Result<Option<String>, TypeError> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = std::fs::metadata(value)
        .map_err(|e| TypeError::Invalid(format!("cannot stat {value}: {e}")))?;

    if metadata.permissions().mode() & 0o111 != 0 {
        Ok(None)
    } else {
        Err(TypeError::Invalid(format!("not executable: {value}")))
    }
}

#[cfg(not(unix))]
fn validate_executable(value: &str) -> Result<Option<String>, TypeError> {
    if Path::new(value).is_file() {
        Ok(None)
    } else {
        Err(TypeError::Invalid(format!("not executable: {value}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(kind: &'static str, args: &[&'static str]) -> TypeDef<'static> {
        TypeDef {
            kind,
            args: args.to_vec(),
        }
    }

    #[test]
    fn enum_membership() {
        let t = ty("enum", &["jpeg", "png"]);

        assert_eq!(validate(&t, "png"), Ok(None));
        assert!(validate(&t, "gif").is_err());
    }

    #[test]
    fn range_bounds() {
        let t = ty("range", &["70", "100"]);

        assert_eq!(validate(&t, "85"), Ok(None));
        assert!(validate(&t, "69").is_err());
        assert!(validate(&t, "101").is_err());
        assert!(validate(&t, "abc").is_err());
    }

    #[test]
    fn regex_transform() {
        let t = ty("regex", &[r"(\d+)x(\d+)", "({1}, {2})"]);

        assert_eq!(
            validate(&t, "1920x1080"),
            Ok(Some("(1920, 1080)".to_string()))
        );
        assert!(validate(&t, "nope").is_err());
    }

    #[test]
    fn files_and_folder() {
        let files = ty("files", &["true"]);
        assert_eq!(validate(&files, "/etc/hosts"), Ok(None));
        assert!(validate(&files, "/definitely/not/here").is_err());

        let folder = ty("folder", &["true"]);
        assert_eq!(validate(&folder, "/tmp"), Ok(None));
        assert!(validate(&folder, "/etc/hosts").is_err());
    }

    #[test]
    fn path_exec() {
        let t = ty("path", &["exec"]);

        assert_eq!(validate(&t, "/bin/sh"), Ok(None));
        assert!(validate(&t, "/etc/hosts").is_err());
    }
}

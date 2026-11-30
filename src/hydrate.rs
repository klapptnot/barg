//! Turn a parsed command line into a result map keyed by the `=> NAME`
//! labels from the schema.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use crate::command::{Command, ValueType};
use crate::emitter::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HydrateError {
    MissingRequired(String),
    MissingValue(String),
    UnknownFlag(String),
}

impl fmt::Display for HydrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HydrateError::MissingRequired(name) => write!(f, "missing required argument: {name}"),
            HydrateError::MissingValue(name) => write!(f, "missing value for: {name}"),
            HydrateError::UnknownFlag(flag) => write!(f, "unknown flag: {flag}"),
        }
    }
}

impl Error for HydrateError {}

pub fn hydrate(
    command: &Command<'_>,
    argv: &[String],
) -> Result<BTreeMap<String, Value>, HydrateError> {
    let mut result = BTreeMap::new();
    let mut used = vec![false; argv.len()];

    let mut path = vec![command.name.to_string()];
    hydrate_command(command, argv, &mut result, &mut used, &mut path)?;

    result.insert("BARG_COMMAND".to_string(), Value::Array(path));

    for (index, arg) in argv.iter().enumerate() {
        if !used[index] && arg.starts_with('-') && arg != "--" {
            return Err(HydrateError::UnknownFlag(arg.clone()));
        }
    }

    Ok(result)
}

fn hydrate_command(
    command: &Command<'_>,
    argv: &[String],
    result: &mut BTreeMap<String, Value>,
    used: &mut [bool],
    path: &mut Vec<String>,
) -> Result<(), HydrateError> {
    for param in command.options.values() {
        let label = param.label.unwrap_or("?");

        match find_flag(argv, param.short, param.long) {
            Some(FlagMatch::Bare(index)) => {
                used[index] = true;

                if param.r#type == Some(ValueType::Flag) {
                    result.insert(label.to_string(), Value::Scalar("true".to_string()));
                } else {
                    let value_index = next_value_index(argv, index);
                    if let Some(value_index) = value_index {
                        used[value_index] = true;
                    }

                    let value = value_index
                        .map(|value_index| argv[value_index].clone())
                        .or_else(|| param.def.map(str::to_string))
                        .ok_or_else(|| HydrateError::MissingValue(label.to_string()))?;

                    result.insert(label.to_string(), Value::Scalar(value));
                }
            }
            Some(FlagMatch::Inline(index, value)) => {
                used[index] = true;
                result.insert(label.to_string(), Value::Scalar(value));
            }
            None => {
                if let Some(default) = param.def {
                    result.insert(label.to_string(), Value::Scalar(default.to_string()));
                } else if param.required {
                    return Err(HydrateError::MissingRequired(label.to_string()));
                } else if param.r#type == Some(ValueType::Flag) {
                    result.insert(label.to_string(), Value::Scalar("false".to_string()));
                }
            }
        }
    }

    for group in command.switch.values() {
        let label = group.label.unwrap_or("?");
        let mut found = None;

        for arg in &group.args {
            if let Some(FlagMatch::Bare(index)) = find_flag(argv, arg.short, arg.long) {
                used[index] = true;
                found = Some(arg.value.unwrap_or(""));
                break;
            }
        }

        match found {
            Some(value) => {
                result.insert(label.to_string(), Value::Scalar(value.to_string()));
            }
            None => {
                if let Some(default) = group.def {
                    result.insert(label.to_string(), Value::Scalar(default.to_string()));
                } else if group.required {
                    return Err(HydrateError::MissingRequired(label.to_string()));
                }
            }
        }
    }

    if let Some((index, subcommand)) = find_subcommand(command, argv) {
        used[index] = true;
        path.push(subcommand.name.to_string());
        hydrate_command(subcommand, argv, result, used, path)?;
    }

    Ok(())
}

enum FlagMatch {
    Bare(usize),
    Inline(usize, String),
}

fn find_flag(argv: &[String], short: Option<char>, long: Option<&str>) -> Option<FlagMatch> {
    let short = short.map(|short| format!("-{short}"));
    let long = long.map(|long| format!("--{long}"));

    for (index, arg) in argv.iter().enumerate() {
        if let Some(long) = &long {
            if arg == long {
                return Some(FlagMatch::Bare(index));
            }
            if let Some(value) = arg.strip_prefix(&format!("{long}=")) {
                return Some(FlagMatch::Inline(index, value.to_string()));
            }
        }

        if let Some(short) = &short {
            if arg == short {
                return Some(FlagMatch::Bare(index));
            }
            if let Some(value) = arg.strip_prefix(&format!("{short}=")) {
                return Some(FlagMatch::Inline(index, value.to_string()));
            }
        }
    }

    None
}

fn next_value_index(argv: &[String], index: usize) -> Option<usize> {
    let next = index + 1;

    if next < argv.len() && !argv[next].starts_with('-') {
        Some(next)
    } else {
        None
    }
}

fn find_subcommand<'a>(
    command: &'a Command<'a>,
    argv: &[String],
) -> Option<(usize, &'a Command<'a>)> {
    for (index, arg) in argv.iter().enumerate() {
        if arg.starts_with('-') {
            continue;
        }
        if let Some(subcommand) = command.commands.get(arg.as_str()) {
            return Some((index, subcommand));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Parser;
    use crate::types::StringPool;
    use std::io::{BufReader, Cursor, Read};

    fn with_parsed<R>(spec: &str, f: impl FnOnce(&Command<'_>) -> R) -> R {
        let pool = StringPool::new(1024);
        let reader =
            BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool);
        let command = Command::new(None).parse(&parser).unwrap();
        f(&command)
    }

    #[test]
    fn hydrates_options_switches_and_defaults() {
        let spec = r#"{
            meta { name: "forge" }
            command "build" {
                set switch "profile" => BUILD_PROFILE {
                    d/debug: "debug" "Compile without optimizations"
                    r/release: "release" "Compile with full optimizations"
                }
                let o/output :str "./dist" => BUILD_OUTPUT "Output directory"
                let j/jobs :int "4" => BUILD_JOBS "Maximum parallel build jobs"
            }
            let v/verbose :flag => ENABLE_VERBOSE "Enable verbose logging"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec![
                "build".to_string(),
                "--release".to_string(),
                "--output".to_string(),
                "out".to_string(),
                "--verbose".to_string(),
            ];

            let result = hydrate(command, &argv).unwrap();

            assert_eq!(
                result.get("BUILD_PROFILE"),
                Some(&Value::Scalar("release".to_string()))
            );
            assert_eq!(
                result.get("BUILD_OUTPUT"),
                Some(&Value::Scalar("out".to_string()))
            );
            assert_eq!(
                result.get("BUILD_JOBS"),
                Some(&Value::Scalar("4".to_string()))
            );
            assert_eq!(
                result.get("ENABLE_VERBOSE"),
                Some(&Value::Scalar("true".to_string()))
            );
        });
    }

    #[test]
    fn hydrates_inline_values() {
        let spec = r#"{
            meta { name: "forge" }
            let o/output :str "./dist" => BUILD_OUTPUT "Output directory"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec!["--output=out".to_string()];
            let result = hydrate(command, &argv).unwrap();

            assert_eq!(
                result.get("BUILD_OUTPUT"),
                Some(&Value::Scalar("out".to_string()))
            );
        });
    }

    #[test]
    fn rejects_missing_required() {
        let spec = r#"{
            meta { name: "forge" }
            set t/token :str => API_TOKEN "Deployment token"
        }"#;

        with_parsed(spec, |command| {
            assert_eq!(
                hydrate(command, &[]),
                Err(HydrateError::MissingRequired("API_TOKEN".to_string()))
            );
        });
    }

    #[test]
    fn rejects_unknown_flags() {
        let spec = r#"{
            meta { name: "forge" }
            let v/verbose :flag => ENABLE_VERBOSE "Enable verbose logging"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec!["--nope".to_string()];
            assert_eq!(
                hydrate(command, &argv),
                Err(HydrateError::UnknownFlag("--nope".to_string()))
            );
        });
    }
}

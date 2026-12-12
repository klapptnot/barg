//! Turn a parsed command line into a result map keyed by the `=> NAME`
//! labels from the schema.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;

use crate::command::{Command, Parameter, Scope, SwitchArg, SwitchGroup, TypeDef, ValueType};
use crate::emitter::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchMember {
    pub flag: String,
    pub desc: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HydrateError {
    MissingRequired {
        option: String,
        detail: Option<String>,
    },
    MissingSwitch {
        name: String,
        members: Vec<SwitchMember>,
    },
    ConflictingSwitch {
        first: String,
        second: String,
    },
    MissingValue {
        option: String,
    },
    UnknownFlag {
        flag: String,
        suggestion: Option<String>,
    },
    UnknownType(String),
    Type {
        option: String,
        value: String,
        detail: String,
    },
}

impl fmt::Display for HydrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HydrateError::MissingRequired { option, .. } => {
                write!(f, "missing required option: {option}")
            }
            HydrateError::MissingSwitch { name, .. } => {
                write!(f, "one of the '{name}' options is required")
            }
            HydrateError::ConflictingSwitch { first, second } => {
                write!(f, "'{first}' cannot be used with '{second}'")
            }
            HydrateError::MissingValue { option } => {
                write!(f, "missing value for {option}")
            }
            HydrateError::UnknownFlag { flag, suggestion } => {
                write!(f, "unknown flag: {flag}")?;
                if let Some(suggestion) = suggestion {
                    write!(f, " (did you mean {suggestion}?)")?;
                }
                Ok(())
            }
            HydrateError::UnknownType(name) => write!(f, "unknown type: {name}"),
            HydrateError::Type {
                option,
                value,
                detail,
            } => write!(f, "invalid value '{value}' for '{option}': {detail}"),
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

    let chain = resolve_subcommands(command, argv);

    let mut types: HashMap<&str, TypeDef<'_>> = command
        .types
        .iter()
        .map(|(name, type_def)| (*name, type_def.clone()))
        .collect();

    let mut pinned_options: Vec<&Parameter<'_>> = Vec::new();
    let mut pinned_switches: Vec<&SwitchGroup<'_>> = Vec::new();
    let mut scope = command.scope(&pinned_options, &pinned_switches);

    for (index, subcommand) in &chain {
        used[*index] = true;
        for (name, type_def) in &subcommand.types {
            types.insert(name, type_def.clone());
        }
        pinned_options = scope.pinned_options.clone();
        pinned_switches = scope.pinned_switches.clone();
        scope = subcommand.scope(&pinned_options, &pinned_switches);
    }

    hydrate_options(&scope, &types, argv, &mut result, &mut used)?;

    let mut path = vec![command.name.to_string()];
    for (_, subcommand) in &chain {
        path.push(subcommand.name.to_string());
    }
    result.insert("BARG_COMMAND".to_string(), Value::Array(path));

    if let Some(spare_var) = command.meta.as_ref().and_then(|meta| meta.spare_args_var) {
        let spare: Vec<String> = argv
            .iter()
            .enumerate()
            .filter(|(index, arg)| !used[*index] && !arg.starts_with('-'))
            .map(|(_, arg)| arg.clone())
            .collect();

        result.insert(
            format!("{spare_var}_COUNT"),
            Value::Scalar(spare.len().to_string()),
        );

        if !spare.is_empty() {
            result.insert(spare_var.to_string(), Value::Array(spare));
        }
    }

    let valid_flags = valid_flags(&scope);

    for (index, arg) in argv.iter().enumerate() {
        if !used[index] && arg.starts_with('-') && arg != "--" {
            return Err(HydrateError::UnknownFlag {
                flag: arg.clone(),
                suggestion: crate::report::closest(arg, &valid_flags).map(str::to_string),
            });
        }
    }

    Ok(result)
}

fn valid_flags(scope: &Scope<'_>) -> Vec<String> {
    let mut flags = Vec::new();

    for param in &scope.options {
        if let Some(short) = param.short {
            flags.push(format!("-{short}"));
        }
        if let Some(long) = param.long {
            flags.push(format!("--{long}"));
        }
    }

    for group in &scope.switches {
        for arg in &group.args {
            if let Some(short) = arg.short {
                flags.push(format!("-{short}"));
            }
            if let Some(long) = arg.long {
                flags.push(format!("--{long}"));
            }
        }
    }

    flags
}

fn option_signature(param: &Parameter<'_>) -> String {
    crate::help::option_signature(param.short, param.long, &type_name(param))
}

fn switch_arg_signature(arg: &SwitchArg<'_>) -> String {
    crate::help::option_signature(arg.short, arg.long, "flag")
}

fn type_name(param: &Parameter<'_>) -> String {
    param
        .type_ref
        .map(str::to_string)
        .or_else(|| {
            param
                .r#type
                .map(|value_type| value_type.as_str().to_string())
        })
        .unwrap_or_else(|| "value".to_string())
}

fn hydrate_options(
    scope: &Scope<'_>,
    types: &HashMap<&str, TypeDef<'_>>,
    argv: &[String],
    result: &mut BTreeMap<String, Value>,
    used: &mut [bool],
) -> Result<(), HydrateError> {
    for param in scope.options.iter().copied() {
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
                        .ok_or_else(|| HydrateError::MissingValue {
                            option: option_signature(param),
                        })?;

                    let value = validate_value(types, param, value)?;
                    result.insert(label.to_string(), Value::Scalar(value));
                }
            }
            Some(FlagMatch::Inline(index, value)) => {
                used[index] = true;
                let value = validate_value(types, param, value)?;
                result.insert(label.to_string(), Value::Scalar(value));
            }
            None => {
                if let Some(default) = param.def {
                    let value = validate_value(types, param, default.to_string())?;
                    result.insert(label.to_string(), Value::Scalar(value));
                } else if param.required {
                    return Err(HydrateError::MissingRequired {
                        option: option_signature(param),
                        detail: None,
                    });
                } else if param.r#type == Some(ValueType::Flag) {
                    result.insert(label.to_string(), Value::Scalar("false".to_string()));
                }
            }
        }
    }

    for group in scope.switches.iter().copied() {
        let label = group.label.unwrap_or("?");
        let mut found = None;
        let mut found_flag: Option<String> = None;

        for arg in &group.args {
            if let Some(FlagMatch::Bare(index)) = find_flag(argv, arg.short, arg.long) {
                used[index] = true;

                let signature = switch_arg_signature(arg);
                if let Some(previous) = &found_flag {
                    return Err(HydrateError::ConflictingSwitch {
                        first: previous.clone(),
                        second: signature,
                    });
                }

                found = Some(arg.value.unwrap_or(""));
                found_flag = Some(signature);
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
                    let members = group
                        .args
                        .iter()
                        .map(|arg| SwitchMember {
                            flag: switch_arg_signature(arg),
                            desc: arg.desc.unwrap_or("").to_string(),
                        })
                        .collect();

                    return Err(HydrateError::MissingSwitch {
                        name: group
                            .name
                            .map(str::to_string)
                            .or_else(|| group.label.map(str::to_string))
                            .unwrap_or_else(|| "switch".to_string()),
                        members,
                    });
                }
            }
        }
    }

    Ok(())
}

fn validate_value(
    types: &HashMap<&str, TypeDef<'_>>,
    param: &Parameter<'_>,
    value: String,
) -> Result<String, HydrateError> {
    if let Some(type_ref) = param.type_ref {
        let type_def = types
            .get(type_ref)
            .ok_or_else(|| HydrateError::UnknownType(type_ref.to_string()))?;

        return match crate::validate::validate(type_def, &value) {
            Ok(Some(transformed)) => Ok(transformed),
            Ok(None) => Ok(value),
            Err(error) => Err(HydrateError::Type {
                option: option_signature(param),
                value: value.clone(),
                detail: error.to_string(),
            }),
        };
    }

    match param.r#type {
        Some(ValueType::Int) | Some(ValueType::Pid) => {
            value.parse::<i64>().map_err(|_| HydrateError::Type {
                option: option_signature(param),
                value: value.clone(),
                detail: "expected an integer".to_string(),
            })?;
        }
        Some(ValueType::Num) => {
            value.parse::<f64>().map_err(|_| HydrateError::Type {
                option: option_signature(param),
                value: value.clone(),
                detail: "expected a number".to_string(),
            })?;
        }
        _ => {}
    }

    Ok(value)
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

/// Resolve the leading subcommand chain. Commands stack at the left of
/// options: the chain stops at the first flag or non-subcommand token.
fn resolve_subcommands<'a>(
    root: &'a Command<'a>,
    argv: &[String],
) -> Vec<(usize, &'a Command<'a>)> {
    let mut chain = Vec::new();
    let mut current = root;

    for (index, arg) in argv.iter().enumerate() {
        if arg.starts_with('-') {
            break;
        }

        if let Some(subcommand) = current.commands.get(arg.as_str()) {
            chain.push((index, subcommand));
            current = subcommand;
        } else {
            break;
        }
    }

    chain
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
        let parser = Parser::new(reader, &pool).unwrap();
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
            pin let v/verbose :flag => ENABLE_VERBOSE "Enable verbose logging"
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
                Err(HydrateError::MissingRequired {
                    option: "-t, --token <str>".to_string(),
                    detail: None,
                })
            );
        });
    }

    #[test]
    fn rejects_missing_value_even_with_default() {
        let spec = r#"{
            meta { name: "demo" }
            let a :str "x" => A "d"
        }"#;

        with_parsed(spec, |command| {
            let result = hydrate(command, &[]).unwrap();
            assert_eq!(result.get("A"), Some(&Value::Scalar("x".to_string())));

            for argv in [
                vec!["-a".to_string()],
                vec!["-a".to_string(), "--".to_string()],
                vec!["-a".to_string(), "--".to_string(), "y".to_string()],
            ] {
                assert!(matches!(
                    hydrate(command, &argv),
                    Err(HydrateError::MissingValue { .. })
                ));
            }
        });
    }

    #[test]
    fn validates_custom_types() {
        let spec = r#"{
            meta { name: "demo" }
            def quality: range 70..100
            let q/quality :quality "80" => QUALITY "Quality"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec!["--quality".to_string(), "85".to_string()];
            let result = hydrate(command, &argv).unwrap();
            assert_eq!(
                result.get("QUALITY"),
                Some(&Value::Scalar("85".to_string()))
            );

            let argv = vec!["--quality".to_string(), "200".to_string()];
            assert!(hydrate(command, &argv).is_err());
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
                Err(HydrateError::UnknownFlag {
                    flag: "--nope".to_string(),
                    suggestion: None,
                })
            );
        });
    }
}

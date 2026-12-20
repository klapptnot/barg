//! Turn a parsed command line into a result map keyed by the `=> NAME`
//! labels from the schema.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;

use crate::command::{
    Command, Parameter, Scope, SwitchArg, SwitchGroup, TypeDef, TypeId, TypeKind, ValueType,
};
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
    Shape {
        message: String,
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
            HydrateError::Shape { message } => write!(f, "{message}"),
        }
    }
}

impl Error for HydrateError {}

pub fn hydrate(
    command: &Command<'_>,
    argv: &[String],
) -> Result<BTreeMap<String, Value>, HydrateError> {
    // posix everything after `--` is positional
    let (argv, tail) = match argv.iter().position(|arg| arg == "--") {
        Some(index) => (&argv[..index], &argv[index + 1..]),
        None => (argv, &argv[..0]),
    };

    let chain = resolve_subcommands(command, argv);
    let mut types: HashMap<TypeId, TypeDef<'_>> = command.types.clone();
    let mut pinned_options: Vec<&Parameter<'_>> = Vec::new();
    let mut pinned_switches: Vec<&SwitchGroup<'_>> = Vec::new();
    let mut scope = command.scope(&pinned_options, &pinned_switches);

    for (_, subcommand) in &chain {
        for (id, type_def) in &subcommand.types {
            types.insert(*id, type_def.clone());
        }
        pinned_options = scope.pinned_options.clone();
        pinned_switches = scope.pinned_switches.clone();
        scope = subcommand.scope(&pinned_options, &pinned_switches);
    }

    // Expand joined short flags (`-fdi` -> `-f -d -i`, `-v4` -> `-v=4`).
    let expanded = expand_short_bundles(argv, &scope);
    let argv = expanded.as_slice();

    // Re-resolve the chain on the expanded argv so indices stay valid.
    let chain = resolve_subcommands(command, argv);
    types = command.types.clone();
    pinned_options = Vec::new();
    pinned_switches = Vec::new();
    scope = command.scope(&pinned_options, &pinned_switches);

    for (_, subcommand) in &chain {
        for (id, type_def) in &subcommand.types {
            types.insert(*id, type_def.clone());
        }
        pinned_options = scope.pinned_options.clone();
        pinned_switches = scope.pinned_switches.clone();
        scope = subcommand.scope(&pinned_options, &pinned_switches);
    }

    let mut result = BTreeMap::new();
    let mut used = vec![false; argv.len()];

    for (index, _) in &chain {
        used[*index] = true;
    }

    hydrate_options(&scope, &types, argv, &mut result, &mut used)?;

    let mut path = vec![command.name.to_string()];
    for (_, subcommand) in &chain {
        path.push(subcommand.name.to_string());
    }
    result.insert("BARG_COMMAND".to_string(), Value::Array(path));

    let current = chain.last().map(|(_, cmd)| *cmd).unwrap_or(command);

    let spare: Vec<String> = argv
        .iter()
        .enumerate()
        .filter(|(index, arg)| !used[*index] && !arg.starts_with('-'))
        .map(|(_, arg)| arg.clone())
        .chain(tail.iter().cloned())
        .collect();

    let valid_flags = valid_flags(&scope);

    for (index, arg) in argv.iter().enumerate() {
        if !used[index] && arg.starts_with('-') {
            return Err(HydrateError::UnknownFlag {
                flag: arg.clone(),
                suggestion: crate::report::closest(arg, &valid_flags).map(str::to_string),
            });
        }
    }

    validate_shape(&current.shape, &types, &spare)?;

    let spare_var = current
        .meta
        .as_ref()
        .and_then(|meta| meta.spare_args_var)
        .or_else(|| command.meta.as_ref().and_then(|meta| meta.spare_args_var))
        .unwrap_or("BARG_SPARE");

    result.insert(
        format!("{spare_var}_COUNT"),
        Value::Scalar(spare.len().to_string()),
    );
    result.insert(spare_var.to_string(), Value::Array(spare));

    Ok(result)
}

enum ShortKind {
    Flag,
    Value,
}

fn short_kind(scope: &Scope<'_>, ch: char) -> Option<ShortKind> {
    for param in &scope.options {
        if param.short == Some(ch) {
            return Some(if param.r#type == Some(ValueType::Flag) {
                ShortKind::Flag
            } else {
                ShortKind::Value
            });
        }
    }

    for group in &scope.switches {
        for arg in &group.args {
            if arg.short == Some(ch) {
                return Some(if arg.r#type.is_some() {
                    ShortKind::Value
                } else {
                    ShortKind::Flag
                });
            }
        }
    }

    None
}

fn expand_short_bundles(argv: &[String], scope: &Scope<'_>) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());

    for arg in argv {
        if !arg.starts_with('-') || arg.starts_with("--") || arg == "-" || arg.contains('=') {
            out.push(arg.clone());
            continue;
        }

        let chars: Vec<char> = arg[1..].chars().collect();
        if chars.len() <= 1 {
            out.push(arg.clone());
            continue;
        }

        let mut index = 0;
        while index < chars.len() {
            let ch = chars[index];
            match short_kind(scope, ch) {
                Some(ShortKind::Flag) => {
                    out.push(format!("-{ch}"));
                    index += 1;
                }
                Some(ShortKind::Value) => {
                    let rest: String = chars[index + 1..].iter().collect();
                    if rest.is_empty() {
                        out.push(format!("-{ch}"));
                    } else {
                        out.push(format!("-{ch}={rest}"));
                    }
                    index = chars.len();
                }
                None => {
                    out.push(format!("-{ch}"));
                    index += 1;
                }
            }
        }
    }

    out
}

fn validate_shape(
    shape: &crate::command::ParamShape<'_>,
    types: &HashMap<TypeId, TypeDef<'_>>,
    positionals: &[String],
) -> Result<(), HydrateError> {
    if !shape.declared {
        return Ok(());
    }

    let fixed = shape.fixed.as_deref().unwrap_or(&[]);
    let fixed_len = fixed.len();

    if positionals.len() < fixed_len {
        return Err(HydrateError::Shape {
            message: format!(
                "expected at least {fixed_len} positional argument(s), got {}",
                positionals.len()
            ),
        });
    }

    if shape.variaditic.is_none() && positionals.len() > fixed_len {
        return Err(HydrateError::Shape {
            message: format!(
                "expected exactly {fixed_len} positional argument(s), got {}",
                positionals.len()
            ),
        });
    }

    for (index, (type_name, value)) in fixed.iter().zip(positionals.iter()).enumerate() {
        validate_positional(types, type_name, value, index)?;
    }

    if let Some(variadic_type) = shape.variaditic {
        for (offset, value) in positionals[fixed_len..].iter().enumerate() {
            validate_positional(types, variadic_type, value, fixed_len + offset)?;
        }
    }

    Ok(())
}

fn validate_positional(
    types: &HashMap<TypeId, TypeDef<'_>>,
    type_name: &str,
    value: &str,
    index: usize,
) -> Result<(), HydrateError> {
    match type_name {
        "str" => Ok(()),
        "int" | "pid" => {
            value.parse::<i64>().map_err(|_| HydrateError::Shape {
                message: format!(
                    "positional {}: expected an integer, got '{value}'",
                    index + 1
                ),
            })?;
            Ok(())
        }
        "num" => {
            value.parse::<f64>().map_err(|_| HydrateError::Shape {
                message: format!("positional {}: expected a number, got '{value}'", index + 1),
            })?;
            Ok(())
        }
        "flag" => Ok(()),
        custom => {
            let Some(type_def) = types.values().find(|type_def| type_def.name == custom) else {
                return Err(HydrateError::UnknownType(custom.to_string()));
            };
            crate::validate::validate(type_def, value).map_err(|error| HydrateError::Shape {
                message: format!("positional {}: {error}", index + 1),
            })?;
            Ok(())
        }
    }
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

fn option_signature(param: &Parameter<'_>, types: &HashMap<TypeId, TypeDef<'_>>) -> String {
    crate::help::option_signature(param.short, param.long, &type_name(param, types))
}

fn switch_arg_signature(arg: &SwitchArg<'_>, types: &HashMap<TypeId, TypeDef<'_>>) -> String {
    let type_name = match arg.r#type {
        Some(ValueType::Custom(id)) => types
            .get(&id)
            .map(|type_def| type_def.name.to_string())
            .unwrap_or_else(|| "custom".to_string()),
        Some(value_type) => value_type.as_str().to_string(),
        None => "flag".to_string(),
    };
    crate::help::option_signature(arg.short, arg.long, &type_name)
}

fn list_element(
    types: &HashMap<TypeId, TypeDef<'_>>,
    value_type: Option<ValueType>,
) -> Option<ValueType> {
    match value_type {
        Some(ValueType::Custom(id)) => types
            .get(&id)
            .filter(|type_def| type_def.kind == TypeKind::List)
            .and_then(|type_def| type_def.element),
        _ => None,
    }
}

fn value_type_name(value_type: ValueType, types: &HashMap<TypeId, TypeDef<'_>>) -> String {
    match value_type {
        ValueType::Custom(id) => types
            .get(&id)
            .map(|type_def| type_def.name.to_string())
            .unwrap_or_else(|| "custom".to_string()),
        value_type => value_type.as_str().to_string(),
    }
}

fn type_name(param: &Parameter<'_>, types: &HashMap<TypeId, TypeDef<'_>>) -> String {
    if let Some(element) = list_element(types, param.r#type) {
        return format!("{}...", value_type_name(element, types));
    }

    match param.r#type {
        Some(value_type) => value_type_name(value_type, types),
        None => "value".to_string(),
    }
}

fn hydrate_options(
    scope: &Scope<'_>,
    types: &HashMap<TypeId, TypeDef<'_>>,
    argv: &[String],
    result: &mut BTreeMap<String, Value>,
    used: &mut [bool],
) -> Result<(), HydrateError> {
    for param in scope.options.iter().copied() {
        let label = param.label.unwrap_or("?");

        if let Some(element) = list_element(types, param.r#type) {
            let mut values = Vec::new();
            let mut found = false;

            for matched in find_all_flags(argv, param.short, param.long) {
                found = true;
                let (index, inline) = match matched {
                    FlagMatch::Bare(index) => (index, None),
                    FlagMatch::Inline(index, value) => (index, Some(value)),
                };
                used[index] = true;

                let raw = match inline {
                    Some(value) => value,
                    None => {
                        let value_index = next_value_index(argv, index);
                        if let Some(value_index) = value_index {
                            used[value_index] = true;
                        }
                        value_index
                            .map(|value_index| argv[value_index].clone())
                            .ok_or_else(|| HydrateError::MissingValue {
                                option: option_signature(param, types),
                            })?
                    }
                };

                let value = validate_typed_value(
                    types,
                    Some(element),
                    option_signature(param, types),
                    raw,
                )?;
                values.push(value);
            }

            if !found && param.required {
                return Err(HydrateError::MissingRequired {
                    option: option_signature(param, types),
                    detail: None,
                });
            }

            result.insert(label.to_string(), Value::Array(values));
            continue;
        }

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
                            option: option_signature(param, types),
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
                        option: option_signature(param, types),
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
        let mut found: Option<(String, String)> = None;
        let mut found_flag: Option<String> = None;

        for arg in &group.args {
            let Some(matched) = find_flag(argv, arg.short, arg.long) else {
                continue;
            };

            let (index, inline_value) = match matched {
                FlagMatch::Bare(index) => (index, None),
                FlagMatch::Inline(index, value) => (index, Some(value)),
            };
            used[index] = true;

            let signature = switch_arg_signature(arg, types);
            if let Some(previous) = &found_flag {
                return Err(HydrateError::ConflictingSwitch {
                    first: previous.clone(),
                    second: signature,
                });
            }

            let flag_name = match (arg.long, arg.short) {
                (Some(long), _) => long.to_string(),
                (None, Some(short)) => short.to_string(),
                (None, None) => String::new(),
            };

            let value = if arg.r#type.is_some() {
                let raw = match inline_value {
                    Some(value) => value,
                    None => {
                        if let Some(value_index) = next_value_index(argv, index) {
                            used[value_index] = true;
                            argv[value_index].clone()
                        } else if let Some(default) = arg.def {
                            default.to_string()
                        } else {
                            return Err(HydrateError::MissingValue {
                                option: signature.clone(),
                            });
                        }
                    }
                };
                validate_typed_value(types, arg.r#type, signature.clone(), raw)?
            } else {
                arg.value.unwrap_or("").to_string()
            };

            found = Some((flag_name, value));
            found_flag = Some(signature);
        }

        match found {
            Some((flag_name, value)) => {
                if let Some(value_label) = group.value_label {
                    result.insert(label.to_string(), Value::Scalar(flag_name));
                    result.insert(value_label.to_string(), Value::Scalar(value));
                } else {
                    result.insert(label.to_string(), Value::Scalar(value));
                }
            }
            None => {
                if let Some(default) = group.def {
                    if let Some(value_label) = group.value_label {
                        result.insert(label.to_string(), Value::Scalar(String::new()));
                        result.insert(value_label.to_string(), Value::Scalar(default.to_string()));
                    } else {
                        result.insert(label.to_string(), Value::Scalar(default.to_string()));
                    }
                } else if group.required {
                    let members = group
                        .args
                        .iter()
                        .map(|arg| SwitchMember {
                            flag: switch_arg_signature(arg, types),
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
    types: &HashMap<TypeId, TypeDef<'_>>,
    param: &Parameter<'_>,
    value: String,
) -> Result<String, HydrateError> {
    validate_typed_value(types, param.r#type, option_signature(param, types), value)
}

fn validate_typed_value(
    types: &HashMap<TypeId, TypeDef<'_>>,
    value_type: Option<ValueType>,
    option: String,
    value: String,
) -> Result<String, HydrateError> {
    if let Some(ValueType::Custom(id)) = value_type {
        let type_def = types
            .get(&id)
            .ok_or_else(|| HydrateError::UnknownType(format!("type {}", id.0)))?;

        return match crate::validate::validate(type_def, &value) {
            Ok(Some(transformed)) => Ok(transformed),
            Ok(None) => Ok(value),
            Err(error) => Err(HydrateError::Type {
                option,
                value: value.clone(),
                detail: error.to_string(),
            }),
        };
    }

    match value_type {
        Some(ValueType::Int) | Some(ValueType::Pid) => {
            value.parse::<i64>().map_err(|_| HydrateError::Type {
                option: option.clone(),
                value: value.clone(),
                detail: "expected an integer".to_string(),
            })?;
        }
        Some(ValueType::Num) => {
            value.parse::<f64>().map_err(|_| HydrateError::Type {
                option: option.clone(),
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

fn find_all_flags(argv: &[String], short: Option<char>, long: Option<&str>) -> Vec<FlagMatch> {
    let short = short.map(|short| format!("-{short}"));
    let long = long.map(|long| format!("--{long}"));
    let mut matches = Vec::new();

    for (index, arg) in argv.iter().enumerate() {
        if let Some(long) = &long {
            if arg == long {
                matches.push(FlagMatch::Bare(index));
                continue;
            }
            if let Some(value) = arg.strip_prefix(&format!("{long}=")) {
                matches.push(FlagMatch::Inline(index, value.to_string()));
                continue;
            }
        }

        if let Some(short) = &short {
            if arg == short {
                matches.push(FlagMatch::Bare(index));
                continue;
            }
            if let Some(value) = arg.strip_prefix(&format!("{short}=")) {
                matches.push(FlagMatch::Inline(index, value.to_string()));
                continue;
            }
        }
    }

    matches
}

fn next_value_index(argv: &[String], index: usize) -> Option<usize> {
    let next = index + 1;

    if next < argv.len() && !argv[next].starts_with('-') {
        Some(next)
    } else {
        None
    }
}

/// Resolve the leading subcommand chain, skipping flags recognized in the
/// current scope. Commands stack at the left of options.
fn resolve_subcommands<'a>(
    root: &'a Command<'a>,
    argv: &[String],
) -> Vec<(usize, &'a Command<'a>)> {
    let mut chain = Vec::new();
    let mut current = root;
    let mut pinned_options: Vec<&'a Parameter<'a>> = Vec::new();
    let mut pinned_switches: Vec<&'a SwitchGroup<'a>> = Vec::new();
    let mut scope = current.scope(&pinned_options, &pinned_switches);
    let mut index = 0;

    while index < argv.len() {
        let arg = &argv[index];

        if arg.starts_with('-') {
            if let Some(takes_value) = recognized_flag(&scope, current, arg) {
                index += if takes_value && !arg.contains('=') {
                    2
                } else {
                    1
                };
                continue;
            }
            break;
        }

        if let Some(subcommand) = current.commands.get(arg.as_str()) {
            chain.push((index, subcommand));
            pinned_options = scope.pinned_options.clone();
            pinned_switches = scope.pinned_switches.clone();
            current = subcommand;
            scope = current.scope(&pinned_options, &pinned_switches);
            index += 1;
        } else {
            break;
        }
    }

    chain
}

/// Whether `arg` is a flag in `scope`, and whether it consumes the next
/// argument as its value.
fn recognized_flag(scope: &Scope<'_>, command: &Command<'_>, arg: &str) -> Option<bool> {
    let (name, inline) = match arg.split_once('=') {
        Some((name, _)) => (name, true),
        None => (arg, false),
    };

    for param in &scope.options {
        if param.short.is_some_and(|short| name == format!("-{short}"))
            || param.long.is_some_and(|long| name == format!("--{long}"))
        {
            return Some(param.r#type != Some(ValueType::Flag) && !inline);
        }
    }

    for group in &scope.switches {
        for arg in &group.args {
            if arg.short.is_some_and(|short| name == format!("-{short}"))
                || arg.long.is_some_and(|long| name == format!("--{long}"))
            {
                return Some(arg.r#type.is_some() && !inline);
            }
        }
    }

    if let Some(help) = &command.help {
        if !help.disabled
            && (help.short.is_some_and(|short| name == format!("-{short}"))
                || help.long.is_some_and(|long| name == format!("--{long}")))
        {
            return Some(false);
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
    fn hydrates_value_taking_switch() {
        let spec = r#"{
            meta { name: "demo" }
            def duration: enum ["1d" "1 day", "12h41m" "12h41m"]
            let switch "mode" => MODE_FLAG MODE_VALUE {
                r/remove :duration "1d" "Remove duration"
                a/add :duration "1d" "Add duration"
            }
        }"#;

        with_parsed(spec, |command| {
            let group = command.switch.values().next().unwrap();
            assert_eq!(group.args[0].def, Some("1d"));

            let argv = vec!["-r".to_string(), "12h41m".to_string()];
            let result = hydrate(command, &argv).unwrap();
            assert_eq!(
                result.get("MODE_FLAG"),
                Some(&Value::Scalar("remove".to_string()))
            );
            assert_eq!(
                result.get("MODE_VALUE"),
                Some(&Value::Scalar("12h41m".to_string()))
            );

            let argv = vec!["-r".to_string()];
            let result = hydrate(command, &argv).unwrap();
            assert_eq!(
                result.get("MODE_VALUE"),
                Some(&Value::Scalar("1d".to_string()))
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
                Err(HydrateError::UnknownFlag {
                    flag: "--nope".to_string(),
                    suggestion: None,
                })
            );
        });
    }

    #[test]
    fn hydrates_repeated_list_option() {
        let spec = r#"{
            meta { name: "demo" }
            def coord: "(-?\d+)x(-?\d+)" -> "({1}, {2})"
            def coords: list coord
            let c/coords :coords => COORDINATES "Coordinates"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec![
                "-c".to_string(),
                "2x32".to_string(),
                "-c".to_string(),
                "43x57".to_string(),
            ];
            let result = hydrate(command, &argv).unwrap();

            assert_eq!(
                result.get("COORDINATES"),
                Some(&Value::Array(vec![
                    "(2, 32)".to_string(),
                    "(43, 57)".to_string(),
                ]))
            );
        });
    }

    #[test]
    fn list_option_absent_is_empty() {
        let spec = r#"{
            meta { name: "demo" }
            def tags: list str
            let t/tag :tags => TAGS "Tags"
        }"#;

        with_parsed(spec, |command| {
            let result = hydrate(command, &[]).unwrap();
            assert_eq!(result.get("TAGS"), Some(&Value::Array(Vec::new())));
        });
    }

    #[test]
    fn required_list_option_missing() {
        let spec = r#"{
            meta { name: "demo" }
            def coord: "(-?\d+)x(-?\d+)" -> "({1}, {2})"
            def coords: list coord
            set c/coords :coords => COORDINATES "Coordinates"
        }"#;

        with_parsed(spec, |command| {
            assert_eq!(
                hydrate(command, &[]),
                Err(HydrateError::MissingRequired {
                    option: "-c, --coords <coord...>".to_string(),
                    detail: None,
                })
            );
        });
    }

    #[test]
    fn list_option_joint_forms() {
        let spec = r#"{
            meta { name: "demo" }
            def tags: list str
            let j/json :flag => JSON "JSON"
            let s/tag :tags => TAGS "Tags"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec![
                "-jsNapp".to_string(),
                "-s=foo".to_string(),
                "--tag=bar".to_string(),
            ];
            let result = hydrate(command, &argv).unwrap();

            assert_eq!(
                result.get("TAGS"),
                Some(&Value::Array(vec![
                    "Napp".to_string(),
                    "foo".to_string(),
                    "bar".to_string(),
                ]))
            );
            assert_eq!(result.get("JSON"), Some(&Value::Scalar("true".to_string())));
        });
    }

    #[test]
    fn list_option_validates_each_element() {
        let spec = r#"{
            meta { name: "demo" }
            def quality: range 70..100
            def qualities: list quality
            let q/quality :qualities => QUALITIES "Qualities"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec![
                "-q".to_string(),
                "80".to_string(),
                "-q".to_string(),
                "200".to_string(),
            ];
            assert_eq!(
                hydrate(command, &argv),
                Err(HydrateError::Type {
                    option: "-q, --quality <quality...>".to_string(),
                    value: "200".to_string(),
                    detail: "expected a value in 70..100".to_string(),
                })
            );
        });
    }

    #[test]
    fn list_option_enum_element() {
        let spec = r#"{
            meta { name: "demo" }
            def color: enum ["red", "green", "blue"]
            def colors: list color
            let C/colors :colors => COLORS "Colors"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec![
                "-C".to_string(),
                "red".to_string(),
                "-C".to_string(),
                "blue".to_string(),
            ];
            let result = hydrate(command, &argv).unwrap();
            assert_eq!(
                result.get("COLORS"),
                Some(&Value::Array(vec!["red".to_string(), "blue".to_string()]))
            );

            let argv = vec!["-C".to_string(), "pink".to_string()];
            assert!(matches!(
                hydrate(command, &argv),
                Err(HydrateError::Type { .. })
            ));
        });
    }

    #[test]
    fn repeated_non_list_flag_still_fails() {
        let spec = r#"{
            meta { name: "demo" }
            let f/force :flag => FORCE "Force"
        }"#;

        with_parsed(spec, |command| {
            let argv = vec!["-f".to_string(), "-f".to_string()];
            assert!(matches!(
                hydrate(command, &argv),
                Err(HydrateError::UnknownFlag { .. })
            ));
        });
    }
}

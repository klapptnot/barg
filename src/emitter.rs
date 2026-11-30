//! Emit parsed argument results as shell code, Python, or JSON.
//!
//! Formats:
//! - `bash3` (default): plain assignments and indexed arrays; associative
//!   values are emitted as `<name>_keys` / `<name>_values` pairs.
//! - `bash4`: `declare -a` for arrays and `declare -A` for associative values.
//! - `python3`: Python literals.
//! - `json`: a JSON object.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Scalar(String),
    Array(Vec<String>),
    Assoc(Vec<(String, String)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Bash3,
    Bash4,
    Python3,
    Json,
}

impl Format {
    pub fn parse(value: &str) -> Result<Self, EmitError> {
        match value {
            "bash3" | "bash" | "sh" => Ok(Format::Bash3),
            "bash4" => Ok(Format::Bash4),
            "python3" | "python" | "py" => Ok(Format::Python3),
            "json" => Ok(Format::Json),
            _ => Err(EmitError::UnknownFormat(value.to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmitError {
    UnknownFormat(String),
}

impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EmitError::UnknownFormat(format) => write!(f, "unknown output format: {format}"),
        }
    }
}

impl Error for EmitError {}

pub fn emit(format: Format, result: &BTreeMap<String, Value>) -> String {
    match format {
        Format::Bash3 => emit_bash3(result),
        Format::Bash4 => emit_bash4(result),
        Format::Python3 => emit_python3(result),
        Format::Json => emit_json(result),
    }
}

fn emit_bash3(result: &BTreeMap<String, Value>) -> String {
    let mut out = String::new();

    for (name, value) in result {
        match value {
            Value::Scalar(value) => {
                out.push_str(&format!("{}={}\n", name, shell_quote(value)));
            }
            Value::Array(values) => {
                out.push_str(&format!("{}=(", name));
                push_shell_list(&mut out, values);
                out.push_str(")\n");
            }
            Value::Assoc(entries) => {
                out.push_str(&format!("{}_keys=(", name));
                for (index, (key, _)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(' ');
                    }
                    out.push_str(&shell_quote(key));
                }
                out.push_str(")\n");

                out.push_str(&format!("{}_values=(", name));
                for (index, (_, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(' ');
                    }
                    out.push_str(&shell_quote(value));
                }
                out.push_str(")\n");
            }
        }
    }

    out
}

fn emit_bash4(result: &BTreeMap<String, Value>) -> String {
    let mut out = String::new();

    for (name, value) in result {
        match value {
            Value::Scalar(value) => {
                out.push_str(&format!("{}={}\n", name, shell_quote(value)));
            }
            Value::Array(values) => {
                out.push_str(&format!("declare -a {}=(", name));
                push_shell_list(&mut out, values);
                out.push_str(")\n");
            }
            Value::Assoc(entries) => {
                out.push_str(&format!("declare -A {}=(", name));
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(' ');
                    }
                    out.push_str(&format!("[{}]={}", shell_quote(key), shell_quote(value)));
                }
                out.push_str(")\n");
            }
        }
    }

    out
}

fn emit_python3(result: &BTreeMap<String, Value>) -> String {
    let mut out = String::from("{");

    for (index, (name, value)) in result.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&format!("{}: {}", python_string(name), python_value(value)));
    }

    out.push('}');
    out
}

fn emit_json(result: &BTreeMap<String, Value>) -> String {
    let mut out = String::from("{");

    for (index, (name, value)) in result.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&format!("{}:{}", json_string(name), json_value(value)));
    }

    out.push('}');
    out
}

fn push_shell_list(out: &mut String, values: &[String]) {
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(&shell_quote(value));
    }
}

fn python_value(value: &Value) -> String {
    match value {
        Value::Scalar(value) => python_string(value),
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|value| python_string(value))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Assoc(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(key, value)| format!("{}: {}", python_string(key), python_string(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn json_value(value: &Value) -> String {
    match value {
        Value::Scalar(value) => json_string(value),
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|value| json_string(value))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Assoc(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(key, value)| format!("{}:{}", json_string(key), json_string(value)))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }

    if value.chars().all(|ch| {
        ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '_' | '-' | '.' | '/' | ':' | '@' | '%' | '+' | '=' | ','
            )
    }) {
        return value.to_string();
    }

    format!("'{}'", value.replace('\'', "'\\''"))
}

fn python_string(value: &str) -> String {
    let mut out = String::from("\"");

    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch => out.push(ch),
        }
    }

    out.push('"');
    out
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");

    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }

    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result() -> BTreeMap<String, Value> {
        let mut result = BTreeMap::new();
        result.insert("NAME".to_string(), Value::Scalar("forge".to_string()));
        result.insert("JOBS".to_string(), Value::Scalar("4".to_string()));
        result.insert(
            "TAGS".to_string(),
            Value::Array(vec!["a".to_string(), "b".to_string()]),
        );
        result
    }

    #[test]
    fn emits_bash3() {
        assert_eq!(
            emit(Format::Bash3, &result()),
            "JOBS=4\nNAME=forge\nTAGS=(a b)\n"
        );
    }

    #[test]
    fn emits_bash3_assoc_as_key_value_arrays() {
        let mut result = BTreeMap::new();
        result.insert(
            "MAP".to_string(),
            Value::Assoc(vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "2".to_string()),
            ]),
        );

        assert_eq!(
            emit(Format::Bash3, &result),
            "MAP_keys=(a b)\nMAP_values=(1 2)\n"
        );
    }

    #[test]
    fn emits_bash4_assoc() {
        let mut result = BTreeMap::new();
        result.insert(
            "MAP".to_string(),
            Value::Assoc(vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "2".to_string()),
            ]),
        );

        assert_eq!(
            emit(Format::Bash4, &result),
            "declare -A MAP=([a]=1 [b]=2)\n"
        );
    }

    #[test]
    fn emits_python3() {
        assert_eq!(
            emit(Format::Python3, &result()),
            "{\"JOBS\": \"4\", \"NAME\": \"forge\", \"TAGS\": [\"a\", \"b\"]}"
        );
    }

    #[test]
    fn emits_json() {
        assert_eq!(
            emit(Format::Json, &result()),
            "{\"JOBS\":\"4\",\"NAME\":\"forge\",\"TAGS\":[\"a\",\"b\"]}"
        );
    }

    #[test]
    fn quotes_shell_values() {
        let mut result = BTreeMap::new();
        result.insert(
            "MESSAGE".to_string(),
            Value::Scalar("it's fine".to_string()),
        );

        assert_eq!(emit(Format::Bash3, &result), "MESSAGE='it'\\''s fine'\n");
    }
}

//! A flat, serializable view of the metadata the help renderer needs.
//!
//! `Command` is the parsed AST. `HelpSpec` is a flat projection of the metadata
//! needed for help and completions, built with [`HelpSpec::from_command`].
//! Keeping it separate means the renderer does not need to walk the full
//! `Command` tree.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use crate::command::{
    Command, HelpBinding, Parameter, SwitchGroup, TypeDef, TypeId, TypeKind, ValueType,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelpSpec {
    pub program: String,
    pub summary: Option<String>,
    /// The scope's help flag; `None` means no help flag (`help -`).
    pub help: Option<HelpFlagSpec>,
    pub subcommand_required: bool,
    pub show_defaults: bool,
    pub epilog: Option<String>,
    pub shape: Option<ShapeSpec>,
    pub subcommands: Vec<SubcommandSpec>,
    pub options: Vec<OptionSpec>,
    pub switches: Vec<SwitchSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpFlagSpec {
    pub short: Option<char>,
    pub long: Option<String>,
    pub ident: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShapeSpec {
    pub fixed: Vec<String>,
    pub variadic: Option<String>,
    /// Enum values for each fixed positional type (empty when not an enum).
    pub fixed_values: Vec<Vec<ValueItem>>,
    /// Enum values for the variadic positional type (empty when not an enum).
    pub variadic_values: Vec<ValueItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubcommandSpec {
    pub name: String,
    pub help: HelpSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionSpec {
    pub short: Option<char>,
    pub long: Option<String>,
    pub type_name: String,
    pub required: bool,
    pub default: Option<String>,
    pub desc: Option<String>,
    /// How values for this option should be completed. `None` means the
    /// engine returns nothing when a value is expected (the fixed `barg.sh`
    /// behavior); future schema features can add new variants here.
    pub value_completion: ValueCompletion,
    /// Whether this option is a list type and may be repeated.
    pub list: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueItem {
    pub value: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ValueCompletion {
    #[default]
    None,
    Values(Vec<ValueItem>),
    /// Complete running process IDs, with the command line as the description.
    Pids,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchSpec {
    pub name: Option<String>,
    pub label: Option<String>,
    pub value_label: Option<String>,
    pub required: bool,
    pub args: Vec<SwitchArgSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchArgSpec {
    pub short: Option<char>,
    pub long: Option<String>,
    /// `Some` when this switch arg takes a value.
    pub type_name: Option<String>,
    pub value_completion: ValueCompletion,
    pub desc: Option<String>,
}

impl HelpSpec {
    /// Flatten a parsed `Command` tree into a serializable help model.
    pub fn from_command(command: &Command<'_>) -> Self {
        Self::from_command_with_types(command, &HashMap::new(), &[], &[], None)
    }

    fn from_command_with_types(
        command: &Command<'_>,
        inherited: &HashMap<TypeId, TypeDef<'_>>,
        inherited_pinned_options: &[&Parameter<'_>],
        inherited_pinned_switches: &[&SwitchGroup<'_>],
        inherited_help: Option<&HelpBinding<'_>>,
    ) -> Self {
        let mut types: HashMap<TypeId, TypeDef<'_>> = inherited.clone();
        for (id, type_def) in &command.types {
            types.insert(*id, type_def.clone());
        }

        let scope = command.scope(inherited_pinned_options, inherited_pinned_switches);
        let meta = command.meta.as_ref();

        let help_binding = match command.help.as_ref() {
            Some(help) => *help,
            None => match inherited_help {
                Some(help) => *help,
                None => HelpBinding::builtin(),
            },
        };
        let help = if help_binding.disabled {
            None
        } else {
            Some(HelpFlagSpec {
                short: help_binding.short,
                long: help_binding.long.map(str::to_string),
                ident: help_binding.ident.map(str::to_string),
                text: help_binding.text.to_string(),
            })
        };
        let child_help = if command.help_pinned {
            command.help.as_ref()
        } else {
            inherited_help
        };

        let mut subcommands: Vec<SubcommandSpec> = command
            .commands
            .iter()
            .map(|(name, sub)| SubcommandSpec {
                name: (*name).to_string(),
                help: HelpSpec::from_command_with_types(
                    sub,
                    &types,
                    &scope.pinned_options,
                    &scope.pinned_switches,
                    child_help,
                ),
            })
            .collect();
        subcommands.sort_by(|a, b| a.name.cmp(&b.name));

        let mut options: Vec<OptionSpec> = scope
            .options
            .iter()
            .map(|param| {
                let (type_name, value_completion) = type_name_and_completion(&types, param.r#type);
                let list = matches!(param.r#type, Some(ValueType::Custom(id))
                    if types
                        .get(&id)
                        .is_some_and(|type_def| type_def.kind == TypeKind::List));
                OptionSpec {
                    short: param.short,
                    long: param.long.map(str::to_string),
                    type_name,
                    required: param.required,
                    default: param.def.map(str::to_string),
                    desc: param.desc.map(str::to_string),
                    value_completion,
                    list,
                }
            })
            .collect();
        options.sort_by_cached_key(option_sort_key);

        let mut switches: Vec<SwitchSpec> = scope
            .switches
            .iter()
            .map(|group| SwitchSpec {
                name: group.name.map(str::to_string),
                label: group.label.map(str::to_string),
                value_label: group.value_label.map(str::to_string),
                required: group.required,
                args: group
                    .args
                    .iter()
                    .map(|arg| {
                        let (type_name, value_completion) = match arg.r#type {
                            Some(value_type) => {
                                let (name, completion) =
                                    type_name_and_completion(&types, Some(value_type));
                                (Some(name), completion)
                            }
                            None => (None, ValueCompletion::None),
                        };
                        SwitchArgSpec {
                            short: arg.short,
                            long: arg.long.map(str::to_string),
                            type_name,
                            value_completion,
                            desc: arg.desc.map(str::to_string),
                        }
                    })
                    .collect(),
            })
            .collect();
        switches.sort_by_cached_key(switch_sort_key);

        Self {
            program: command.name.to_string(),
            summary: meta.and_then(|meta| meta.desc).map(str::to_string),
            help,
            subcommand_required: meta.map(|meta| meta.subcommand_required).unwrap_or(false),
            show_defaults: meta.map(|meta| meta.show_defaults).unwrap_or(false),
            epilog: meta.and_then(|meta| meta.epilog).map(str::to_string),
            shape: if command.shape.declared {
                let fixed: Vec<String> = command
                    .shape
                    .fixed
                    .as_ref()
                    .map(|fixed| fixed.iter().map(|name| name.to_string()).collect())
                    .unwrap_or_default();
                let fixed_values: Vec<Vec<ValueItem>> = command
                    .shape
                    .fixed
                    .as_ref()
                    .map(|fixed| fixed.iter().map(|name| enum_values(&types, name)).collect())
                    .unwrap_or_default();
                let variadic = command.shape.variaditic.map(|name| name.to_string());
                let variadic_values = command
                    .shape
                    .variaditic
                    .map(|name| enum_values(&types, name))
                    .unwrap_or_default();

                Some(ShapeSpec {
                    fixed,
                    variadic,
                    fixed_values,
                    variadic_values,
                })
            } else {
                None
            },
            subcommands,
            options,
            switches,
        }
    }

    /// Serialize this model into a compact, self-describing byte blob.
    pub fn encode(&self) -> Vec<u8> {
        let mut encoder = Encoder::new();
        self.encode_into(&mut encoder);
        encoder.finish()
    }

    /// Deserialize a model produced by [`HelpSpec::encode`].
    pub fn decode(bytes: &[u8]) -> Result<Self, HelpSpecError> {
        let mut decoder = Decoder::new(bytes);
        let spec = Self::decode_from(&mut decoder)?;

        if decoder.remaining() != 0 {
            return Err(HelpSpecError::TrailingBytes);
        }

        Ok(spec)
    }

    fn encode_into(&self, encoder: &mut Encoder) {
        encoder.string(&self.program);
        encoder.opt_string(self.summary.as_deref());
        match &self.help {
            Some(help) => {
                encoder.bool(true);
                encoder.opt_char(help.short);
                encoder.opt_string(help.long.as_deref());
                encoder.opt_string(help.ident.as_deref());
                encoder.string(&help.text);
            }
            None => encoder.bool(false),
        }
        encoder.bool(self.subcommand_required);
        encoder.bool(self.show_defaults);
        encoder.opt_string(self.epilog.as_deref());

        match &self.shape {
            Some(shape) => {
                encoder.u8(1);
                encoder.u32(shape.fixed.len() as u32);
                for fixed in &shape.fixed {
                    encoder.string(fixed);
                }
                encoder.opt_string(shape.variadic.as_deref());

                encoder.u32(shape.fixed_values.len() as u32);
                for values in &shape.fixed_values {
                    encoder.u32(values.len() as u32);
                    for item in values {
                        encoder.string(&item.value);
                        encoder.opt_string(item.description.as_deref());
                    }
                }

                encoder.u32(shape.variadic_values.len() as u32);
                for item in &shape.variadic_values {
                    encoder.string(&item.value);
                    encoder.opt_string(item.description.as_deref());
                }
            }
            None => encoder.u8(0),
        }

        encoder.u32(self.subcommands.len() as u32);
        for subcommand in &self.subcommands {
            encoder.string(&subcommand.name);
            let nested = subcommand.help.encode();
            encoder.u32(nested.len() as u32);
            encoder.bytes(&nested);
        }

        encoder.u32(self.options.len() as u32);
        for option in &self.options {
            encoder.opt_char(option.short);
            encoder.opt_string(option.long.as_deref());
            encoder.string(&option.type_name);
            encoder.bool(option.required);
            encoder.opt_string(option.default.as_deref());
            encoder.opt_string(option.desc.as_deref());
            encoder.value_completion(&option.value_completion);
            encoder.bool(option.list);
        }

        encoder.u32(self.switches.len() as u32);
        for switch in &self.switches {
            encoder.opt_string(switch.name.as_deref());
            encoder.opt_string(switch.label.as_deref());
            encoder.opt_string(switch.value_label.as_deref());
            encoder.bool(switch.required);
            encoder.u32(switch.args.len() as u32);
            for arg in &switch.args {
                encoder.opt_char(arg.short);
                encoder.opt_string(arg.long.as_deref());
                encoder.opt_string(arg.type_name.as_deref());
                encoder.value_completion(&arg.value_completion);
                encoder.opt_string(arg.desc.as_deref());
            }
        }
    }

    fn decode_from(decoder: &mut Decoder<'_>) -> Result<Self, HelpSpecError> {
        let program = decoder.string()?;
        let summary = decoder.opt_string()?;
        let help = if decoder.bool()? {
            Some(HelpFlagSpec {
                short: decoder.opt_char()?,
                long: decoder.opt_string()?,
                ident: decoder.opt_string()?,
                text: decoder.string()?,
            })
        } else {
            None
        };
        let subcommand_required = decoder.bool()?;
        let show_defaults = decoder.bool()?;
        let epilog = decoder.opt_string()?;

        let shape = match decoder.u8()? {
            0 => None,
            1 => {
                let count = decoder.u32()? as usize;
                let mut fixed = Vec::with_capacity(count);
                for _ in 0..count {
                    fixed.push(decoder.string()?);
                }
                let variadic = decoder.opt_string()?;

                let fixed_values_count = decoder.u32()? as usize;
                let mut fixed_values = Vec::with_capacity(fixed_values_count);
                for _ in 0..fixed_values_count {
                    let value_count = decoder.u32()? as usize;
                    let mut values = Vec::with_capacity(value_count);
                    for _ in 0..value_count {
                        values.push(ValueItem {
                            value: decoder.string()?,
                            description: decoder.opt_string()?,
                        });
                    }
                    fixed_values.push(values);
                }

                let variadic_values_count = decoder.u32()? as usize;
                let mut variadic_values = Vec::with_capacity(variadic_values_count);
                for _ in 0..variadic_values_count {
                    variadic_values.push(ValueItem {
                        value: decoder.string()?,
                        description: decoder.opt_string()?,
                    });
                }

                Some(ShapeSpec {
                    fixed,
                    variadic,
                    fixed_values,
                    variadic_values,
                })
            }
            other => return Err(HelpSpecError::InvalidShape(other)),
        };

        let subcommand_count = decoder.u32()? as usize;
        let mut subcommands = Vec::with_capacity(subcommand_count);
        for _ in 0..subcommand_count {
            let name = decoder.string()?;
            let nested_len = decoder.u32()? as usize;
            let nested = decoder.take(nested_len)?;
            let help = HelpSpec::decode(nested)?;
            subcommands.push(SubcommandSpec { name, help });
        }

        let option_count = decoder.u32()? as usize;
        let mut options = Vec::with_capacity(option_count);
        for _ in 0..option_count {
            options.push(OptionSpec {
                short: decoder.opt_char()?,
                long: decoder.opt_string()?,
                type_name: decoder.string()?,
                required: decoder.bool()?,
                default: decoder.opt_string()?,
                desc: decoder.opt_string()?,
                value_completion: decoder.value_completion()?,
                list: decoder.bool()?,
            });
        }

        let switch_count = decoder.u32()? as usize;
        let mut switches = Vec::with_capacity(switch_count);
        for _ in 0..switch_count {
            let name = decoder.opt_string()?;
            let label = decoder.opt_string()?;
            let value_label = decoder.opt_string()?;
            let required = decoder.bool()?;
            let arg_count = decoder.u32()? as usize;
            let mut args = Vec::with_capacity(arg_count);
            for _ in 0..arg_count {
                args.push(SwitchArgSpec {
                    short: decoder.opt_char()?,
                    long: decoder.opt_string()?,
                    type_name: decoder.opt_string()?,
                    value_completion: decoder.value_completion()?,
                    desc: decoder.opt_string()?,
                });
            }
            switches.push(SwitchSpec {
                name,
                label,
                value_label,
                required,
                args,
            });
        }

        Ok(Self {
            program,
            summary,
            help,
            subcommand_required,
            show_defaults,
            epilog,
            shape,
            subcommands,
            options,
            switches,
        })
    }
}

fn type_name_and_completion(
    types: &HashMap<TypeId, TypeDef<'_>>,
    value_type: Option<ValueType>,
) -> (String, ValueCompletion) {
    if let Some(ValueType::Custom(id)) = value_type
        && let Some(type_def) = types.get(&id)
        && type_def.kind == TypeKind::List
    {
        let element = type_def.element.unwrap_or(ValueType::Str);
        let (element_name, completion) = type_name_and_completion(types, Some(element));
        return (format!("[{element_name}]"), completion);
    }

    let type_name = match value_type {
        Some(ValueType::Custom(id)) => types
            .get(&id)
            .map(|type_def| type_def.name.to_string())
            .unwrap_or_else(|| "custom".to_string()),
        Some(value_type) => value_type.as_str().to_string(),
        None => "str".to_string(),
    };
    let value_completion = match value_type {
        Some(ValueType::Pid) => ValueCompletion::Pids,
        Some(ValueType::Custom(id)) => types
            .get(&id)
            .filter(|type_def| type_def.kind == TypeKind::Enum)
            .map(|type_def| {
                ValueCompletion::Values(
                    type_def
                        .args
                        .iter()
                        .enumerate()
                        .map(|(index, value)| ValueItem {
                            value: value.to_string(),
                            description: type_def
                                .descs
                                .get(index)
                                .and_then(|desc| *desc)
                                .map(str::to_string),
                        })
                        .collect(),
                )
            })
            .unwrap_or(ValueCompletion::None),
        _ => ValueCompletion::None,
    };
    (type_name, value_completion)
}

fn enum_values(types: &HashMap<TypeId, TypeDef<'_>>, name: &str) -> Vec<ValueItem> {
    types
        .values()
        .find(|type_def| type_def.name == name && type_def.kind == TypeKind::Enum)
        .map(|type_def| {
            type_def
                .args
                .iter()
                .enumerate()
                .map(|(index, value)| ValueItem {
                    value: value.to_string(),
                    description: type_def
                        .descs
                        .get(index)
                        .and_then(|desc| *desc)
                        .map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn option_sort_key(option: &OptionSpec) -> String {
    option
        .long
        .clone()
        .or_else(|| option.short.map(|c| c.to_string()))
        .unwrap_or_default()
}

fn switch_sort_key(switch: &SwitchSpec) -> String {
    switch
        .name
        .clone()
        .or_else(|| switch.label.clone())
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpSpecError {
    UnexpectedEof,
    InvalidUtf8,
    InvalidBool(u8),
    InvalidChar(u32),
    InvalidValueCompletion(u8),
    InvalidShape(u8),
    TrailingBytes,
}

impl fmt::Display for HelpSpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HelpSpecError::UnexpectedEof => {
                write!(f, "unexpected end of help spec (the binary is truncated)")
            }
            HelpSpecError::InvalidUtf8 => write!(f, "invalid UTF-8 in help spec"),
            HelpSpecError::InvalidBool(value) => {
                write!(f, "invalid boolean tag {value} (expected 0 or 1)")
            }
            HelpSpecError::InvalidChar(value) => write!(f, "invalid char code {value}"),
            HelpSpecError::InvalidValueCompletion(value) => {
                write!(f, "invalid value completion tag {value}")
            }
            HelpSpecError::InvalidShape(value) => write!(f, "invalid shape tag {value}"),
            HelpSpecError::TrailingBytes => write!(f, "trailing bytes after help spec"),
        }
    }
}

impl Error for HelpSpecError {}

struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    fn new() -> Self {
        Self { buf: Vec::new() }
    }

    fn finish(self) -> Vec<u8> {
        self.buf
    }

    fn u8(&mut self, value: u8) {
        self.buf.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    fn bool(&mut self, value: bool) {
        self.u8(value as u8);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    fn string(&mut self, value: &str) {
        self.u32(value.len() as u32);
        self.bytes(value.as_bytes());
    }

    fn opt_string(&mut self, value: Option<&str>) {
        match value {
            Some(value) => {
                self.u8(1);
                self.string(value);
            }
            None => self.u8(0),
        }
    }

    fn opt_char(&mut self, value: Option<char>) {
        match value {
            Some(value) => {
                self.u8(1);
                self.u32(value as u32);
            }
            None => self.u8(0),
        }
    }

    fn value_completion(&mut self, value: &ValueCompletion) {
        match value {
            ValueCompletion::None => self.u8(0),
            ValueCompletion::Values(values) => {
                self.u8(1);
                self.u32(values.len() as u32);
                for item in values {
                    self.string(&item.value);
                    self.opt_string(item.description.as_deref());
                }
            }
            ValueCompletion::Pids => self.u8(2),
        }
    }
}

struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], HelpSpecError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(HelpSpecError::UnexpectedEof)?;

        if end > self.bytes.len() {
            return Err(HelpSpecError::UnexpectedEof);
        }

        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, HelpSpecError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, HelpSpecError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
    }

    fn bool(&mut self) -> Result<bool, HelpSpecError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(HelpSpecError::InvalidBool(other)),
        }
    }

    fn string(&mut self) -> Result<String, HelpSpecError> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| HelpSpecError::InvalidUtf8)
    }

    fn opt_string(&mut self) -> Result<Option<String>, HelpSpecError> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.string()?)),
            other => Err(HelpSpecError::InvalidBool(other)),
        }
    }

    fn opt_char(&mut self) -> Result<Option<char>, HelpSpecError> {
        match self.u8()? {
            0 => Ok(None),
            1 => {
                let value = self.u32()?;
                char::from_u32(value)
                    .map(Some)
                    .ok_or(HelpSpecError::InvalidChar(value))
            }
            other => Err(HelpSpecError::InvalidBool(other)),
        }
    }

    fn value_completion(&mut self) -> Result<ValueCompletion, HelpSpecError> {
        match self.u8()? {
            0 => Ok(ValueCompletion::None),
            1 => {
                let count = self.u32()? as usize;
                let mut values = Vec::with_capacity(count);
                for _ in 0..count {
                    values.push(ValueItem {
                        value: self.string()?,
                        description: self.opt_string()?,
                    });
                }
                Ok(ValueCompletion::Values(values))
            }
            2 => Ok(ValueCompletion::Pids),
            other => Err(HelpSpecError::InvalidValueCompletion(other)),
        }
    }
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
    fn round_trips_through_bytes() {
        let spec = r#"{
            meta {
                name: "forge"
                summary: 'Build and deploy project artifacts'
                show_defaults: true
                subcommand_required: true
                epilog: "{acc}Examples{r}"
            }
            command "build" {
                meta { summary: 'Compile project targets' }
                set switch "profile" => BUILD_PROFILE {
                    d/debug: "debug" "Compile without optimizations"
                }
                let o/output :str "./dist" => BUILD_OUTPUT "Output directory"
            }
        }"#;

        with_parsed(spec, |command| {
            let original = HelpSpec::from_command(command);
            let encoded = original.encode();
            let decoded = HelpSpec::decode(&encoded).unwrap();
            assert_eq!(original, decoded);
        });
    }

    #[test]
    fn round_trips_pid_completion() {
        let spec = HelpSpec {
            program: "demo".to_string(),
            options: vec![OptionSpec {
                short: None,
                long: Some("pid".to_string()),
                type_name: "pid".to_string(),
                required: false,
                default: None,
                desc: None,
                value_completion: ValueCompletion::Pids,
                list: false,
            }],
            ..Default::default()
        };

        let decoded = HelpSpec::decode(&spec.encode()).unwrap();
        assert_eq!(decoded, spec);
    }

    #[test]
    fn round_trips_list_option() {
        let spec = r#"{
            meta { name: "demo" }
            def color: enum ["red", "green"]
            def colors: list color
            let C/colors :colors => COLORS "Colors"
        }"#;

        with_parsed(spec, |command| {
            let original = HelpSpec::from_command(command);
            assert!(original.options[0].list);
            assert_eq!(original.options[0].type_name, "[color]");
            let decoded = HelpSpec::decode(&original.encode()).unwrap();
            assert_eq!(original, decoded);
        });
    }

    #[test]
    fn rejects_truncated_bytes() {
        let spec = HelpSpec {
            program: "forge".to_string(),
            ..Default::default()
        };
        let encoded = spec.encode();

        assert_eq!(
            HelpSpec::decode(&encoded[..encoded.len() - 1]),
            Err(HelpSpecError::UnexpectedEof)
        );
    }
}

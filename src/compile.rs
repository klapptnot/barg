//! AST → bytecode compiler.
//!
//! Produces the four sections of the binary format: interned strings, any-data,
//! bytecode, and the encoded `HelpSpec`.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use crate::command::{Command, Parameter, SwitchGroup, TypeDef, ValueType};
use crate::help_spec::HelpSpec;
use crate::vm::{VmInstruction, VmOp};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    UnknownType(String),
    Type(String),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompileError::UnknownType(name) => write!(f, "unknown type: {name}"),
            CompileError::Type(message) => write!(f, "{message}"),
        }
    }
}

impl Error for CompileError {}

pub struct Compiled {
    pub strings: Vec<u8>,
    pub data: Vec<u8>,
    pub bytecode: Vec<u8>,
    pub help: Vec<u8>,
}

pub fn compile(root: &Command<'_>) -> Result<Compiled, CompileError> {
    Compiler::new(root).compile()
}

struct StringPoolBuilder {
    bytes: Vec<u8>,
    offsets: HashMap<String, (u32, u32)>,
}

impl StringPoolBuilder {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            offsets: HashMap::new(),
        }
    }

    fn intern(&mut self, value: &str) -> (u32, u32) {
        if let Some(&(offset, length)) = self.offsets.get(value) {
            return (offset, length);
        }

        let offset = self.bytes.len() as u32;
        self.bytes.extend_from_slice(value.as_bytes());
        let length = value.len() as u32;
        self.offsets.insert(value.to_string(), (offset, length));

        (offset, length)
    }
}

struct DataBuilder {
    bytes: Vec<u8>,
}

impl DataBuilder {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    fn push_u32(&mut self, value: u32) -> u32 {
        let offset = self.bytes.len() as u32;
        self.bytes.extend_from_slice(&value.to_le_bytes());
        offset
    }
}

struct Assembler {
    code: Vec<VmInstruction>,
    labels: HashMap<String, usize>,
    fixups: Vec<(usize, String)>,
}

impl Assembler {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            labels: HashMap::new(),
            fixups: Vec::new(),
        }
    }

    fn emit(&mut self, ins: VmInstruction) -> usize {
        self.code.push(ins);
        self.code.len() - 1
    }

    fn label(&mut self, name: impl Into<String>) {
        self.labels.insert(name.into(), self.code.len());
    }

    fn jump(&mut self, op: VmOp, reg: u8, label: impl Into<String>) -> usize {
        let index = self.code.len();
        self.fixups.push((index, label.into()));
        self.emit(VmInstruction {
            op,
            reg,
            dead: 0,
            offset: 0,
            length: 0,
        })
    }

    fn finish(mut self) -> Vec<u8> {
        for (index, label) in self.fixups {
            let target = *self.labels.get(&label).expect("unknown label") as u64;
            self.code[index] = self.code[index].with_target(target);
        }

        self.code.iter().flat_map(|ins| ins.encode()).collect()
    }
}

struct Compiler<'a> {
    root: &'a Command<'a>,
    strings: StringPoolBuilder,
    data: DataBuilder,
    asm: Assembler,
    label_counter: usize,
}

impl<'a> Compiler<'a> {
    fn new(root: &'a Command<'a>) -> Self {
        Self {
            root,
            strings: StringPoolBuilder::new(),
            data: DataBuilder::new(),
            asm: Assembler::new(),
            label_counter: 0,
        }
    }

    fn compile(mut self) -> Result<Compiled, CompileError> {
        self.compile_command(self.root, &HashMap::new(), &[], &[])?;

        let bytecode = self.asm.finish();
        let help = HelpSpec::from_command(self.root).encode();

        Ok(Compiled {
            strings: self.strings.bytes,
            data: self.data.bytes,
            bytecode,
            help,
        })
    }

    fn next_label(&mut self, prefix: &str) -> String {
        self.label_counter += 1;
        format!("{prefix}_{}", self.label_counter)
    }

    fn compile_command(
        &mut self,
        command: &'a Command<'a>,
        inherited: &HashMap<&str, TypeDef<'a>>,
        parent_pinned_options: &[&'a Parameter<'a>],
        parent_pinned_switches: &[&'a SwitchGroup<'a>],
    ) -> Result<(), CompileError> {
        let scope = command.scope(parent_pinned_options, parent_pinned_switches);

        let mut types: HashMap<&str, TypeDef<'a>> = inherited.clone();
        for (name, type_def) in &command.types {
            types.insert(name, type_def.clone());
        }

        let after = self.next_label("after_scope");

        // Nested subcommands first; if one is present, its block owns the scope.
        let mut subcommands: Vec<_> = command.commands.iter().collect();
        subcommands.sort_by_key(|(name, _)| *name);

        for (name, subcommand) in subcommands {
            let next = self.next_label("next_command");
            let (offset, length) = self.strings.intern(name);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 3,
                dead: 0,
                offset,
                length,
            });
            self.asm.jump(VmOp::Ncmd, 0, next.clone());
            self.compile_command(
                subcommand,
                &types,
                &scope.pinned_options,
                &scope.pinned_switches,
            )?;
            self.asm.jump(VmOp::Jump, 0, after.clone());
            self.asm.label(next);
        }

        // No nested subcommand present: this command is final, so parse its scope.
        let mut options: Vec<_> = scope.options.iter().copied().collect();
        options.sort_by_key(|param| param.label.unwrap_or(""));

        for param in options {
            self.compile_option(param, &types)?;
        }

        let mut switches: Vec<_> = scope.switches.iter().copied().collect();
        switches.sort_by_key(|group| group.label.unwrap_or(""));

        for group in switches {
            self.compile_switch(group);
        }

        self.asm.label(after);
        Ok(())
    }

    fn compile_option(
        &mut self,
        param: &'a Parameter<'a>,
        types: &HashMap<&str, TypeDef<'a>>,
    ) -> Result<(), CompileError> {
        let label = param.label.unwrap_or("?");
        let not_found = self.next_label("not_found");
        let after = self.next_label("after_option");

        self.load_flag_names(param.short, param.long);
        self.asm.jump(VmOp::Flag, 0, not_found.clone());

        if param.r#type == Some(ValueType::Flag) {
            let (name_offset, name_length) = self.strings.intern(label);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 3,
                dead: 0,
                offset: name_offset,
                length: name_length,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Link,
                reg: 0,
                dead: 3,
                offset: 0,
                length: 0,
            });
            self.asm.jump(VmOp::Jump, 0, after.clone());
        } else {
            let type_offset = self.data.push_u32(type_code(param.r#type));
            self.asm.emit(VmInstruction {
                op: VmOp::Move,
                reg: 6,
                dead: 0,
                offset: type_offset,
                length: 4,
            });

            let type_ok = self.next_label("type_ok");
            self.asm.jump(VmOp::Type, 6, type_ok.clone());
            self.asm.label(type_ok);

            let (name_offset, name_length) = self.strings.intern(label);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 3,
                dead: 0,
                offset: name_offset,
                length: name_length,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Link,
                reg: 0,
                dead: 3,
                offset: 0,
                length: 0,
            });
            self.asm.jump(VmOp::Jump, 0, after.clone());
        }

        self.asm.label(not_found);

        if let Some(default) = param.def {
            let default = self.validate_default(param, default, types)?;
            let (default_offset, default_length) = self.strings.intern(&default);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 0,
                dead: 0,
                offset: default_offset,
                length: default_length,
            });
            let (name_offset, name_length) = self.strings.intern(label);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 3,
                dead: 0,
                offset: name_offset,
                length: name_length,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Link,
                reg: 0,
                dead: 3,
                offset: 0,
                length: 0,
            });
        } else if param.required {
            let reason_offset = self.data.push_u32(0);
            self.asm.emit(VmInstruction {
                op: VmOp::Move,
                reg: 0,
                dead: 0,
                offset: reason_offset,
                length: 4,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Throw,
                reg: 0,
                dead: 0,
                offset: 0,
                length: 0,
            });
        } else if param.r#type == Some(ValueType::Flag) {
            let (false_offset, false_length) = self.strings.intern("false");
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 0,
                dead: 0,
                offset: false_offset,
                length: false_length,
            });
            let (name_offset, name_length) = self.strings.intern(label);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 3,
                dead: 0,
                offset: name_offset,
                length: name_length,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Link,
                reg: 0,
                dead: 3,
                offset: 0,
                length: 0,
            });
        }

        self.asm.label(after);
        Ok(())
    }

    fn compile_switch(&mut self, group: &'a SwitchGroup<'a>) {
        let label = group.label.unwrap_or("?");
        let after = self.next_label("after_switch");

        for arg in &group.args {
            let next = self.next_label("next_arg");
            self.load_flag_names(arg.short, arg.long);
            self.asm.jump(VmOp::Flag, 0, next.clone());

            let value = arg.value.unwrap_or("");
            let (value_offset, value_length) = self.strings.intern(value);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 0,
                dead: 0,
                offset: value_offset,
                length: value_length,
            });
            let (name_offset, name_length) = self.strings.intern(label);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 3,
                dead: 0,
                offset: name_offset,
                length: name_length,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Link,
                reg: 0,
                dead: 3,
                offset: 0,
                length: 0,
            });
            self.asm.jump(VmOp::Jump, 0, after.clone());

            self.asm.label(next);
        }

        if let Some(default) = group.def {
            let (default_offset, default_length) = self.strings.intern(default);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 0,
                dead: 0,
                offset: default_offset,
                length: default_length,
            });
            let (name_offset, name_length) = self.strings.intern(label);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 3,
                dead: 0,
                offset: name_offset,
                length: name_length,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Link,
                reg: 0,
                dead: 3,
                offset: 0,
                length: 0,
            });
        } else if group.required {
            let reason_offset = self.data.push_u32(0);
            self.asm.emit(VmInstruction {
                op: VmOp::Move,
                reg: 0,
                dead: 0,
                offset: reason_offset,
                length: 4,
            });
            self.asm.emit(VmInstruction {
                op: VmOp::Throw,
                reg: 0,
                dead: 0,
                offset: 0,
                length: 0,
            });
        }

        self.asm.label(after);
    }

    fn load_flag_names(&mut self, short: Option<char>, long: Option<&str>) {
        if let Some(short) = short {
            let short = short.to_string();
            let (offset, length) = self.strings.intern(&short);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 1,
                dead: 0,
                offset,
                length,
            });
        } else {
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 1,
                dead: 0,
                offset: 0,
                length: 0,
            });
        }

        if let Some(long) = long {
            let (offset, length) = self.strings.intern(long);
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 2,
                dead: 0,
                offset,
                length,
            });
        } else {
            self.asm.emit(VmInstruction {
                op: VmOp::Load,
                reg: 2,
                dead: 0,
                offset: 0,
                length: 0,
            });
        }
    }

    fn validate_default(
        &self,
        param: &'a Parameter<'a>,
        default: &'a str,
        types: &HashMap<&str, TypeDef<'a>>,
    ) -> Result<String, CompileError> {
        let Some(type_ref) = param.type_ref else {
            return Ok(default.to_string());
        };

        let type_def = types
            .get(type_ref)
            .ok_or_else(|| CompileError::UnknownType(type_ref.to_string()))?;

        match crate::validate::validate(type_def, default) {
            Ok(Some(transformed)) => Ok(transformed),
            Ok(None) => Ok(default.to_string()),
            Err(error) => Err(CompileError::Type(error.to_string())),
        }
    }
}

fn type_code(value_type: Option<ValueType>) -> u32 {
    match value_type {
        Some(ValueType::Int) | Some(ValueType::Pid) => 1,
        Some(ValueType::Str) | Some(ValueType::Path) => 2,
        Some(ValueType::Flag) => 3,
        None => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Parser;
    use crate::types::StringPool;
    use crate::vm::{CompactVM, Value};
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
    fn compiles_and_runs() {
        let spec = r#"{
            meta { name: "demo" }
            command "build" {
                meta { summary: "Build" }
                set switch "profile" => PROFILE {
                    r/release: "release" "Release"
                }
                let o/output :str "./dist" => OUTPUT "Output"
            }
            pin let v/verbose :flag => VERBOSE "Verbose"
        }"#;

        with_parsed(spec, |command| {
            let compiled = compile(command).unwrap();
            let strings = std::str::from_utf8(&compiled.strings).unwrap();
            let mut vm = CompactVM::new(strings, &compiled.data, &compiled.bytecode);
            let argv = ["demo", "build", "--release", "--output", "out", "--verbose"];
            let output = vm.run(&argv).unwrap();

            match output.get("PROFILE") {
                Some(Value::Str(value)) => assert_eq!(*value, "release"),
                other => panic!("unexpected PROFILE: {other:?}"),
            }
            match output.get("OUTPUT") {
                Some(Value::Str(value)) => assert_eq!(*value, "out"),
                other => panic!("unexpected OUTPUT: {other:?}"),
            }
            match output.get("VERBOSE") {
                Some(Value::Bool(value)) => assert!(*value),
                other => panic!("unexpected VERBOSE: {other:?}"),
            }
        });
    }

    #[test]
    fn compiles_defaults() {
        let spec = r#"{
            meta { name: "demo" }
            let o/output :str "./dist" => OUTPUT "Output"
            let v/verbose :flag => VERBOSE "Verbose"
        }"#;

        with_parsed(spec, |command| {
            let compiled = compile(command).unwrap();
            let strings = std::str::from_utf8(&compiled.strings).unwrap();
            let mut vm = CompactVM::new(strings, &compiled.data, &compiled.bytecode);
            let output = vm.run(&["demo"]).unwrap();

            match output.get("OUTPUT") {
                Some(Value::Str(value)) => assert_eq!(*value, "./dist"),
                other => panic!("unexpected OUTPUT: {other:?}"),
            }
            match output.get("VERBOSE") {
                Some(Value::Str(value)) => assert_eq!(*value, "false"),
                other => panic!("unexpected VERBOSE: {other:?}"),
            }
        });
    }

    #[test]
    fn compiles_unpin() {
        let spec = r#"{
            meta { name: "demo" }
            pin let f/force :flag => FORCE "Force"
            let V/version :flag => VERSION "Version"
            command "build" {
                unpin FORCE
                let j/jobs :int "4" => BUILD_JOBS "Jobs"
            }
        }"#;

        with_parsed(spec, |command| {
            let compiled = compile(command).unwrap();
            let strings = std::str::from_utf8(&compiled.strings).unwrap();
            let mut vm = CompactVM::new(strings, &compiled.data, &compiled.bytecode);
            let output = vm.run(&["demo", "build", "--jobs", "8"]).unwrap();

            assert!(!output.contains_key("FORCE"));
            assert!(!output.contains_key("VERSION"));
            assert!(output.contains_key("BUILD_JOBS"));
        });
    }
}

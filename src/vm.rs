use std::collections::HashMap;
use std::error::Error;
use std::fmt;

/// Fixed-width instruction size in bytes.
///
/// Layout (little endian):
/// `[ opcode u8 ][ reg u8 ][ dead u16 ][ offset u32 ][ length u32 ]`
///
/// For jump-like opcodes (`Jump`, `Flag`, `Ncmd`, `Type`) the `offset` and
/// `length` fields are combined into a single 8-byte little-endian target
/// (an instruction index), matching `spec.bargc`.
pub const INSTRUCTION_SIZE: usize = 12;

/// Number of general purpose registers (r0..=r8).
pub const REGISTER_COUNT: usize = 9;

/// Semantic register indices from the spec.
pub const R_ANY: usize = 0; // u64 / anything / address
pub const R_SHORT: usize = 1; // char
pub const R_LONG: usize = 2; // str
pub const R_NAME: usize = 3; // str (label / command name)
pub const R_DESC: usize = 4; // str
pub const R_BOOL: usize = 5; // bool
pub const R_TMP: usize = 6; // u64
pub const R_RANGE_MIN: usize = 7; // u64
pub const R_RANGE_MAX: usize = 8; // u64

/// Any-data type codes (first byte of a data entry).
pub const TYPE_INT: u64 = 1;
pub const TYPE_STR: u64 = 2;
pub const TYPE_BOOL: u64 = 3;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[repr(u8)]
pub enum VmOp {
    Nop = 0,
    /// `load reg, offset, len` — `reg = strings[offset..offset+len]`.
    Load = 1,
    /// `move reg, offset, len` — read `len` bytes from the any-data section.
    /// When `len == 0`, `offset` is used as an immediate value instead.
    Move = 2,
    /// `flag reg, target` — if the flag in r1/r2 is absent, jump to `target`;
    /// otherwise store its value (or `true`) in `reg` and fall through.
    Flag = 3,
    /// `jump reg, target` — unconditional jump (the register is ignored).
    Jump = 4,
    /// `ncmd reg, target` — if the command in r3 is absent, jump to `target`.
    Ncmd = 5,
    /// `type reg, target` — check r0 against the type code in `reg`; on
    /// success coerce r0 and jump to `target`, on mismatch throw.
    Type = 6,
    /// `link value_reg, name_reg` — `output[name] = value`. The name register
    /// is encoded in the low byte of the `dead` field.
    Link = 7,
    /// `store reg, offset, len` — `output[strings[offset..offset+len]] = reg`.
    Store = 8,
    /// `throw` — halt with the reason code held in r0.
    Throw = 9,
}

impl TryFrom<u8> for VmOp {
    type Error = &'static str;

    #[inline]
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(VmOp::Nop),
            1 => Ok(VmOp::Load),
            2 => Ok(VmOp::Move),
            3 => Ok(VmOp::Flag),
            4 => Ok(VmOp::Jump),
            5 => Ok(VmOp::Ncmd),
            6 => Ok(VmOp::Type),
            7 => Ok(VmOp::Link),
            8 => Ok(VmOp::Store),
            9 => Ok(VmOp::Throw),
            _ => Err("Invalid or unmapped opcode encountered"),
        }
    }
}

/// A decoded 12-byte instruction.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct VmInstruction {
    pub op: VmOp,
    pub reg: u8,
    pub dead: u16,
    pub offset: u32,
    pub length: u32,
}

impl VmInstruction {
    /// Decode a single instruction from its 12-byte representation.
    pub fn decode(bytes: &[u8]) -> Result<Self, VmError> {
        if bytes.len() < INSTRUCTION_SIZE {
            return Err(VmError::TruncatedInstruction);
        }

        let op = VmOp::try_from(bytes[0]).map_err(|_| VmError::InvalidOpcode(bytes[0]))?;

        Ok(Self {
            op,
            reg: bytes[1],
            dead: u16::from_le_bytes([bytes[2], bytes[3]]),
            offset: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            length: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
        })
    }

    /// Encode this instruction into its 12-byte representation.
    pub fn encode(&self) -> [u8; INSTRUCTION_SIZE] {
        let mut out = [0u8; INSTRUCTION_SIZE];
        out[0] = self.op as u8;
        out[1] = self.reg;
        out[2..4].copy_from_slice(&self.dead.to_le_bytes());
        out[4..8].copy_from_slice(&self.offset.to_le_bytes());
        out[8..12].copy_from_slice(&self.length.to_le_bytes());
        out
    }

    /// The 8-byte jump target formed by `offset` and `length`.
    pub fn target(&self) -> u64 {
        (self.offset as u64) | ((self.length as u64) << 32)
    }

    /// Set the 8-byte jump target, splitting it across `offset` and `length`.
    pub fn with_target(mut self, target: u64) -> Self {
        self.offset = target as u32;
        self.length = (target >> 32) as u32;
        self
    }
}

/// A register value. Strings borrow from either the string pool or argv, so
/// the VM stays zero-copy.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Value<'a> {
    None,
    U64(u64),
    I32(i32),
    Str(&'a str),
    Bool(bool),
}

impl Value<'_> {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::None => "none",
            Value::U64(_) => "u64",
            Value::I32(_) => "int",
            Value::Str(_) => "str",
            Value::Bool(_) => "bool",
        }
    }
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::None => write!(f, "none"),
            Value::U64(v) => write!(f, "{v}"),
            Value::I32(v) => write!(f, "{v}"),
            Value::Str(s) => write!(f, "{s}"),
            Value::Bool(b) => write!(f, "{b}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VmError {
    InvalidOpcode(u8),
    InvalidRegister(u8),
    TruncatedInstruction,
    InvalidProgramLength(usize),
    OutOfBounds {
        section: &'static str,
        offset: usize,
        length: usize,
    },
    InvalidJumpTarget(u64),
    TypeMismatch {
        expected: &'static str,
        found: &'static str,
    },
    Thrown(u64),
    UnknownFlag(String),
}

impl fmt::Display for VmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VmError::InvalidOpcode(op) => write!(f, "invalid opcode {op}"),
            VmError::InvalidRegister(reg) => write!(f, "invalid register r{reg}"),
            VmError::TruncatedInstruction => write!(f, "truncated instruction"),
            VmError::InvalidProgramLength(len) => write!(
                f,
                "program length {len} is not a multiple of {INSTRUCTION_SIZE}"
            ),
            VmError::OutOfBounds {
                section,
                offset,
                length,
            } => write!(
                f,
                "{section} out of bounds: offset {offset}, length {length}"
            ),
            VmError::InvalidJumpTarget(target) => write!(f, "invalid jump target {target}"),
            VmError::TypeMismatch { expected, found } => {
                write!(f, "type mismatch: expected {expected}, found {found}")
            }
            VmError::Thrown(reason) => write!(f, "thrown (reason {reason})"),
            VmError::UnknownFlag(flag) => write!(f, "unknown flag: {flag}"),
        }
    }
}

impl Error for VmError {}

/// A compact stack-less VM driven by the 12-byte instruction format.
#[derive(Debug)]
pub struct CompactVM<'a> {
    strings: &'a str,
    data: &'a [u8],
    program: &'a [u8],
    regs: [Value<'a>; REGISTER_COUNT],
    rip: usize,
    output: HashMap<&'a str, Value<'a>>,
    argv: &'a [&'a str],
    used: Vec<bool>,
}

struct FlagHit<'a> {
    value: Option<&'a str>,
    flag_index: usize,
    value_index: Option<usize>,
}

impl<'a> CompactVM<'a> {
    pub fn new(strings: &'a str, data: &'a [u8], program: &'a [u8]) -> Self {
        Self {
            strings,
            data,
            program,
            regs: [Value::None; REGISTER_COUNT],
            rip: 0,
            output: HashMap::new(),
            argv: &[],
            used: Vec::new(),
        }
    }

    pub fn instruction_count(&self) -> usize {
        self.program.len() / INSTRUCTION_SIZE
    }

    pub fn output(&self) -> &HashMap<&'a str, Value<'a>> {
        &self.output
    }

    pub fn registers(&self) -> &[Value<'a>; REGISTER_COUNT] {
        &self.regs
    }

    pub fn rip(&self) -> usize {
        self.rip
    }

    /// Execute the program against `argv` and return the resulting output map.
    pub fn run(&mut self, argv: &'a [&'a str]) -> Result<&HashMap<&'a str, Value<'a>>, VmError> {
        if self.program.len() % INSTRUCTION_SIZE != 0 {
            return Err(VmError::InvalidProgramLength(self.program.len()));
        }

        self.argv = argv;
        self.rip = 0;
        self.regs = [Value::None; REGISTER_COUNT];
        self.output.clear();
        self.used = vec![false; argv.len()];

        let count = self.instruction_count();
        while self.rip < count {
            let start = self.rip * INSTRUCTION_SIZE;
            let ins = VmInstruction::decode(&self.program[start..start + INSTRUCTION_SIZE])?;
            self.step(ins)?;
        }

        for (index, arg) in self.argv.iter().enumerate() {
            if !self.used[index] && arg.starts_with('-') && *arg != "--" {
                return Err(VmError::UnknownFlag((*arg).to_string()));
            }
        }

        Ok(&self.output)
    }

    fn step(&mut self, ins: VmInstruction) -> Result<(), VmError> {
        match ins.op {
            VmOp::Nop => {
                self.rip += 1;
            }
            VmOp::Load => {
                let reg = self.check_reg(ins.reg)?;
                self.regs[reg] = Value::Str(self.slice_str(ins.offset, ins.length)?);
                self.rip += 1;
            }
            VmOp::Move => {
                let reg = self.check_reg(ins.reg)?;
                self.regs[reg] = if ins.length == 0 {
                    Value::U64(ins.offset as u64)
                } else {
                    Value::U64(self.read_data_u64(ins.offset, ins.length)?)
                };
                self.rip += 1;
            }
            VmOp::Flag => {
                let reg = self.check_reg(ins.reg)?;
                let short = self.reg_char(R_SHORT);
                let long = self.reg_str(R_LONG);

                match self.lookup_flag(short, long) {
                    Some(hit) => {
                        self.used[hit.flag_index] = true;
                        if let Some(value_index) = hit.value_index {
                            self.used[value_index] = true;
                        }

                        self.regs[reg] = match hit.value {
                            Some(value) => Value::Str(value),
                            None => Value::Bool(true),
                        };
                        self.rip += 1;
                    }
                    None => self.jump_to(ins.target())?,
                }
            }
            VmOp::Jump => {
                self.jump_to(ins.target())?;
            }
            VmOp::Ncmd => match self.reg_str(R_NAME) {
                Some(name) if self.command_present(name) => self.rip += 1,
                _ => self.jump_to(ins.target())?,
            },
            VmOp::Type => {
                let reg = self.check_reg(ins.reg)?;
                let expected = match self.regs[reg] {
                    Value::U64(code) => code,
                    Value::I32(code) => code as u64,
                    other => {
                        return Err(VmError::TypeMismatch {
                            expected: "type code",
                            found: other.type_name(),
                        });
                    }
                };

                self.regs[R_ANY] = self.coerce(self.regs[R_ANY], expected)?;
                self.jump_to(ins.target())?;
            }
            VmOp::Link => {
                let value_reg = self.check_reg(ins.reg)?;
                let name_reg = self.check_reg((ins.dead & 0xFF) as u8)?;
                let name = match self.regs[name_reg] {
                    Value::Str(name) => name,
                    other => {
                        return Err(VmError::TypeMismatch {
                            expected: "str",
                            found: other.type_name(),
                        });
                    }
                };

                self.output.insert(name, self.regs[value_reg]);
                self.rip += 1;
            }
            VmOp::Store => {
                let value_reg = self.check_reg(ins.reg)?;
                let name = self.slice_str(ins.offset, ins.length)?;
                self.output.insert(name, self.regs[value_reg]);
                self.rip += 1;
            }
            VmOp::Throw => {
                let reason = match self.regs[R_ANY] {
                    Value::U64(reason) => reason,
                    Value::I32(reason) => reason as u64,
                    _ => 0,
                };
                return Err(VmError::Thrown(reason));
            }
        }

        Ok(())
    }

    fn check_reg(&self, reg: u8) -> Result<usize, VmError> {
        let index = reg as usize;
        if index < REGISTER_COUNT {
            Ok(index)
        } else {
            Err(VmError::InvalidRegister(reg))
        }
    }

    fn reg_str(&self, reg: usize) -> Option<&'a str> {
        match self.regs[reg] {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    fn reg_char(&self, reg: usize) -> Option<char> {
        match self.regs[reg] {
            Value::Str(s) => s.chars().next(),
            Value::U64(v) => char::from_u32(v as u32),
            _ => None,
        }
    }

    fn slice_str(&self, offset: u32, length: u32) -> Result<&'a str, VmError> {
        let strings: &'a str = self.strings;
        let start = offset as usize;
        let length = length as usize;
        let end = start.checked_add(length).ok_or(VmError::OutOfBounds {
            section: "strings",
            offset: start,
            length,
        })?;

        strings.get(start..end).ok_or(VmError::OutOfBounds {
            section: "strings",
            offset: start,
            length,
        })
    }

    fn read_data_u64(&self, offset: u32, length: u32) -> Result<u64, VmError> {
        let data: &'a [u8] = self.data;
        let start = offset as usize;
        let length = length as usize;
        let end = start.checked_add(length).ok_or(VmError::OutOfBounds {
            section: "data",
            offset: start,
            length,
        })?;

        let bytes = data.get(start..end).ok_or(VmError::OutOfBounds {
            section: "data",
            offset: start,
            length,
        })?;

        if bytes.len() > 8 {
            return Err(VmError::OutOfBounds {
                section: "data",
                offset: start,
                length,
            });
        }

        let mut buf = [0u8; 8];
        buf[..bytes.len()].copy_from_slice(bytes);
        Ok(u64::from_le_bytes(buf))
    }

    fn jump_to(&mut self, target: u64) -> Result<(), VmError> {
        let target = target as usize;
        if target > self.instruction_count() {
            return Err(VmError::InvalidJumpTarget(target as u64));
        }

        self.rip = target;
        Ok(())
    }

    /// Look up a flag in argv, returning its value and the argv indices it
    /// consumed.
    fn lookup_flag(&self, short: Option<char>, long: Option<&str>) -> Option<FlagHit<'a>> {
        for (index, arg) in self.argv.iter().enumerate() {
            let arg: &'a str = arg;

            if let Some(long) = long {
                let long_token = format!("--{long}");
                if arg == long_token.as_str() {
                    let value_index = self.value_index_at(index + 1);
                    return Some(FlagHit {
                        value: value_index.map(|value_index| self.argv[value_index]),
                        flag_index: index,
                        value_index,
                    });
                }

                let long_eq = format!("--{long}=");
                if let Some(value) = arg.strip_prefix(long_eq.as_str()) {
                    return Some(FlagHit {
                        value: Some(value),
                        flag_index: index,
                        value_index: None,
                    });
                }
            }

            if let Some(short) = short {
                let short_token = format!("-{short}");
                if arg == short_token.as_str() {
                    let value_index = self.value_index_at(index + 1);
                    return Some(FlagHit {
                        value: value_index.map(|value_index| self.argv[value_index]),
                        flag_index: index,
                        value_index,
                    });
                }

                let short_eq = format!("-{short}=");
                if let Some(value) = arg.strip_prefix(short_eq.as_str()) {
                    return Some(FlagHit {
                        value: Some(value),
                        flag_index: index,
                        value_index: None,
                    });
                }
            }
        }

        None
    }

    fn value_index_at(&self, index: usize) -> Option<usize> {
        let next: &'a str = *self.argv.get(index)?;
        if next.starts_with('-') {
            None
        } else {
            Some(index)
        }
    }

    /// Whether a non-flag argv token matches `name`. The first token is the
    /// program name and is skipped.
    fn command_present(&self, name: &str) -> bool {
        self.argv
            .iter()
            .skip(1)
            .any(|arg| !arg.starts_with('-') && *arg == name)
    }

    fn coerce(&self, value: Value<'a>, expected: u64) -> Result<Value<'a>, VmError> {
        match expected {
            TYPE_INT => match value {
                Value::I32(v) => Ok(Value::I32(v)),
                Value::U64(v) => Ok(Value::I32(v as i32)),
                Value::Str(s) => {
                    s.parse::<i32>()
                        .map(Value::I32)
                        .map_err(|_| VmError::TypeMismatch {
                            expected: "int",
                            found: "str",
                        })
                }
                other => Err(VmError::TypeMismatch {
                    expected: "int",
                    found: other.type_name(),
                }),
            },
            TYPE_STR => match value {
                Value::Str(s) => Ok(Value::Str(s)),
                other => Err(VmError::TypeMismatch {
                    expected: "str",
                    found: other.type_name(),
                }),
            },
            TYPE_BOOL => match value {
                Value::Bool(b) => Ok(Value::Bool(b)),
                other => Err(VmError::TypeMismatch {
                    expected: "bool",
                    found: other.type_name(),
                }),
            },
            _ => Err(VmError::TypeMismatch {
                expected: "known type code",
                found: "unknown",
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ins(op: VmOp, reg: u8, offset: u32, length: u32) -> [u8; INSTRUCTION_SIZE] {
        VmInstruction {
            op,
            reg,
            dead: 0,
            offset,
            length,
        }
        .encode()
    }

    fn link_ins(value: u8, name: u8) -> [u8; INSTRUCTION_SIZE] {
        VmInstruction {
            op: VmOp::Link,
            reg: value,
            dead: name as u16,
            offset: 0,
            length: 0,
        }
        .encode()
    }

    #[test]
    fn decode_round_trip() {
        let original = VmInstruction {
            op: VmOp::Load,
            reg: 2,
            dead: 7,
            offset: 3,
            length: 5,
        };
        let decoded = VmInstruction::decode(&original.encode()).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn load_and_link() {
        let strings = "helloNAME";
        let data: [u8; 0] = [];
        let program = [
            ins(VmOp::Load, 0, 0, 5), // r0 = "hello"
            ins(VmOp::Load, 3, 5, 4), // r3 = "NAME"
            link_ins(0, 3),
        ]
        .concat();

        let mut vm = CompactVM::new(strings, &data, &program);
        let out = vm.run(&[]).unwrap();
        assert_eq!(out.get("NAME"), Some(&Value::Str("hello")));
    }

    #[test]
    fn flag_present_and_absent() {
        let strings = "vverbose";
        let data: [u8; 0] = [];
        let program = [
            ins(VmOp::Load, 1, 0, 1),  // r1 = "v"
            ins(VmOp::Load, 2, 1, 7),  // r2 = "verbose"
            ins(VmOp::Flag, 0, 4, 0),  // absent -> jump to end
            ins(VmOp::Store, 0, 0, 1), // store r0 to "v"
        ]
        .concat();

        let mut vm = CompactVM::new(strings, &data, &program);
        let out = vm.run(&["prog", "--verbose"]).unwrap();
        assert_eq!(out.get("v"), Some(&Value::Bool(true)));

        let mut vm = CompactVM::new(strings, &data, &program);
        let out = vm.run(&["prog"]).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn throw_reason() {
        let strings = "";
        let data = 0u32.to_le_bytes();
        let program = [
            ins(VmOp::Move, 0, 0, 4), // r0 = reason 0
            ins(VmOp::Throw, 0, 0, 0),
        ]
        .concat();

        let mut vm = CompactVM::new(strings, &data, &program);
        assert_eq!(vm.run(&[]), Err(VmError::Thrown(0)));
    }
}

//! A tiny hand-assembled program for `CompactVM`.
//!
//! It mirrors a small slice of `spec.bargc`: a required `build` subcommand,
//! a `--verbose` flag, an `--jobs` integer option with a default, and a
//! required `--token` option.
//!
//! Run with:
//!
//! ```sh
//! cargo run --example tiny
//! ```

use barg::vm::{CompactVM, VmError, VmInstruction, VmOp};
use std::collections::HashMap;

/// Append `s` to the string pool and return its `(offset, length)` slice.
fn intern(pool: &mut String, s: &str) -> (u32, u32) {
    let offset = pool.len() as u32;
    pool.push_str(s);
    (offset, s.len() as u32)
}

/// Append a little-endian `u32` to the any-data section and return its offset.
fn push_u32(data: &mut Vec<u8>, value: u32) -> u32 {
    let offset = data.len() as u32;
    data.extend_from_slice(&value.to_le_bytes());
    offset
}

/// Minimal two-pass assembler: emit instructions, record labels, then patch
/// the 8-byte jump targets once every instruction index is known.
struct Asm {
    code: Vec<[u8; 12]>,
    labels: HashMap<&'static str, u64>,
    fixups: Vec<(usize, &'static str)>,
}

impl Asm {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            labels: HashMap::new(),
            fixups: Vec::new(),
        }
    }

    fn label(&mut self, name: &'static str) {
        self.labels.insert(name, self.code.len() as u64);
    }

    fn emit(&mut self, ins: VmInstruction) {
        self.code.push(ins.encode());
    }

    fn jump(&mut self, op: VmOp, reg: u8, label: &'static str) {
        self.fixups.push((self.code.len(), label));
        self.emit(VmInstruction {
            op,
            reg,
            dead: 0,
            offset: 0,
            length: 0,
        });
    }

    fn finish(mut self) -> Vec<u8> {
        for (index, label) in self.fixups {
            let target = *self
                .labels
                .get(label)
                .unwrap_or_else(|| panic!("unknown label {label}"));

            self.code[index][4..8].copy_from_slice(&(target as u32).to_le_bytes());
            self.code[index][8..12].copy_from_slice(&((target >> 32) as u32).to_le_bytes());
        }

        self.code.into_iter().flatten().collect()
    }
}

fn main() {
    let mut strings = String::new();
    let mut data = Vec::new();

    // Any-data entries: type code for `int`, and reason code 0.
    let type_int = push_u32(&mut data, 1);
    let reason_missing = push_u32(&mut data, 0);

    // String pool entries.
    let (v_off, v_len) = intern(&mut strings, "v");
    let (verbose_off, verbose_len) = intern(&mut strings, "verbose");
    let (j_off, j_len) = intern(&mut strings, "j");
    let (jobs_off, jobs_len) = intern(&mut strings, "jobs");
    let (t_off, t_len) = intern(&mut strings, "t");
    let (token_off, token_len) = intern(&mut strings, "token");
    let (build_off, build_len) = intern(&mut strings, "build");
    let (enable_verbose_off, enable_verbose_len) = intern(&mut strings, "ENABLE_VERBOSE");
    let (build_jobs_off, build_jobs_len) = intern(&mut strings, "BUILD_JOBS");
    let (api_token_off, api_token_len) = intern(&mut strings, "API_TOKEN");

    let mut asm = Asm::new();

    // Require the `build` subcommand: skip the whole block if it is absent.
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 3,
        dead: 0,
        offset: build_off,
        length: build_len,
    });
    asm.jump(VmOp::Ncmd, 0, "end");

    // --verbose / -v :flag
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 1,
        dead: 0,
        offset: v_off,
        length: v_len,
    });
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 2,
        dead: 0,
        offset: verbose_off,
        length: verbose_len,
    });
    asm.jump(VmOp::Flag, 0, "verbose_done");
    asm.emit(VmInstruction {
        op: VmOp::Store,
        reg: 0,
        dead: 0,
        offset: enable_verbose_off,
        length: enable_verbose_len,
    });
    asm.label("verbose_done");

    // --jobs / -j :int, default 4
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 1,
        dead: 0,
        offset: j_off,
        length: j_len,
    });
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 2,
        dead: 0,
        offset: jobs_off,
        length: jobs_len,
    });
    asm.jump(VmOp::Flag, 0, "jobs_default");
    asm.emit(VmInstruction {
        op: VmOp::Move,
        reg: 6,
        dead: 0,
        offset: type_int,
        length: 4,
    });
    asm.jump(VmOp::Type, 6, "jobs_link");
    asm.label("jobs_link");
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 3,
        dead: 0,
        offset: build_jobs_off,
        length: build_jobs_len,
    });
    asm.emit(VmInstruction {
        op: VmOp::Link,
        reg: 0,
        dead: 3,
        offset: 0,
        length: 0,
    });
    asm.jump(VmOp::Jump, 0, "token_check");
    asm.label("jobs_default");
    asm.emit(VmInstruction {
        op: VmOp::Move,
        reg: 0,
        dead: 0,
        offset: 4,
        length: 0,
    });
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 3,
        dead: 0,
        offset: build_jobs_off,
        length: build_jobs_len,
    });
    asm.emit(VmInstruction {
        op: VmOp::Link,
        reg: 0,
        dead: 3,
        offset: 0,
        length: 0,
    });
    asm.label("token_check");

    // --token / -t :str (required)
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 1,
        dead: 0,
        offset: t_off,
        length: t_len,
    });
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 2,
        dead: 0,
        offset: token_off,
        length: token_len,
    });
    asm.jump(VmOp::Flag, 0, "missing_token");
    asm.emit(VmInstruction {
        op: VmOp::Load,
        reg: 3,
        dead: 0,
        offset: api_token_off,
        length: api_token_len,
    });
    asm.emit(VmInstruction {
        op: VmOp::Link,
        reg: 0,
        dead: 3,
        offset: 0,
        length: 0,
    });
    asm.jump(VmOp::Jump, 0, "end");
    asm.label("missing_token");
    asm.emit(VmInstruction {
        op: VmOp::Move,
        reg: 0,
        dead: 0,
        offset: reason_missing,
        length: 4,
    });
    asm.emit(VmInstruction {
        op: VmOp::Throw,
        reg: 0,
        dead: 0,
        offset: 0,
        length: 0,
    });
    asm.label("end");

    let program = asm.finish();

    println!("string pool: {strings:?}");
    println!("data section: {data:?}");
    println!(
        "program: {} bytes / {} instructions",
        program.len(),
        program.len() / 12
    );

    let argv = [
        "forge",
        "build",
        "--verbose",
        "--jobs",
        "8",
        "--token",
        "secret",
    ];
    run_case("success", &strings, &data, &program, &argv);

    let argv_missing = ["forge", "build"];
    run_case(
        "missing required token",
        &strings,
        &data,
        &program,
        &argv_missing,
    );
}

fn run_case<'a>(
    label: &str,
    strings: &'a str,
    data: &'a [u8],
    program: &'a [u8],
    argv: &'a [&'a str],
) {
    println!("\n== {label} ==");
    println!("argv: {argv:?}");

    let mut vm = CompactVM::new(strings, data, program);
    match vm.run(argv) {
        Ok(output) => {
            let mut entries: Vec<_> = output.iter().collect();
            entries.sort_by_key(|(name, _)| *name);

            for (name, value) in entries {
                println!("  {name} = {value}");
            }
        }
        Err(VmError::Thrown(reason)) => println!("  thrown: reason {reason} (missing required)"),
        Err(err) => println!("  vm error: {err}"),
    }
}

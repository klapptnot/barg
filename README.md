# barg — DSL/VM based argument parser, help generator, and completion engine

## 1. DSL design ✅
- [x] Custom types (`def name: "regex" -> "template"`, e.g. `size`)
- [x] Enum-style value sets (`def types = [...]`)
- [x] Ranged numeric types (`def quality: range 70..100`)
- [x] Metadata blocks (`meta { name, summary, help_enabled, completion_enabled, ... }`)
- [x] Recursive command design (arbitrarily nested `command "name" { ... }`)
- [x] Required vs. optional attribute distinction (`set` vs `let`)
- [x] Mutually exclusive groups via switches (`set switch` / `let switch`)
- [x] Default values (`let ... "default" => NAME`)
- [x] Env var binding per argument (`=> NAME`)
- [x] Short/long aliases per option (`o/output`, `d/debug`, etc.)
- [x] Flag-only (boolean) arguments (`:flag`)
- [x] Positional shape declaration (`shape: int *str`)

## 2. Parser implementation ✅
- [x] `meta { ... }` block parsing
- [x] `def` type declarations (regex+template form)
- [x] `def` enum declarations (list form)
- [x] `def` range declarations
- [x] `shape` positional declarations
- [x] `command "name" { ... }` recursive parsing
- [x] `set`/`let` argument declarations (required/optional as one rule, differing only in keyword)
- [x] `switch { ... }` groups, including per-branch short/long/value/description
- [x] Type annotations (`:str`, `:int`, `:flag`)
- [x] Default value literals
- [x] Env var binding (`=> NAME`) parsing
- [ ] Comment handling
- [x] Full schema → AST for the `forge` example, round-tripped

## 3. Instruction set (ASM) design ✅
- [x] Fixed-width instruction encoding (12B: opcode, reg, dead, offset/addr, len)
- [x] Register file with semantic typing (r0–r8, rip)
- [x] String pool layout (offset+length slices, no null delimiters)
- [ ] Any-data section (packed nibbles: required flag, type, range bounds)
- [x] Core opcodes: `load`, `move`, `flag`, `jump`, `ncmd`, `type`, `link`, `store`, `throw`
- [x] Switch-chain encoding (fallthrough-to-next-branch, error at chain end)
- [x] Default-value path encoding for optional args

## 4. VM (bytecode interpreter) ✅
- [x] Define VM struct: registers (r0–r8), rip, string pool ref, any-data section ref
- [x] Implement instruction decode
- [x] Implement `load` (string pool → register)
- [x] Implement `move` (any-data → register)
- [x] Implement `flag` (existence check + conditional jump)
- [x] Implement `jump` / `ncmd` (unconditional / command-presence jump)
- [x] Implement `type` (type check any-data value, throw or jump)
- [x] Implement `link` (write to output Map<name, value>)
- [x] Implement `store` (flag-only variant of link)
- [x] Implement `throw` (halt + error with reason enum)
- [x] Wire up rip advancement + jump target resolution
- [x] Smoke test: hand-write a tiny bytecode program, run it, check output map

Run the smoke test with `cargo run --example tiny` (see `examples/tiny.rs`).

## 5. AST → instructions (compiler)
- [ ] Walk parsed schema AST top-down (meta → root args → subcommands)
- [ ] Emit string pool entries with dedup (skip if string already interned — see #6)
- [ ] Emit any-data entries (required/type/range nibbles) per arg
- [ ] Emit `load`/`flag`/`jump` sequence for each flag/switch
- [ ] Emit switch-chain (fallthrough-to-next, error at end) for `set switch` blocks
- [ ] Emit default-value path for `let` (optional) args
- [ ] Handle nested `command` blocks (ncmd + block jump-over)
- [ ] Resolve all jump addresses (second pass, once instruction count is known)
- [ ] Test: compile the `forge` example schema end-to-end, diff against hand-written asm

## 6. String interning
- [ ] Build string pool as you emit (not after) — hashmap of string → offset
- [ ] On duplicate string, reuse existing offset instead of appending
- [ ] Confirm labels/descriptions across nested commands also dedup correctly
- [ ] Test: schema with repeated names (like the `d`/`debug` case) → single pool entry

## 7. Binary format
- [ ] Design header: magic bytes, version, section offsets/sizes (string pool, any-data, code)
- [ ] Add Adler-32 checksum field to header
- [ ] Implement writer: header + sections → single binary file
- [ ] Implement loader: read header, verify Adler-32, map sections back into VM
- [ ] Decide corruption behavior (reject load vs. warn) and implement it
- [ ] Test: dump → load → run round-trip produces identical parse results

## ... (required 4–7)
- [ ] Bytecode-level optimization pass (dedup repeated load sequences)
- [ ] Jump table instead of switch-chain for large switches
- [ ] Standalone spec doc (instruction set + encoding)

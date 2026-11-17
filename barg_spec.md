# Compiled file format

```

0      1       2       3       4       5       6       7       8
 2 4 6 | 2 4 6 | 2 4 6 | 2 4 6 | 2 4 6 | 2 4 6 | 2 4 6 | 2 4 6 |
├──────────────────────────────┬───────────────────────────────┤
|          Magic u32           |         Header Len u32        |
├──────────────────────────────┴───────────────────────────────┤
|                         Version u64                          |
├──────────────────────────────────────────────────────────────┤
|                       Strings size u64                       |
├──────────────────────────────────────────────────────────────┤
|                      Any data size u64                       |
├──────────────────────────────────────────────────────────────┤
|                      Bytecode size u64                       |
├──────────────────────────────────────────────────────────────┤
|                        Help size u64                         |
├──────────────────────────────────────────────────────────────┤
|                       Strings <sized>                        |
├──────────────────────────────────────────────────────────────┤
|                       Any data <sized>                       |
├──────────────────────────────────────────────────────────────┤
|                       Bytecode <sized>                       |
├──────────────────────────────────────────────────────────────┤
|                         Help <sized>                         |
└──────────────────────────────────────────────────────────────┘

```

`Header Len` covers the fields after the magic and length themselves, so it is
`40` (version + four section sizes). The trailing Adler-32 checksum is not
included in any section.

The `Help` section is an encoded `HelpSpec` (see `src/help_spec.rs`). It is
optional: a zero-length section means no help metadata was compiled in. The
runtime decodes it with `HelpSpec::decode` and renders help without needing the
original `Command` AST.

# Instruction

```

0               1               2               3              4
0 1 2 3 4 5 6 7 0 1 2 3 4 5 6 7 0 1 2 3 4 5 6 7 0 1 2 3 4 5 6 7|
├───────────────┬───────────────┬──────────────────────────────┤
|   Opcode u8   |  Register u8  |      Reserved / Dead u16     |
├───────────────┴───────────────┴──────────────────────────────┤
|                      Offset / target u32                     |
├──────────────────────────────────────────────────────────────┤
|                       Length / Flags u32                     |
└──────────────────────────────────────────────────────────────┘

```

Each instruction is 12 bytes: `opcode u8` + `reg u8` + `dead u16` +
`offset u32` + `length u32`. For jump-like opcodes the `offset` and `length`
fields are combined into one 8-byte little-endian target.

# barg

DSL based argument parser, help generator, and completion engine.

`barg` reads a small schema DSL, parses a command line against it, and emits
the result as shell code, Python, or JSON. The same schema drives help and
shell completions.

## Status

Runtime behavior is implemented:

- schema parsing → AST
- argv hydration → result map
- output emitters: `bash3`, `bash4`, `python3`, `json`
- help generation (colors, defaults, epilogs, shapes)
- completions: TSV and Nushell JSON

### Why no compiled mode?

An earlier revision shipped an AST → bytecode compiler, a 12-byte VM, and a
binary container. It was removed because it did not pay for itself:

- On an 80 KB schema, `run` and `exec` differ by ~0.2 ms (1.1 ms vs 0.9 ms of
  parsing work). Compiling shaves ~20% off schema parsing, but the absolute
  cost is already ~1 ms.
- The compiled path still loads and runs ~173 KB of bytecode and strings.
- The VM diverged from `run` for custom types. For example, a
  `def mm: "\w+" -> "(<<<{0}>>>)"` transform was applied to defaults at
  compile time but not to user-supplied values at runtime.
- A `.barg` schema can be executable directly through its shebang
  (`#!/usr/bin/barg comp:nu`); a compiled `.bin` cannot, because the Adler-32
  trailer breaks the shebang.

Keeping one execution path avoids keeping the VM, the compiler, and the binary format
in sync, since that does not pay for itself.

## Usage

```sh
barg [run:<fmt>|comp:<fmt>] <file|-> [args...]
barg help [run|comp|help]
```

If the first argument is not a `run:`/`comp:` subcommand, it is treated as the
schema path and the default is `run:json`.

### Run

```sh
barg run:bash3 spec.barg build --release
barg run:bash4 spec.barg build --release
barg run:python3 spec.barg build --release
barg run:json spec.barg build --release
```

Output formats:

| Format | Output |
| --- | --- |
| `bash3` | `NAME=value`, `NAME=(a b)`, assoc as `NAME_keys` / `NAME_values` |
| `bash4` | `declare -a` / `declare -A` |
| `python3` | Python literals |
| `json` | JSON object |

### Complete

```sh
barg comp:tsv spec.barg build --
barg comp:nu spec.barg
```

`comp:tsv` emits `value\tcolor\ttype description` lines; `comp:nu` emits the
Nushell JSON array. When a value is expected, only value completions are
returned (or nothing if the option has none).

A schema can also be executable directly, since the shebang passes the script
path and args to `barg`:

```barg
#!/usr/bin/barg comp:nu
{ ... }
```

```sh
./bun.barg c   # Nushell completions for the `c` prefix
```

### Help

```sh
barg spec.barg -h
barg spec.barg build -h
barg help
barg help run
```

### Colors

Help and every error message share one palette and one `colorize` pass. The
palette matches `barg.sh` and can be overridden with `BARG_COLOR_PALETTE`
(`acc:cmd:req:err:str:any` SGR codes).

Color is enabled automatically when stderr is a terminal and can be controlled
with the usual environment variables:

| Variable | Effect |
| --- | --- |
| `NO_COLOR` (any value) | Disable color |
| `CLICOLOR=0` | Disable color |
| `TERM=dumb` | Disable color |
| `CLICOLOR_FORCE` (non-zero) | Force color even when piped |

Errors are rendered as `ERROR: <program> -> <kind>... <message>` followed by an
optional `help:` hint, for example:

```text
ERROR: forge -> Unknown flag... --job is not a recognized option
help: did you mean --jobs?
```

## Schema

```barg
{
  meta {
    name: "forge"
    summary: 'Build and deploy project artifacts'
    help_enabled: true
    show_defaults: true
    subcommand_required: true
    spare_args_var: 'FORGE_SPARE_ARGS'
    epilog: "{acc}Examples{r}:\n  forge build --release"
  }

  shape: *str

  command "build" {
    meta { summary: 'Compile project targets' }

    set switch "profile" => BUILD_PROFILE {
      d/debug: "debug" "Compile without optimizations"
      r/release: "release" "Compile with full optimizations"
    }

    let switch "target" "native" => BUILD_TARGET {
      w/wasm: "wasm" "Build for WebAssembly"
      n/native: "native" "Build for current machine"
    }

    let o/output :str "./dist" => BUILD_OUTPUT "Output directory"
    let j/jobs :int "4" => BUILD_JOBS "Maximum parallel build jobs"
  }

  let v/verbose :flag => ENABLE_VERBOSE "Enable verbose logging"
}
```

- `meta { ... }` — name, summary, help/completion flags, defaults, epilog,
  spare args.
- `shape: ...` — positional shape (`int *str`).
- `command "name" { ... }` — nested commands.
- `set` / `let` — required / optional options.
- `set switch` / `let switch` — mutually exclusive groups.
- `o/output :str "./dist" => BUILD_OUTPUT "desc"` — short/long, type, default,
  output variable, description.
- `:str`, `:int`, `:flag` — value types.
- `=> NAME` — the variable name in the emitted result.
- `# ...` — line comment, ignored until the end of the line (a `#` inside a
  quoted string is kept).

Commands stack at the left of options: the subcommand chain is the leading run
of non-flag tokens, stopping at the first flag or non-matching token.

## Architecture

| Module | Responsibility |
| --- | --- |
| `parser.rs`, `command.rs` | DSL → AST |
| `hydrate.rs` | argv → result map |
| `emitter.rs` | result → `bash3` / `bash4` / `python3` / `json` |
| `help.rs`, `help_spec.rs` | help rendering + flat `HelpSpec` |
| `completion.rs` | TSV / Nushell completions |

`HelpSpec` is a flat view of the help/completion metadata. It is built from the
AST and lets the renderer work without walking the full `Command` tree.

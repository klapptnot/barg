# barg

DSL based argument parser, help generator, and completion engine.

`barg` reads a small schema DSL, parses a command line against it, and emits
the result as shell code, Python, or JSON. The same schema drives help and
shell completions.

See [SPEC.md](SPEC.md) for the full schema reference.

## Status

Runtime behavior is implemented:

- schema parsing → AST (comments, custom types, help directives, pin/unpin)
- argv hydration → result map (options, switches, value-taking switches, spare args)
- output emitters: `bash3`, `bash4`, `python3`, `json`
- help generation (colors, defaults, epilogs, shapes, dynamic flag padding/wrapping)
- completions: TSV and Nushell JSON (enum values with descriptions, pids, switch values)
- custom type validation (`enum`, `range`, regex, `list`)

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
barg version
barg help [run|comp|version|help]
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
returned (or nothing if the option has none). Enum types complete their values
(with optional descriptions), `pid` completes running processes, and
value-taking switch arguments complete their values.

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

Errors are rendered as `error: <message>` followed by an optional `help:` hint
and usage, for example:

```text
error: unexpected argument '--nope' in 'demo'

Usage: demo [OPTIONS]

For more information, try 'demo --help'.
```

Schema errors include the source location:

```text
error: <stdin>:1: expected a quoted string, found '='
help: wrap the value in single or double quotes
```

## Schema

```barg
{
  meta {
    name: "forge"
    summary: "Build and deploy project artifacts"
    show_defaults: true
    subcommand_required: true
    spare_args_var: "FORGE_SPARE_ARGS"
    epilog: "{acc}Examples{r}:\n  {cmd}forge{r} build --release"
  }

  def format: enum ["jpeg" "JPEG image", "png" "PNG image"]
  def quality: range 70..100
  def duration: enum ["1d" "1 day", "1h" "1 hour"]
  def coord: "(-?\d+)x(-?\d+)" -> "({1}, {2})"
  def coords: list coord

  help h/help "Show this help message and exit"
  pin let v/verbose :flag => ENABLE_VERBOSE "Enable verbose logging"

  command "build" {
    meta { summary: "Compile project targets" }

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
    let f/format :format "png" => BUILD_FORMAT "Output format"
    let Q/quality :quality "80" => BUILD_QUALITY "Output quality"
    let c/coords :coords => COORDINATES "Coordinates to send"
  }

  command "deploy" {
    meta { summary: "Upload build artifacts" }

    set switch "mode" => MODE_FLAG MODE_VALUE {
      a/add :duration "Add duration"
      r/remove :duration "Subtract duration"
    }
  }
}
```

- `meta { ... }` — name, summary, version, author, defaults, subcommand
  requirement, epilog, spare args.
- `shape: ...` — positional shape (`int *str`, `str`).
- `command "name" { ... }` — nested commands.
- `set` / `let` — required / optional options; `let` requires a default string
  (except list types, which take no default and may be repeated).
- `set switch` / `let switch` — mutually exclusive groups; flag-style or
  value-taking args.
- `def name: ...` — custom types: `enum`, `range`, regex, `list <type>`.
- `help` — help flag directive (`help`, `help -`, custom flag, optional variable).
- `pin` / `unpin` — cascade options/switches/help to descendants, or stop the
  cascade.
- `o/output :str "./dist" => BUILD_OUTPUT "desc"` — short/long, type, default,
  output variable, description.
- `:str`, `:int`, `:num`, `:pid`, `:flag` — built-in value types.
- `=> NAME` — the variable name in the emitted result.
- `# ...` — line comment; a shebang line is just a comment.

See [SPEC.md](SPEC.md) for the full schema reference.

Commands stack at the left of options: the subcommand chain is the leading run
of non-flag tokens, stopping at the first flag or non-matching token.

## Architecture

| Module | Responsibility |
| --- | --- |
| `parser.rs`, `command.rs` | DSL → AST (comments, types, help directives, pin/unpin) |
| `validate.rs`, `regex.rs` | custom type validation and regex engine |
| `hydrate.rs` | argv → result map |
| `emitter.rs` | result → `bash3` / `bash4` / `python3` / `json` |
| `help.rs`, `help_spec.rs` | help rendering + flat `HelpSpec` |
| `completion.rs` | TSV / Nushell completions |
| `report.rs` | diagnostics and runtime errors |
| `types.rs` | string pool |
| `main.rs` | CLI entry point |

`HelpSpec` is a flat view of the help/completion metadata. It is built from the
AST and lets the renderer work without walking the full `Command` tree.

## See also

- [SPEC.md](SPEC.md) — full schema reference.
- [spec.barg](spec.barg) — complete schema exercising every feature.

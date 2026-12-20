# barg schema specification

`barg` reads a schema written in a small DSL, parses a command line against it,
and emits the result as shell code, Python, or JSON. The same schema drives
help and shell completions.

A schema is a single `{ ... }` block. Comments start with `#` and run to the
end of the line. A shebang line is just a comment, so a schema can be executable
directly:

```barg
#!/usr/bin/barg comp:nu
{ ... }
```

## Keywords

Each entry shows the BNF-like form and a minimal example. Follow the link for
the full description, behavior, command-line forms, and examples.

- **`meta`** — [details](#meta)
  ```barg
  # meta { <key>: <value> ... }
  meta { name: "demo" summary: "Demo" }
  ```

- **`command`** — [details](#command)
  ```barg
  # command "<name>" { <body> }
  command "build" { meta { summary: "Build" } }
  ```

- **`shape`** — [details](#shape)
  ```barg
  # shape: <type>... [*<type>]
  shape: int *str
  ```

- **`def`** — [details](#def)
  ```barg
  # def <name>: <type-def>
  def format: enum ["jpeg", "png"]
  ```

- **`let`** — [details](#let)
  ```barg
  # let [<short>/]<long> :<type> "<default>" => <VAR> "<desc>"
  let o/output :str "./dist" => OUT "Output directory"
  ```

- **`set`** — [details](#set)
  ```barg
  # set [<short>/]<long> :<type> => <VAR> "<desc>"
  set N/name :str => NAME "Build name"
  ```

- **`let switch` / `set switch`** — [details](#switch)
  ```barg
  # let switch "<name>" ["<default>"] => <VAR> [<VALUE_VAR>] { <args> }
  def duration: enum ["1d"]
  let switch "mode" => MODE_FLAG MODE_VALUE {
    r/remove :duration "1d" "Remove duration"
  }
  ```

- **`pin`** — [details](#pin)
  ```barg
  # pin let ... | pin help ...
  pin let v/verbose :flag => VERBOSE "Enable verbose logging"
  ```

- **`unpin`** — [details](#unpin)
  ```barg
  # unpin <VAR>...
  unpin VERBOSE
  ```

- **`help`** — [details](#help)
  ```barg
  # help [<flag-spec>|"-"] ["<desc>"] [<VAR>]
  help h/help "Show usage" SHOW_USAGE
  ```

- **`#` comment** — [details](#comments)
  ```barg
  # comment until end of line
  ```


Types and meta keys are listed in [types](#types) and [meta keys](#meta-keys).

## meta

`meta { ... }` attaches metadata to the current command scope.

| Key | Value | Default | Behavior |
| --- | --- | --- | --- |
| `name` | string | command key / `root` | Program name used in help and usage. |
| `summary` / `desc` | string | none | Description shown in help and subcommand lists. |
| `version` | string | none | Version metadata (parsed; not currently rendered by help). |
| `author` | string | none | Author metadata (parsed; not currently rendered by help). |
| `show_defaults` | bool | `false` | Show option defaults in help and completions. The root value also applies to descendants. |
| `subcommand_required` | bool | `false` | Require a subcommand. |
| `epilog` / `examples` | string | none | Footer text. Supports color placeholders (see [meta keys](#meta-keys)). |
| `spare_args_var` | string | none | Variable name for leftover positional arguments. Must not be empty. |

Example:

```barg
meta {
  name: "forge"
  summary: "Build and deploy project artifacts"
  show_defaults: true
  subcommand_required: true
  spare_args_var: "FORGE_SPARE_ARGS"
  epilog: "{acc}Examples{r}:\n  {cmd}forge{r} build --release"
}
```

## command

`command "<name>" { ... }` declares a subcommand. Commands nest arbitrarily.

Behavior:

- `BARG_COMMAND` is always emitted as an array of the command path
  (for example `["forge", "build"]`).
- A subcommand inherits custom types, pinned options/switches, and pinned help
  from its parent.

Example:

```barg
command "build" {
  meta { summary: "Compile project targets" }
  let o/output :str "./dist" => OUT "Output directory"
}
```

## shape

`shape: ...` declares positional arguments for help usage and positional
completion.

Forms:

- `shape: *<type>` — variadic only.
- `shape: <type> *<type>` — fixed arguments followed by a variadic tail.
- `shape: <type> <type> *<type>` — multiple fixed arguments plus a variadic tail.
- `shape: <type>` — fixed-only (no variadic tail).
- `shape: <type> <type>` — multiple fixed-only arguments.

Behavior:

- Types may be built-in or custom. Enum types provide positional value
  completion.
- A shape ends at the end of the line; fixed-only shapes need no trailing
  marker.
- Shape does not bind variables. Leftover positional arguments are collected
  by `spare_args_var`.

Example:

```barg
shape: int *str
```

## def

`def <name>: <type-def>` defines a custom type. Custom types are scoped and
cascade to descendants; define a type before using it.

Type definitions are line-based: `list <type>`, `range <min>..<max>`, and
`"<pattern>" -> "<template>"` must fit on the `def` line. For `enum`, the
opening `[` must be on the same line, while the values and closing `]` may
span multiple lines.

| Type | Syntax | Validation | Completion |
| --- | --- | --- | --- |
| enum | `enum ["value" "desc", ...]` | value must be in the list | values, with optional descriptions |
| range | `range <min>..<max>` | integer in the inclusive range | none |
| regex | `[regex] "<pattern>" -> "<template>"` | full-string match; transforms with `{0}`, `{1}`, ... | none |
| list | `list <type>` | each element must match `<type>` | element completions |

`list <type>` defines a repeatable option type. `<type>` may be a scalar type
(`str`, `int`, `num`, `pid`), an enum/range/regex def, or any defined type that
is not a list. `flag` cannot be wrapped in a list, and list types cannot be
nested. List types are only valid for `let`/`set` options, not switch arguments
or positional shapes.

Example:

```barg
def size: "(\d+)x(\d+)" -> "({1}, {2})"
def coord: regex "(-?\d+)x(-?\d+)" -> "({1}, {2})"
def format: enum ["jpeg" "JPEG image", "png" "PNG image", "webp"]
def quality: range 70..100
def coords: list size
```

The `regex` keyword is optional; a bare quoted pattern is also accepted.

## let

`let` declares an optional option or flag.

```barg
let [<short>/]<long> :<type> "<default>" => <VAR> "<desc>"
let [<short>/]<long> :flag => <VAR> "<desc>"
```

Flag forms:

- `s/long` — short `-s` and long `--long`.
- `long` — long `--long` only.
- `s` — single-character short `-s` only.

Behavior:

- Non-flag options require a quoted default string; it may be empty (`""`).
- Flags have no default and are `false` unless passed.
- List-typed options take no default: a default is a schema error
  (`list types take no default`).
- Values: `--long value`, `--long=value`, `-s value`, `-s=value`. Values
  starting with `-` need the `=` form.
- The output variable receives the value, or `true` / `false` for flags.
- A list-typed option may be repeated; each occurrence appends one validated
  value. When absent, it yields an empty list.

Example:

```barg
let o/output :str "./dist" => OUT "Output directory"
let j/jobs :int "4" => JOBS "Maximum parallel build jobs"
let v/verbose :flag => VERBOSE "Enable verbose logging"
def coords: list size
let c/coords :coords => COORDINATES "Coordinates to send"
```

## set

`set` declares a required option.

```barg
set [<short>/]<long> :<type> => <VAR> "<desc>"
```

Behavior:

- No default is accepted.
- `set ... :flag` is an error: a required flag makes no sense.
- Missing a required option is a runtime error.
- Flag forms and value parsing are the same as `let`.
- A list-typed `set` requires at least one value; each occurrence appends one
  validated element.

Example:

```barg
set N/name :str => NAME "Build name"
set t/token :str => TOKEN "Authentication token"
def coords: list size
set c/coords :coords => COORDINATES "Coordinates to send"
```

## switch

`let switch` and `set switch` declare mutually exclusive flag groups.

```barg
set switch "<name>" => <VAR> [<VALUE_VAR>] { <args> }
let switch "<name>" ["<default>"] => <VAR> [<VALUE_VAR>] { <args> }
```

Arguments:

```barg
<short>/<long>: "<value>" "<desc>"              # flag-style, no value
<short>/<long> :<type> ["<default>"] "<desc>"   # value-taking
```

Flag forms are the same as `let` (`s/long`, `long`, `s`). Value-taking
arguments accept `--flag value`, `--flag=value`, `-f value`, and `-f=value`.

Behavior:

- Passing two variants of the same group at once is an error.
- A required group (`set switch`) missing all variants is an error.
- With one output variable, only flag-style arguments are allowed; the variable
  receives the literal value.
- With two output variables, the first receives the flag name (long form if
  available, otherwise short, without dashes) and the second receives the
  value (the literal value for flag-style arguments, or the supplied value for
  value-taking arguments).
- A switch group with any value-taking argument must have two output variables;
  otherwise validation fails. Flag-style arguments have a stable literal value,
  so the value alone identifies the variant; value-taking arguments receive
  user input, so the flag name is also needed.
- For `let switch`, the group default is used when no variant is passed: with
  one variable, `VAR=<default>`; with two, `FLAG_VAR=""`,
  `VALUE_VAR=<default>`.
- For `let switch`, a value-taking argument's default is used when its flag is
  passed without a value.
- `set switch` arguments cannot have defaults; a missing value is an error.
- `pin set switch` is disallowed.

Fine (one output variable, all flag-style):

```barg
set switch "mode" => M_V {
  a/add: "add" "Add any duration to commit timestamps"
  r/remove: "remove" "Subtract any duration from commit timestamps"
}
```

With `--add`: `M_V="add"`. With `--remove`: `M_V="remove"`.

Fine (two output variables, all value-taking):

```barg
def duration: enum ["1d" "1 day", "12h41m" "12h41m"]
set switch "mode" => M_F M_V {
  a/add :duration "Add any duration to commit timestamps"
  r/remove :duration "Subtract any duration from commit timestamps"
}
```

With `--add 12h41m`: `M_F="add"`, `M_V="12h41m"`.
With `--remove 1d`: `M_F="remove"`, `M_V="1d"`.

Flag-style arguments also work with two output variables: the first receives
the flag name and the second the literal value.

Fails (one output variable with a value-taking argument):

```barg
def duration: enum ["1d" "1 day", "12h41m" "12h41m"]
set switch "mode" => M_V {
  a/add :duration "Add any duration to commit timestamps"
  r/remove :duration "Subtract any duration from commit timestamps"
}
```

## pin

`pin` is a modifier that makes a declaration cascade to every descendant.

```barg
pin let [<short>/]<long> :<type> "<default>" => <VAR> "<desc>"
pin let switch "<name>" ["<default>"] => <VAR> [<VALUE_VAR>] { <args> }
pin help [<flag-spec>|"-"] ["<desc>"] [<VAR>]
```

Behavior:

- `pin let` makes the option/switch cascade to all descendants.
- `pin set` is disallowed: required options in every subcommand are usually a
  mistake.
- `pin help` makes the help binding cascade.
- A descendant can stop the cascade with `unpin` and redeclare the variable
  locally.

Example:

```barg
pin let v/verbose :flag => VERBOSE "Enable verbose logging"
pin help H/usage "Show inspect usage"
```

## unpin

`unpin <VAR> [<VAR> ...]` stops the cascade for inherited pinned options/switches
by output variable name in the current scope.

Behavior:

- Unpinning a key that is not pinned in the parent scope is an error.
- After unpinning, the variable can be redeclared locally.

Example:

```barg
unpin VERBOSE
let v/verbose :flag => INSPECT_VERBOSE "Inspect verbosely"
```

## help

`help` controls the help flag for the current scope.

```barg
help
help -
help <flag-spec> ["<desc>"] [<VAR>]
```

Forms:

- `help` — reset to the builtin `-h, --help` flag.
- `help -` — disable the help flag in this scope.
- `help <flag-spec> ["<desc>"] [<VAR>]` — custom help flag.
  - `<flag-spec>`: `s/long`, `long`, or `s`.
  - `"<desc>"` defaults to `"Show this help message and exit"`.
  - `<VAR>`: if present, passing the flag sets `<VAR>=true` instead of printing
    help and exiting.

Behavior:

- With no `help` directive, the builtin `-h, --help` is available.
- `pin help ...` cascades the binding to descendants; a bare `help` in a
  descendant resets to the builtin.
- A disabled help flag is not advertised in help or completions.

Example:

```barg
help h/help "Show usage" SHOW_USAGE
```

## comments

`#` starts a line comment that runs to the end of the line. A `#` inside a
quoted string is kept as part of the string. A shebang line such as
`#!/usr/bin/barg comp:nu` is just a comment; it makes the schema executable
directly.

Example:

```barg
#!/usr/bin/barg comp:nu
# Custom types
def format: enum ["jpeg", "png"]
let m/message :str "a # b" => MESSAGE "Hash inside a string"
```


## types

Built-in types:

| Type | Meaning | Completion |
| --- | --- | --- |
| `str` | any string | none |
| `int` | integer (i64) | none |
| `num` | number (f64) | none |
| `pid` | process id (integer) | running processes |
| `flag` | boolean flag (no value) | none |

Custom types are defined with `def` (see [def](#def)). Enum types provide value
completion with optional descriptions.

Example:

```barg
def format: enum ["jpeg", "png"]
let t/timeout :num "1.5" => TIMEOUT "Timeout in seconds"
let P/pid :pid "1" => PID "Process id"
let f/format :format "png" => FORMAT "Output format"
```

## meta keys

See [meta](#meta) for the key table. Epilog placeholders:

| Placeholder | Meaning |
| --- | --- |
| `{acc}` | accent |
| `{cmd}` | command |
| `{req}` | required |
| `{err}` | error |
| `{str}` | string |
| `{any}` | any |
| `{r}` | reset |

`\{` emits a literal `{`. Unknown placeholders are left untouched.

Example:

```barg
epilog: "{acc}Examples{r}:\n  {cmd}forge{r} build --release"
```

## result variables

- `=> VAR` binds an option/switch output variable.
- `BARG_COMMAND` is always emitted as an array of the command path.
- `spare_args_var` emits `<VAR>_COUNT` always and `<VAR>` (array) when
  non-empty.
- List-typed options emit an array; an absent `let` list emits an empty array.
- Flags emit `true` / `false`.
- Switch groups emit the flag name and/or value as described in
  [switch](#switch).

Example:

```barg
meta { spare_args_var: "FORGE_SPARE_ARGS" }
```

## Full example

See [`spec.barg`](spec.barg) for a complete schema exercising every feature
shown in the [README](README.md).

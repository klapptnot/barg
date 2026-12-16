use crate::parser::{PARSER_EXPECT, Parser};
use std::collections::HashMap;
use std::error::Error;
use std::fmt;

const MAX_NESTING_DEPTH: usize = 39;

#[derive(Debug)]
pub struct Command<'a> {
    pub name: &'a str,
    pub meta: Option<Metablock<'a>>,
    pub shape: ParamShape<'a>,
    pub commands: HashMap<&'a str, Command<'a>>,
    pub options: HashMap<&'a str, Parameter<'a>>,
    pub switch: HashMap<&'a str, SwitchGroup<'a>>,
    pub types: HashMap<TypeId, TypeDef<'a>>,
    pub type_names: HashMap<&'a str, TypeId>,
    /// `unpin KEY` directives: (key, line).
    pub unpins: Vec<(&'a str, usize)>,
    /// `help` directive for this scope; `None` means not declared.
    pub help: Option<HelpBinding<'a>>,
    /// Whether the `help` directive cascades to descendants (`pin help`).
    pub help_pinned: bool,
    pub line: usize,
}

#[derive(Debug)]
pub struct Metablock<'a> {
    /// Short human-readable description of the command/section.
    pub desc: Option<&'a str>,
    /// Program or command version (useful for `--version` or completions).
    pub version: Option<&'a str>,
    /// Author or maintainer info (for help/footer output).
    pub author: Option<&'a str>,
    /// Show default values in help message, and completions
    pub show_defaults: bool,
    /// Whether this command requires a subcommand to be valid.
    pub subcommand_required: bool,
    /// Optional footer shown after the options (examples, notes, ...).
    pub epilog: Option<&'a str>,
    /// Variable name that receives leftover positional arguments.
    pub spare_args_var: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct Parameter<'a> {
    pub short: Option<char>,
    pub long: Option<&'a str>,
    pub label: Option<&'a str>,
    pub r#type: Option<ValueType>,
    pub required: bool,
    pub def: Option<&'a str>,
    pub desc: Option<&'a str>,
    pub pinned: bool,
    pub line: usize,
}

#[derive(Debug)]
pub struct SwitchGroup<'a> {
    pub name: Option<&'a str>,
    pub label: Option<&'a str>,
    /// Second output variable: the value supplied to a value-taking switch arg.
    pub value_label: Option<&'a str>,
    pub required: bool,
    pub def: Option<&'a str>,
    pub args: Vec<SwitchArg<'a>>,
    pub pinned: bool,
    pub line: usize,
}

#[derive(Debug)]
pub struct SwitchArg<'a> {
    pub short: Option<char>,
    pub long: Option<&'a str>,
    /// Literal value for a flag-style switch arg (`flag: "value" "desc"`).
    pub value: Option<&'a str>,
    /// Value type for a value-taking switch arg (`flag :type "desc"`).
    pub r#type: Option<ValueType>,
    /// Default value for a value-taking arg in an optional switch.
    pub def: Option<&'a str>,
    pub desc: Option<&'a str>,
}

#[derive(Debug)]
pub struct ParamShape<'a> {
    pub fixed: Option<Vec<&'a str>>,
    pub variaditic: Option<&'a str>,
    /// Whether a `shape:` declaration was actually present.
    pub declared: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(pub u8);

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum ValueType {
    Str,
    Int,
    Num,
    Pid,
    Flag,
    Custom(TypeId),
}

impl ValueType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ValueType::Str => "str",
            ValueType::Int => "int",
            ValueType::Num => "num",
            ValueType::Pid => "pid",
            ValueType::Flag => "flag",
            ValueType::Custom(_) => "custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    Enum,
    Range,
    Regex,
}

#[derive(Debug, PartialEq, Clone)]
pub struct TypeDef<'a> {
    pub name: &'a str,
    pub kind: TypeKind,
    pub args: Vec<&'a str>,
    /// Optional per-value descriptions (same length as `args` for enums).
    pub descs: Vec<Option<&'a str>>,
}

/// The `help` directive for a scope.
#[derive(Debug, Clone, Copy)]
pub struct HelpBinding<'a> {
    pub short: Option<char>,
    pub long: Option<&'a str>,
    pub ident: Option<&'a str>,
    pub text: &'a str,
    pub disabled: bool,
}

impl<'a> HelpBinding<'a> {
    pub fn builtin() -> Self {
        Self {
            short: Some('h'),
            long: Some("help"),
            ident: None,
            text: "Show this help message and exit",
            disabled: false,
        }
    }

    pub fn disabled() -> Self {
        Self {
            short: None,
            long: None,
            ident: None,
            text: "",
            disabled: true,
        }
    }
}

impl<'a> Command<'a> {
    pub fn new(name: Option<&'a str>) -> Self {
        Self {
            name: name.unwrap_or("root"),
            meta: None,
            shape: ParamShape::new(),
            commands: HashMap::new(),
            options: HashMap::new(),
            switch: HashMap::new(),
            types: HashMap::new(),
            type_names: HashMap::new(),
            unpins: Vec::new(),
            help: None,
            help_pinned: false,
            line: 1,
        }
    }

    pub fn parse(self, parser: &'a Parser) -> Result<Self, Box<dyn Error>> {
        self.parse_with_types(parser, &HashMap::new(), 0)
    }

    fn parse_with_types(
        mut self,
        parser: &'a Parser,
        inherited_types: &HashMap<&'a str, TypeId>,
        depth: usize,
    ) -> Result<Self, Box<dyn Error>> {
        let mut known_types = inherited_types.clone();
        self.line = parser.line();
        parser.expect('{')?;

        loop {
            let word = parser.next_token(128)?;

            let delim = parser.peek_delim().expect(PARSER_EXPECT);
            if delim == '}' {
                parser.take_delim();
                break;
            }

            match word {
                "command" => {
                    parser.expect_whitespace()?;
                    let name = parser.expect_string()?;

                    if depth >= MAX_NESTING_DEPTH {
                        return parser.fail_with_styled_help(
                            "これは私たちのセカイを壊してしまう！ (´；ω；｀)",
                            "Keep nesting to a {bi}memories{rbi} safe level (e.g. 39)",
                        );
                    }

                    let sub = Command::new(Some(name)).parse_with_types(
                        parser,
                        &known_types,
                        depth + 1,
                    )?;
                    if self.commands.contains_key(name) {
                        return parser.fail_with_help(
                            format!("command `{name}` is declared more than once"),
                            "rename one of the commands",
                        );
                    }
                    self.commands.insert(name, sub);
                }
                "shape" => {
                    parser.expect(':')?;
                    self.shape.parse(parser)?;
                }
                "meta" => {
                    if self.meta.is_some() {
                        return parser.fail_with_help(
                            "duplicated meta block",
                            "each command may have at most one `meta { ... }` block",
                        );
                    }
                    let mut meta = Metablock::new();
                    if let Some(name) = meta.parse(parser)? {
                        self.name = name;
                    }

                    self.meta = Some(meta);
                }
                "def" => {
                    parser.expect_whitespace()?;
                    let (name, ntype) = parse_type(parser)?;

                    if self.type_names.contains_key(name) {
                        return parser.fail_with_help(
                            format!("type `{name}` is defined more than once"),
                            "rename one of the types",
                        );
                    }

                    let Some(id) = parser.next_type_id() else {
                        return parser.fail_with_help(
                            "too many custom types",
                            "a schema may define at most 256 `def` types",
                        );
                    };
                    let id = TypeId(id);
                    self.type_names.insert(name, id);
                    self.types.insert(id, ntype);
                    known_types.insert(name, id);
                }
                "let" | "set" => {
                    let is_req = word.starts_with("s");
                    self.insert_declaration(parser, is_req, false, &known_types)?;
                }
                "help" => {
                    self.parse_help(parser, false)?;
                }
                "pin" => {
                    let kind = parser.next_token(64)?;
                    match kind {
                        "let" => self.insert_declaration(parser, false, true, &known_types)?,
                        "set" => self.insert_declaration(parser, true, true, &known_types)?,
                        "help" => self.parse_help(parser, true)?,
                        _ => {
                            return parser.fail_with_help(
                                format!(
                                    "expected `let`, `set`, or `help` after `pin`, found `{kind}`"
                                ),
                                "use `pin let ...`, `pin set ...`, or `pin help ...`",
                            );
                        }
                    }
                }
                "unpin" => loop {
                    let key = parser.next_token(64)?;
                    let delim = parser.peek_delim();

                    if key.is_empty() && delim == Some('}') {
                        break;
                    }

                    if is_keyword(key) {
                        parser.stage_set(key);
                        break;
                    }

                    let line = parser.line();
                    self.unpins.push((key, line));
                },
                _ => {
                    return parser.fail_with_help(
                        format!("unknown keyword `{word}`"),
                        "expected one of: command, shape, meta, def, let, set, pin, unpin, help",
                    );
                }
            }
        }
        Ok(self)
    }

    fn parse_help(&mut self, parser: &'a Parser, pinned: bool) -> Result<(), Box<dyn Error>> {
        if self.help.is_some() {
            return parser.fail_with_help(
                "duplicated help directive",
                "each scope may have at most one `help` directive",
            );
        }

        if parser.peek_char()? == '}' {
            self.help = Some(HelpBinding::builtin());
            self.help_pinned = pinned;
            return Ok(());
        }

        let word = parser.next_word_until(64, true)?;

        if word.is_empty() || is_keyword(word) {
            if !word.is_empty() {
                parser.stage_set(word);
            }
            self.help = Some(HelpBinding::builtin());
            self.help_pinned = pinned;
            return Ok(());
        }

        if word == "-" {
            self.help = Some(HelpBinding::disabled());
            self.help_pinned = pinned;
            return Ok(());
        }

        let (short, long) = parser.parse_flag_spec(word)?;

        let mut ident = None;
        let mut text = None;

        loop {
            let next = parser.peek_char()?;
            if next == '}' {
                break;
            }
            if next == '\'' || next == '"' {
                if text.is_some() {
                    return parser.fail_with_help(
                        "duplicated help text",
                        "the `help` directive takes at most one quoted string",
                    );
                }
                text = Some(parser.expect_string()?);
                continue;
            }
            let token = parser.next_token(64)?;
            if token.is_empty() || is_keyword(token) {
                if !token.is_empty() {
                    parser.stage_set(token);
                }
                break;
            }
            if ident.is_some() {
                return parser.fail_with_help(
                    "duplicated help identifier",
                    "the `help` directive takes at most one identifier",
                );
            }
            ident = Some(parser.check_ident(token)?);
        }

        self.help = Some(HelpBinding {
            short,
            long,
            ident,
            text: text.unwrap_or("Show this help message and exit"),
            disabled: false,
        });
        self.help_pinned = pinned;
        Ok(())
    }

    fn insert_declaration(
        &mut self,
        parser: &'a Parser,
        is_req: bool,
        pinned: bool,
        known_types: &HashMap<&'a str, TypeId>,
    ) -> Result<(), Box<dyn Error>> {
        match parse_declaration(parser, is_req, pinned, known_types)? {
            Declaration::Param(param) => {
                if pinned && param.required {
                    return Err(Box::new(ScopeError {
                        kind: "Invalid pin",
                        source: parser.source_name().to_string(),
                        line: param.line,
                        message: "`pin set` is not allowed: required options in every subcommand are usually a mistake".to_string(),
                        help: Some("use `pin let` for optional options".to_string()),
                    }));
                }

                let label = param.label.unwrap();
                if let Some(existing) = self.options.get(label) {
                    return Err(Box::new(ScopeError {
                        kind: "Duplicate output variable",
                        source: parser.source_name().to_string(),
                        line: param.line,
                        message: format!(
                            "output variable `{label}` is already used on line {}",
                            existing.line
                        ),
                        help: Some("use a unique `=> NAME` for each option".to_string()),
                    }));
                }
                self.options.insert(label, param);
            }
            Declaration::Switch(switch) => {
                if pinned && switch.required {
                    return Err(Box::new(ScopeError {
                        kind: "Invalid pin",
                        source: parser.source_name().to_string(),
                        line: switch.line,
                        message: "`pin set switch` is not allowed: required options in every subcommand are usually a mistake".to_string(),
                        help: Some("use `pin let` for optional options".to_string()),
                    }));
                }

                let label = switch.label.unwrap();
                if let Some(existing) = self.switch.get(label) {
                    return Err(Box::new(ScopeError {
                        kind: "Duplicate output variable",
                        source: parser.source_name().to_string(),
                        line: switch.line,
                        message: format!(
                            "output variable `{label}` is already used on line {}",
                            existing.line
                        ),
                        help: Some("use a unique `=> NAME` for each option".to_string()),
                    }));
                }
                self.switch.insert(label, switch);
            }
        }

        Ok(())
    }
}

enum Declaration<'a> {
    Param(Parameter<'a>),
    Switch(SwitchGroup<'a>),
}

fn parse_declaration<'a>(
    parser: &'a Parser,
    is_req: bool,
    pinned: bool,
    known_types: &HashMap<&'a str, TypeId>,
) -> Result<Declaration<'a>, Box<dyn Error>> {
    let kind = parser.next_word_until(64, false)?;

    if kind == "switch" {
        parser.expect_whitespace()?;

        let mut switch = SwitchGroup::new(is_req).parse(parser, known_types)?;
        switch.pinned = pinned;
        Ok(Declaration::Switch(switch))
    } else {
        parser.stage_set(kind);
        let mut param = Parameter::new(is_req).parse(parser, known_types)?;
        param.pinned = pinned;
        Ok(Declaration::Param(param))
    }
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "command" | "shape" | "meta" | "def" | "let" | "set" | "pin" | "unpin" | "help"
    )
}

/// The effective options/switches of a command: its own declarations plus the
/// pinned options inherited from ancestors (minus anything it unpinned).
pub struct Scope<'a> {
    pub options: Vec<&'a Parameter<'a>>,
    pub switches: Vec<&'a SwitchGroup<'a>>,
    pub pinned_options: Vec<&'a Parameter<'a>>,
    pub pinned_switches: Vec<&'a SwitchGroup<'a>>,
}

#[derive(Debug)]
pub struct ScopeError {
    /// Short category shown in the diagnostic header.
    pub kind: &'static str,
    pub source: String,
    pub line: usize,
    pub message: String,
    pub help: Option<String>,
}

impl fmt::Display for ScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error: {}:{}: {}", self.source, self.line, self.message)?;
        if let Some(help) = &self.help {
            write!(f, "\nhelp: {help}")?;
        }
        Ok(())
    }
}

impl Error for ScopeError {}

struct FlagEntry<'a> {
    short: Option<char>,
    long: Option<&'a str>,
    line: usize,
    inherited: bool,
    label: Option<&'a str>,
}

struct KeyEntry<'a> {
    label: &'a str,
    line: usize,
    inherited: bool,
}

impl<'a> Command<'a> {
    pub fn scope(
        &'a self,
        inherited_pinned_options: &[&'a Parameter<'a>],
        inherited_pinned_switches: &[&'a SwitchGroup<'a>],
    ) -> Scope<'a> {
        let unpinned = |label: Option<&str>| self.unpins.iter().any(|(key, _)| Some(*key) == label);

        let mut pinned_options: Vec<&'a Parameter<'a>> = inherited_pinned_options
            .iter()
            .filter(|param| !unpinned(param.label))
            .copied()
            .collect();
        let mut pinned_switches: Vec<&'a SwitchGroup<'a>> = inherited_pinned_switches
            .iter()
            .filter(|group| !unpinned(group.label))
            .copied()
            .collect();

        for param in self.options.values() {
            if param.pinned {
                pinned_options.push(param);
            }
        }
        for group in self.switch.values() {
            if group.pinned {
                pinned_switches.push(group);
            }
        }

        let mut options: Vec<&'a Parameter<'a>> = self.options.values().collect();
        for param in &pinned_options {
            if !self.options.values().any(|own| own.label == param.label) {
                options.push(param);
            }
        }

        let mut switches: Vec<&'a SwitchGroup<'a>> = self.switch.values().collect();
        for group in &pinned_switches {
            if !self.switch.values().any(|own| own.label == group.label) {
                switches.push(group);
            }
        }

        Scope {
            options,
            switches,
            pinned_options,
            pinned_switches,
        }
    }

    pub fn validate(&'a self, source: &str) -> Result<(), Vec<ScopeError>> {
        let mut errors = Vec::new();
        self.validate_command(source, &[], &[], &[], &mut errors);

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn validate_command(
        &'a self,
        source: &str,
        path: &[&str],
        inherited_pinned_options: &[&'a Parameter<'a>],
        inherited_pinned_switches: &[&'a SwitchGroup<'a>],
        errors: &mut Vec<ScopeError>,
    ) {
        let scope = self.scope(inherited_pinned_options, inherited_pinned_switches);
        let path_str = if path.is_empty() {
            "root".to_string()
        } else {
            path.join(" ")
        };

        for (key, line) in &self.unpins {
            let found = inherited_pinned_options
                .iter()
                .any(|param| param.label == Some(*key))
                || inherited_pinned_switches
                    .iter()
                    .any(|group| group.label == Some(*key));

            if !found {
                errors.push(ScopeError {
                    kind: "Invalid unpin",
                    source: source.to_string(),
                    line: *line,
                    message: format!(
                        "`unpin {key}` in `{path_str}`: `{key}` is not a pinned option in the parent scope"
                    ),
                    help: Some(
                        "remove the `unpin` or pin the option in the parent command first"
                            .to_string(),
                    ),
                });
            }
        }

        let mut flags: Vec<FlagEntry<'a>> = Vec::new();

        for param in &scope.options {
            let param = *param;
            flags.push(FlagEntry {
                short: param.short,
                long: param.long,
                line: param.line,
                inherited: inherited_pinned_options
                    .iter()
                    .any(|pinned| std::ptr::eq(*pinned, param)),
                label: param.label,
            });
        }

        for group in &scope.switches {
            let group = *group;
            let inherited = inherited_pinned_switches
                .iter()
                .any(|pinned| std::ptr::eq(*pinned, group));

            if group.value_label.is_none() && group.args.iter().any(|arg| arg.r#type.is_some()) {
                errors.push(ScopeError {
                    kind: "Invalid switch",
                    source: source.to_string(),
                    line: group.line,
                    message: format!(
                        "switch group `{}` has value-taking arguments but only one output variable",
                        group.name.unwrap_or("switch")
                    ),
                    help: Some("give the switch two output variables: `=> FLAG VALUE`".to_string()),
                });
            }

            for arg in &group.args {
                flags.push(FlagEntry {
                    short: arg.short,
                    long: arg.long,
                    line: group.line,
                    inherited,
                    label: group.label,
                });
            }
        }

        for i in 0..flags.len() {
            for j in (i + 1)..flags.len() {
                let a = &flags[i];
                let b = &flags[j];

                if a.inherited && b.inherited {
                    continue;
                }

                if !a.inherited && !b.inherited {
                    if let Some(short) = a.short
                        && Some(short) == b.short
                    {
                        errors.push(ScopeError {
                            kind: "Duplicate option",
                            source: source.to_string(),
                            line: a.line,
                            message: format!(
                                "short `-{short}` in `{path_str}` is already used on line {}",
                                b.line
                            ),
                            help: Some(
                                "rename one of the options or remove the duplicate".to_string(),
                            ),
                        });
                    }

                    if let Some(long) = a.long
                        && Some(long) == b.long
                    {
                        errors.push(ScopeError {
                            kind: "Duplicate option",
                            source: source.to_string(),
                            line: a.line,
                            message: format!(
                                "long `--{long}` in `{path_str}` is already used on line {}",
                                b.line
                            ),
                            help: Some(
                                "rename one of the options or remove the duplicate".to_string(),
                            ),
                        });
                    }

                    continue;
                }

                let (own, pinned) = if a.inherited { (b, a) } else { (a, b) };

                let collision = if let Some(short) = own.short
                    && Some(short) == pinned.short
                {
                    Some(format!("short `-{short}`"))
                } else if let Some(long) = own.long
                    && Some(long) == pinned.long
                {
                    Some(format!("long `--{long}`"))
                } else {
                    None
                };

                if let Some(collision) = collision {
                    errors.push(ScopeError {
                        kind: "Conflicting option",
                        source: source.to_string(),
                        line: own.line,
                        message: format!(
                            "{collision} in `{path_str}` collides with pinned `--{}` (line {})",
                            pinned.long.unwrap_or(""),
                            pinned.line
                        ),
                        help: Some(format!(
                            "add `unpin {}` to `{path_str}` before redeclaring it",
                            pinned.label.unwrap_or("")
                        )),
                    });
                }
            }
        }

        let mut keys: Vec<KeyEntry<'a>> = Vec::new();

        for param in &scope.options {
            let param = *param;
            if let Some(label) = param.label {
                keys.push(KeyEntry {
                    label,
                    line: param.line,
                    inherited: inherited_pinned_options
                        .iter()
                        .any(|pinned| std::ptr::eq(*pinned, param)),
                });
            }
        }

        for group in &scope.switches {
            let group = *group;
            if let Some(label) = group.label {
                keys.push(KeyEntry {
                    label,
                    line: group.line,
                    inherited: inherited_pinned_switches
                        .iter()
                        .any(|pinned| std::ptr::eq(*pinned, group)),
                });
            }
            if let Some(value_label) = group.value_label {
                keys.push(KeyEntry {
                    label: value_label,
                    line: group.line,
                    inherited: inherited_pinned_switches
                        .iter()
                        .any(|pinned| std::ptr::eq(*pinned, group)),
                });
            }
        }

        for i in 0..keys.len() {
            for j in (i + 1)..keys.len() {
                let a = &keys[i];
                let b = &keys[j];

                if a.inherited && b.inherited {
                    continue;
                }

                if a.label != b.label {
                    continue;
                }

                if a.inherited || b.inherited {
                    let (own, pinned) = if a.inherited { (b, a) } else { (a, b) };
                    errors.push(ScopeError {
                        kind: "Conflicting option",
                        source: source.to_string(),
                        line: own.line,
                        message: format!(
                            "key `{}` in `{path_str}` collides with pinned key `{}` (line {})",
                            own.label, pinned.label, pinned.line
                        ),
                        help: Some(format!(
                            "add `unpin {}` to `{path_str}` before redeclaring it",
                            pinned.label
                        )),
                    });
                } else {
                    errors.push(ScopeError {
                        kind: "Duplicate output variable",
                        source: source.to_string(),
                        line: a.line,
                        message: format!(
                            "output variable `{}` in `{path_str}` is already used on line {}",
                            a.label, b.line
                        ),
                        help: Some("use a unique `=> NAME` for each option".to_string()),
                    });
                }
            }
        }

        for (name, sub) in &self.commands {
            let mut sub_path = path.to_vec();
            sub_path.push(name);
            sub.validate_command(
                source,
                &sub_path,
                &scope.pinned_options,
                &scope.pinned_switches,
                errors,
            );
        }
    }
}

impl<'a> Metablock<'a> {
    pub fn new() -> Self {
        Self {
            desc: None,
            version: None,
            author: None,
            show_defaults: false,
            subcommand_required: false,
            epilog: None,
            spare_args_var: None,
        }
    }

    pub fn parse(&mut self, parser: &'a Parser) -> Result<Option<&'a str>, Box<dyn Error>> {
        let mut name_val: Option<&str> = None;
        let _ = parser.expect('{');

        loop {
            let key = parser.next_token(64)?;
            match parser.take_delim().expect(PARSER_EXPECT) {
                '}' => break,
                ':' => (),
                _ => parser.expect(':')?,
            }

            match key {
                "name" => {
                    name_val = Some(parser.expect_string()?);
                }
                "summary" | "desc" => {
                    self.desc = Some(parser.expect_string()?);
                }
                "version" => {
                    self.version = Some(parser.expect_string()?);
                }
                "author" => {
                    self.author = Some(parser.expect_string()?);
                }
                "show_defaults" => {
                    self.show_defaults = parser.expect_bool()?;
                }
                "subcommand_required" => {
                    self.subcommand_required = parser.expect_bool()?;
                }
                "epilog" | "examples" => {
                    self.epilog = Some(parser.expect_string()?);
                }
                "spare_args_var" => {
                    self.spare_args_var = Some(parser.expect_string()?);
                }
                _ => {
                    return parser.fail_with_help(
                        format!("unknown meta key `{key}`"),
                        "valid keys: name, summary, version, author, show_defaults, subcommand_required, epilog, spare_args_var",
                    );
                }
            }
        }

        Ok(name_val)
    }
}

impl<'a> Parameter<'a> {
    pub fn new(required: bool) -> Self {
        Self {
            required,
            ..Default::default()
        }
    }

    pub fn parse(
        mut self,
        parser: &'a Parser,
        known_types: &HashMap<&'a str, TypeId>,
    ) -> Result<Self, Box<dyn Error>> {
        self.line = parser.line();

        let (short, long) = parser.next_flag_spec(64, false)?;
        self.short = short;
        self.long = long;

        parser.expect(':')?;
        let type_word = parser.next_token(16)?;

        match map_value_type(type_word) {
            Ok(value_type) => self.r#type = Some(value_type),
            Err(_) => {
                let Some(id) = known_types.get(type_word) else {
                    return parser.fail_with_help(
                        format!("unknown type `{type_word}`"),
                        "define it with `def {type_word}: ...` before use",
                    );
                };
                self.r#type = Some(ValueType::Custom(*id));
            }
        }

        if self.required && self.r#type == Some(ValueType::Flag) {
            return parser.fail_with_help(
                "a required flag makes no sense",
                "use `let` for flags; a flag is `false` unless passed",
            );
        }

        if !self.required && self.r#type != Some(ValueType::Flag) {
            self.def = Some(parser.expect_string()?);
        }

        parser.expect('=')?;
        parser.expect('>')?;

        self.label = Some(parser.next_ident(64)?);
        self.desc = Some(parser.expect_string()?);

        Ok(self)
    }
}

impl<'a> ParamShape<'a> {
    pub fn new() -> Self {
        Self {
            fixed: None,
            variaditic: None,
            declared: false,
        }
    }

    pub fn parse(&mut self, parser: &'a Parser) -> Result<(), Box<dyn Error>> {
        self.declared = true;
        let mut fixed_args = Vec::new();

        loop {
            let word = parser.next_token(16)?;
            let delim = parser.take_delim().expect(PARSER_EXPECT);

            if delim == '*' {
                let word = parser.next_token(16)?;
                self.variaditic = Some(word);

                if !fixed_args.is_empty() {
                    self.fixed = Some(fixed_args)
                };

                return Ok(());
            }

            if delim == '!' {
                if !word.is_empty() {
                    fixed_args.push(word);
                }

                self.fixed = Some(fixed_args);
                self.variaditic = None;
                return Ok(());
            }

            parser.expect_whitespace()?;
            fixed_args.push(word);
        }
    }
}

impl<'a> SwitchGroup<'a> {
    pub fn new(required: bool) -> Self {
        Self {
            name: None,
            required,
            args: Vec::new(),
            label: None,
            value_label: None,
            def: None,
            pinned: false,
            line: 0,
        }
    }

    fn parse(
        mut self,
        parser: &'a Parser<'_>,
        known_types: &HashMap<&'a str, TypeId>,
    ) -> Result<Self, Box<dyn Error>> {
        self.line = parser.line();

        self.name = Some(parser.expect_string()?);
        if !self.required {
            let next = parser.peek_char()?;
            if next == '\'' || next == '"' {
                self.def = Some(parser.expect_string()?);
            }
        }
        parser.expect('=')?;
        parser.expect('>')?;
        self.label = Some(parser.next_ident(64)?);

        if parser.peek_char()? != '{' {
            self.value_label = Some(parser.next_ident(64)?);
        }

        parser.expect('{')?;

        loop {
            if parser.peek_char()? == '}' {
                parser.get_char()?;
                break;
            }

            let (short, long) = parser.next_flag_spec(64, true)?;

            let mut arg = SwitchArg {
                short,
                long,
                value: None,
                r#type: None,
                def: None,
                desc: None,
            };

            parser.expect(':')?;

            let next = parser.peek_char()?;
            if next == '\'' || next == '"' {
                // `flag: "value" "desc"` (no value argument).
                arg.value = Some(parser.expect_string()?);
                arg.desc = Some(parser.expect_string()?);
            } else {
                // `flag :type ["default"] "desc"`.
                let type_word = parser.next_token(16)?;
                arg.r#type = Some(match map_value_type(type_word) {
                    Ok(value_type) => value_type,
                    Err(_) => {
                        let Some(id) = known_types.get(type_word) else {
                            return parser.fail_with_help(
                                format!("unknown type `{type_word}`"),
                                "define it with `def {type_word}: ...` before use",
                            );
                        };
                        ValueType::Custom(*id)
                    }
                });

                if self.required {
                    arg.desc = Some(parser.expect_string()?);
                } else {
                    let first = parser.expect_string()?;
                    let next = parser.peek_char()?;
                    if next == '\'' || next == '"' {
                        arg.def = Some(first);
                        arg.desc = Some(parser.expect_string()?);
                    } else {
                        arg.desc = Some(first);
                    }
                }
            }

            self.args.push(arg);
        }

        Ok(self)
    }
}

pub fn parse_type<'a>(parser: &'a Parser) -> Result<(&'a str, TypeDef<'a>), Box<dyn Error>> {
    parser.expect_whitespace()?;

    let name = parser.next_token(64)?;
    parser.expect(':')?;

    parser.expect_whitespace()?;
    let word = parser.next_token(32)?;

    let ty = match word {
        "range" => {
            parser.expect_whitespace()?;

            let min = parser.next_token(32)?;

            parser.expect('.')?;
            parser.expect('.')?;

            let max = parser.next_token(32)?;

            TypeDef {
                name,
                kind: TypeKind::Range,
                args: vec![min, max],
                descs: Vec::new(),
            }
        }

        "enum" => {
            parser.expect_whitespace()?;
            parser.expect('[')?;

            let mut values = Vec::new();
            let mut descs = Vec::new();

            loop {
                parser.expect_whitespace()?;

                values.push(parser.expect_string()?);

                // An optional second string is the value description:
                // `enum ["jpeg" "JPEG image", "png" "PNG image"]`.
                let next = parser.peek_char()?;
                if next == '\'' || next == '"' {
                    descs.push(Some(parser.expect_string()?));
                } else {
                    descs.push(None);
                }

                let char = parser.get_char()?;

                match char {
                    ',' => (),
                    ']' => break,
                    ' ' => parser.expect(',')?,
                    _ => {
                        return parser.fail_with_help(
                            format!("expected `,` or `]`, found `{char}`"),
                            "separate enum values with commas",
                        );
                    }
                }
            }

            TypeDef {
                name,
                kind: TypeKind::Enum,
                args: values,
                descs,
            }
        }

        _ => {
            let regex = parser.expect_string()?;

            parser.expect_whitespace()?;
            parser.expect('-')?;
            parser.expect('>')?;
            parser.expect_whitespace()?;

            let transform = parser.expect_string()?;

            TypeDef {
                name,
                kind: TypeKind::Regex,
                args: vec![regex, transform],
                descs: Vec::new(),
            }
        }
    };

    Ok((name, ty))
}

fn map_value_type(raw: &str) -> Result<ValueType, String> {
    match raw {
        "str" => Ok(ValueType::Str),
        "int" => Ok(ValueType::Int),
        "num" => Ok(ValueType::Num),
        "pid" => Ok(ValueType::Pid),
        "flag" => Ok(ValueType::Flag),
        _ => Err(format!("Unknown type: {raw}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Parser;
    use crate::types::StringPool;
    use std::io::{BufReader, Cursor, Read};

    fn with_parsed<R>(spec: &str, f: impl FnOnce(&Command<'_>) -> R) -> R {
        with_parsed_capacity(spec, 8 * 1024, f)
    }

    fn with_parsed_capacity<R>(
        spec: &str,
        capacity: usize,
        f: impl FnOnce(&Command<'_>) -> R,
    ) -> R {
        let pool = StringPool::new(1024);
        let reader = BufReader::with_capacity(
            capacity,
            Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>,
        );
        let parser = Parser::new(reader, &pool).unwrap();
        let command = Command::new(None).parse(&parser).unwrap();
        f(&command)
    }

    #[test]
    fn ignores_line_comments() {
        let spec = r#"
            # leading comment
            {
                # inside the root block
                meta {
                    name: "forge" # trailing comment
                    summary: 'Build and deploy' # another
                }
                # a comment between declarations
                command "build" { # after the brace
                    meta { summary: 'Compile' }
                    let v/verbose :flag => ENABLE_VERBOSE "Verbose" # end of line
                }
                let q/quiet :flag => ENABLE_QUIET "Quiet"
            }
            # trailing comment
        "#;

        with_parsed(spec, |command| {
            assert_eq!(command.name, "forge");
            let build = command.commands.get("build").unwrap();
            assert!(build.options.contains_key("ENABLE_VERBOSE"));
            assert!(command.options.contains_key("ENABLE_QUIET"));
        });
    }

    #[test]
    fn keeps_hash_inside_strings() {
        let spec = r#"{
            meta { name: "forge" }
            let t/tag :str "" => TAG "Use #hashtags" # real comment
        }"#;

        with_parsed(spec, |command| {
            let param = command.options.get("TAG").unwrap();
            assert_eq!(param.desc, Some("Use #hashtags"));
        });
    }

    #[test]
    fn token_spanning_buffer_boundary() {
        let spec = "{ meta { show_defaults: true } }";

        with_parsed_capacity(spec, 4, |command| {
            let meta = command.meta.as_ref().unwrap();
            assert!(meta.show_defaults);
        });
    }

    #[test]
    fn ignores_long_comments_spanning_buffers() {
        let mut spec = String::from("{\n  meta { name: \"forge\" }\n  # ");
        spec.push_str(&"x".repeat(20_000));
        spec.push_str("\n  let v/verbose :flag => ENABLE_VERBOSE \"Verbose\"\n}\n");

        with_parsed(&spec, |command| {
            assert!(command.options.contains_key("ENABLE_VERBOSE"));
        });
    }

    #[test]
    fn unpin_then_redeclare_is_allowed() {
        let spec = r#"{
            meta { name: "demo" }
            pin let f/force :flag => FORCE "Force"
            command "build" {
                unpin FORCE
                let f/force :flag => FORCE "Mine"
            }
        }"#;

        with_parsed(spec, |command| {
            assert!(command.validate("test").is_ok());
        });
    }

    #[test]
    fn switch_arg_collides_with_pinned_option() {
        let spec = r#"{
            meta { name: "demo" }
            pin let r/root-opt :pid "" => ROOT_OPT "Root option"
            command "users" {
                set switch "mode" => USER_MODE {
                    r/remove: "remove" "Remove from DB"
                }
            }
        }"#;

        with_parsed(spec, |command| {
            let errors = command.validate("test").unwrap_err();

            assert_eq!(errors.len(), 1);
            assert!(errors[0].message.contains("short `-r`"));
            assert!(
                errors[0]
                    .message
                    .contains("collides with pinned `--root-opt`")
            );
        });
    }

    #[test]
    fn rejects_value_taking_switch_with_one_output() {
        let spec = r#"{
            meta { name: "demo" }
            def duration: enum ["1d"]
            set switch "mode" => MODE_VALUE {
                a/add :duration "Add"
                r/remove :duration "Remove"
            }
        }"#;

        with_parsed(spec, |command| {
            let errors = command.validate("test").unwrap_err();

            assert_eq!(errors.len(), 1);
            assert!(errors[0].message.contains("value-taking arguments"));
        });
    }

    #[test]
    fn rejects_required_flag() {
        let spec = r#"{
            meta { name: "demo" }
            set f/force :flag => FORCE "Force"
        }"#;

        let pool = StringPool::new(1024);
        let reader =
            BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();
        let error = Command::new(None).parse(&parser).unwrap_err();

        assert!(error.to_string().contains("a required flag makes no sense"));
    }

    fn nested_spec(depth: usize) -> String {
        let mut spec = String::from("{\n  meta { name: \"demo\" }\n");
        for i in 0..depth {
            spec.push_str(&format!("  command \"c{i}\" {{\n"));
        }
        for _ in 0..depth {
            spec.push_str("  }\n");
        }
        spec.push_str("}\n");
        spec
    }

    #[test]
    fn allows_39_nested_commands() {
        let spec = nested_spec(39);
        let pool = StringPool::new(1024);
        let reader = BufReader::new(Box::new(Cursor::new(spec.into_bytes())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();

        assert!(Command::new(None).parse(&parser).is_ok());
    }

    #[test]
    fn rejects_40_nested_commands_with_miku() {
        let spec = nested_spec(40);
        let pool = StringPool::new(1024);
        let reader = BufReader::new(Box::new(Cursor::new(spec.into_bytes())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();
        let error = Command::new(None).parse(&parser).unwrap_err();
        let message = error.to_string();

        assert!(message.contains("セカイ"));
        assert!(message.contains("memories"));
        assert!(message.contains("39"));
        assert!(message.contains("{bi}memories{rbi}"));

        let colored =
            crate::report::render_schema_error(&*error, &crate::help::Palette::ANSI).unwrap();
        assert!(colored.contains("\x1b[1;3mmemories\x1b[22;23m"));

        let plain =
            crate::report::render_schema_error(&*error, &crate::help::Palette::PLAIN).unwrap();
        assert!(!plain.contains('\x1b'));
        assert!(plain.contains("memories"));
    }

    #[test]
    fn rejects_utf8_label_with_full_char() {
        let spec = r#"{
            meta { name: "demo" }
            let a :str "x" => é "d"
        }"#;

        let pool = StringPool::new(1024);
        let reader =
            BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();
        let error = Command::new(None).parse(&parser).unwrap_err();
        let message = error.to_string();

        assert!(message.contains("invalid variable name `é`"));
        assert!(!message.contains('Ã'));
    }

    #[test]
    fn supports_utf8_flag_name() {
        let spec = r#"{
            meta { name: "demo" }
            let aé :str "x" => A "d"
        }"#;

        with_parsed(spec, |command| {
            let param = command.options.get("A").unwrap();
            assert_eq!(param.long, Some("aé"));
            assert_eq!(param.short, None);
        });
    }

    #[test]
    fn supports_utf8_short_flags() {
        with_parsed(
            r#"{
                meta { name: "demo" }
                let é :str "x" => A "d"
            }"#,
            |command| {
                let a = command.options.get("A").unwrap();
                assert_eq!(a.short, Some('é'));
                assert_eq!(a.long, None);
            },
        );

        with_parsed(
            r#"{
                meta { name: "demo" }
                let é/ü :str "x" => A "d"
            }"#,
            |command| {
                let a = command.options.get("A").unwrap();
                assert_eq!(a.short, Some('é'));
                assert_eq!(a.long, Some("ü"));
            },
        );
    }

    #[test]
    fn rejects_invalid_flag_names() {
        for name in ["a$", "a!", "a$b", "a@b", "a.b", "a/b$"] {
            let spec =
                format!("{{\n meta {{ name: \"demo\" }}\n let {name} :str \"x\" => A \"d\"\n}}\n");
            let pool = StringPool::new(1024);
            let reader = BufReader::new(Box::new(Cursor::new(spec.into_bytes())) as Box<dyn Read>);
            let parser = Parser::new(reader, &pool).unwrap();
            let error = Command::new(None).parse(&parser).unwrap_err();
            let message = error.to_string();

            assert!(
                message.contains(&format!("invalid flag name `{name}`")),
                "{message}"
            );
        }
    }

    #[test]
    fn unterminated_string_has_location_and_help() {
        let spec = "{\n meta { name: \"x\n}\n";
        let pool = StringPool::new(1024);
        let reader =
            BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();
        let error = Command::new(None).parse(&parser).unwrap_err();
        let message = error.to_string();

        assert!(message.contains("error: "));
        assert!(message.contains("unterminated string"));
        assert!(message.contains("help: "));
    }

    #[test]
    fn reports_offending_char_for_missing_block() {
        let spec = "é{ }\n";
        let pool = StringPool::new(1024);
        let reader =
            BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();
        let error = Command::new(None).parse(&parser).unwrap_err();
        let message = error.to_string();

        assert!(message.contains("expected '{', found 'é'"));
    }

    #[test]
    fn reports_full_invalid_ident() {
        for (name, spec) in [
            (
                "A-B",
                r#"{
                    meta { name: "demo" }
                    let a :str "x" => A-B "d"
                }"#,
            ),
            (
                "A.B",
                r#"{
                    meta { name: "demo" }
                    let a :str "x" => A.B "d"
                }"#,
            ),
        ] {
            let pool = StringPool::new(1024);
            let reader =
                BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
            let parser = Parser::new(reader, &pool).unwrap();
            let error = Command::new(None).parse(&parser).unwrap_err();
            let message = error.to_string();

            assert!(
                message.contains(&format!("invalid variable name `{name}`")),
                "{message}"
            );
        }
    }

    #[test]
    fn comment_terminates_token_without_whitespace() {
        let spec = r#"{
            meta { name: "forge" }
            let v/verbose :flag => ENABLE_VERBOSE#comment
                "Verbose"
        }"#;

        with_parsed(spec, |command| {
            let param = command.options.get("ENABLE_VERBOSE").unwrap();
            assert_eq!(param.desc, Some("Verbose"));
        });
    }
}

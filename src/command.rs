use crate::parser::{PARSER_EXPECT, Parser};
use std::collections::HashMap;
use std::error::Error;

#[derive(Debug)]
pub struct Command<'a> {
    pub name: &'a str,
    pub meta: Option<Metablock<'a>>,
    pub shape: ParamShape,
    pub commands: HashMap<&'a str, Command<'a>>,
    pub options: HashMap<&'a str, Parameter<'a>>,
    pub switch: HashMap<&'a str, SwitchGroup<'a>>,
    pub types: HashMap<&'a str, TypeDef<'a>>,
}

#[derive(Debug)]
pub struct Metablock<'a> {
    /// Short human-readable description of the command/section.
    pub desc: Option<&'a str>,
    /// Program or command version (useful for `--version` or completions).
    pub version: Option<&'a str>,
    /// Author or maintainer info (for help/footer output).
    pub author: Option<&'a str>,
    /// Whether help generation is enabled for this block.
    pub help_enabled: bool,
    /// Show default values in help message, and completions
    pub show_defaults: bool,
    /// Whether completions are enabled for this command/subtree.
    pub completion_enabled: bool,
    /// Whether this command requires a subcommand to be valid.
    pub subcommand_required: bool,
    /// Optional footer shown after the options (examples, notes, ...).
    pub epilog: Option<&'a str>,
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
}

#[derive(Debug)]
pub struct SwitchGroup<'a> {
    pub name: Option<&'a str>,
    pub label: Option<&'a str>,
    pub required: bool,
    pub def: Option<&'a str>,
    pub args: Vec<SwitchArg<'a>>,
}

#[derive(Debug)]
pub struct SwitchArg<'a> {
    pub short: Option<char>,
    pub long: Option<&'a str>,
    pub value: Option<&'a str>,
    pub desc: Option<&'a str>,
}

#[derive(Debug)]
pub struct ParamShape {
    pub fixed: Option<Vec<ValueType>>,
    pub variaditic: ValueType,
    /// Whether a `shape:` declaration was actually present.
    pub declared: bool,
}

#[derive(Debug, PartialEq)]
pub enum ValueType {
    Str,
    Int,
    Path,
    Pid,
    Flag,
}

impl ValueType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ValueType::Str => "str",
            ValueType::Int => "int",
            ValueType::Path => "path",
            ValueType::Pid => "pid",
            ValueType::Flag => "flag",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum TypeDef<'a> {
    Enum(Vec<&'a str>),
    Regex { regex: &'a str, transform: &'a str },
    Range { min: i64, max: i64 },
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
        }
    }

    pub fn parse(mut self, parser: &'a Parser) -> Result<Self, Box<dyn Error>> {
        let _ = parser.expect('{');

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
                    let sub = Command::new(Some(name)).parse(parser)?;
                    if self.commands.contains_key(name) {
                        return Err(format!("Duplicated command: {name}").into());
                    }
                    self.commands.insert(name, sub);
                }
                "shape" => {
                    parser.expect(':')?;
                    self.shape.parse(parser)?;
                }
                "meta" => {
                    if self.meta.is_some() {
                        return Err("Duplicated meta block".into());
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

                    if self.types.contains_key(name) {
                        return Err(format!("Duplicated type: {}", name).into());
                    }

                    self.types.insert(name, ntype);
                }
                "let" | "set" => {
                    let is_req = word.starts_with("s");
                    let kind = parser.stage_token(64)?;

                    if kind == "switch" {
                        parser.stage_clear();
                        parser.expect_whitespace()?;

                        let switch = SwitchGroup::new(is_req).parse(parser)?;
                        let label = switch.label.unwrap();

                        if self.switch.contains_key(label) {
                            return Err(format!("Duplicated parameter: {label}").into());
                        }
                        self.switch.insert(label, switch);
                        continue;
                    }

                    let param = Parameter::new(is_req).parse(parser)?;
                    let label = param.label.unwrap();

                    if self.options.contains_key(label) {
                        return Err(format!("Duplicated parameter: {label}").into());
                    }

                    self.options.insert(label, param);
                }
                _ => {
                    return Err(format!("Unknown keyword: {}", word).into());
                }
            }
        }
        Ok(self)
    }
}

impl<'a> Metablock<'a> {
    pub fn new() -> Self {
        Self {
            desc: None,
            version: None,
            author: None,
            help_enabled: true,
            show_defaults: false,
            completion_enabled: true,
            subcommand_required: false,
            epilog: None,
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
                "help_enabled" => {
                    self.help_enabled = parser.expect_bool()?;
                }
                "show_defaults" => {
                    self.show_defaults = parser.expect_bool()?;
                }
                "completion_enabled" => {
                    self.completion_enabled = parser.expect_bool()?;
                }
                "subcommand_required" => {
                    self.subcommand_required = parser.expect_bool()?;
                }
                "epilog" | "examples" => {
                    self.epilog = Some(parser.expect_string()?);
                }
                _ => {
                    return Err(format!("Unknown meta key: {}", key).into());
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

    pub fn parse(mut self, parser: &'a Parser) -> Result<Self, Box<dyn Error>> {
        let flag = parser.next_token(64)?;
        let delim = parser.take_delim().expect(PARSER_EXPECT);

        self.long = if delim == '/' {
            if flag.len() > 1 {
                return Err("Short flag cannot be longer than a single character".into());
            }
            self.short = flag.chars().next();

            Some(parser.next_token(64)?)
        } else {
            Some(flag)
        };

        parser.expect(':')?;
        let type_word = parser.next_token(16)?;
        self.r#type = Some(map_value_type(type_word)?);

        if !self.required && self.r#type != Some(ValueType::Flag) {
            self.def = Some(parser.expect_string()?);
        }

        parser.expect('=')?;
        parser.expect('>')?;

        self.label = Some(parser.next_token(64)?);
        self.desc = Some(parser.expect_string()?);

        Ok(self)
    }
}

impl ParamShape {
    pub fn new() -> Self {
        Self {
            fixed: None,
            variaditic: ValueType::Str,
            declared: false,
        }
    }

    pub fn parse(&mut self, parser: &Parser) -> Result<(), Box<dyn Error>> {
        self.declared = true;
        let mut fixed_args = Vec::new();

        loop {
            let word = parser.next_token(16)?;
            let delim = parser.take_delim().expect(PARSER_EXPECT);

            if delim == '*' {
                let word = parser.next_token(16)?;
                let kind = map_value_type(word)?;
                self.variaditic = kind;

                if !fixed_args.is_empty() {
                    self.fixed = Some(fixed_args)
                };

                return Ok(());
            }

            parser.expect_whitespace()?;
            fixed_args.push(map_value_type(word)?);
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
            def: None,
        }
    }

    fn parse(mut self, parser: &'a Parser<'_>) -> Result<Self, Box<dyn Error>> {
        self.name = Some(parser.expect_string()?);
        if !self.required {
            self.def = Some(parser.expect_string()?);
        }
        parser.expect('=')?;
        parser.expect('>')?;
        self.label = Some(parser.next_token(64)?);

        parser.expect('{')?;

        loop {
            let flag = parser.next_token(64)?;
            let d = parser.take_delim().expect(PARSER_EXPECT);

            if '}' == d {
                break;
            }

            let mut arg = SwitchArg {
                short: None,
                long: None,
                value: None,
                desc: None,
            };

            arg.long = if d == '/' {
                if flag.len() > 1 {
                    return Err("Short flag cannot be longer than a single character".into());
                }
                arg.short = flag.chars().next();

                Some(parser.next_token(64)?)
            } else {
                Some(flag)
            };

            parser.expect(':')?;

            arg.value = Some(parser.expect_string()?);
            arg.desc = Some(parser.expect_string()?);

            self.args.push(arg);
        }

        Ok(self)
    }
}

pub fn parse_type<'a>(parser: &'a Parser) -> Result<(&'a str, TypeDef<'a>), Box<dyn Error>> {
    parser.expect_whitespace()?;

    let name = parser.next_token(64)?;
    let delim = parser.take_delim().expect(PARSER_EXPECT);

    let ty = match delim {
        ':' => {
            parser.expect_whitespace()?;

            let word = parser.next_token(32)?;

            match word {
                "range" => {
                    parser.expect_whitespace()?;

                    let min = parser.next_token(32)?.parse::<i64>()?;

                    parser.expect('.')?;
                    parser.expect('.')?;

                    let max = parser.next_token(32)?.parse::<i64>()?;

                    TypeDef::Range { min, max }
                }

                _ => {
                    let regex = parser.expect_string()?;

                    parser.expect_whitespace()?;
                    parser.expect('-')?;
                    parser.expect('>')?;
                    parser.expect_whitespace()?;

                    let transform = parser.expect_string()?;

                    TypeDef::Regex { regex, transform }
                }
            }
        }

        '=' | ' ' => {
            if delim == ' ' {
                parser.expect('=')?;
            }
            parser.expect_whitespace()?;
            parser.expect('[')?;

            let mut values = Vec::new();

            loop {
                parser.expect_whitespace()?;

                values.push(parser.expect_string()?);
                let char = parser.get_char()?;

                match char {
                    ',' => (),
                    ']' => break,
                    ' ' => parser.expect(',')?,
                    _ => {
                        return Err(format!("Expected ',' or ']', found '{}'", delim).into());
                    }
                }
            }

            TypeDef::Enum(values)
        }

        _ => {
            return Err(format!("Expected '=' or ':', found '{}'", delim).into());
        }
    };

    Ok((name, ty))
}

fn map_value_type(raw: &str) -> Result<ValueType, Box<dyn Error>> {
    match raw {
        "str" => Ok(ValueType::Str),
        "int" => Ok(ValueType::Int),
        "path" => Ok(ValueType::Path),
        "pid" => Ok(ValueType::Pid),
        "flag" => Ok(ValueType::Flag),
        _ => Err(format!("Unknown type: {raw}",).into()),
    }
}

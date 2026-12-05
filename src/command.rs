use crate::parser::{PARSER_EXPECT, Parser};
use std::collections::HashMap;
use std::error::Error;

#[derive(Debug)]
pub struct Command<'a> {
    pub name: &'a str,
    pub meta: Option<Metablock<'a>>,
    pub shape: ParamShape<'a>,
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
    /// Name of a custom `def` type, when `:typename` is not a built-in.
    pub type_ref: Option<&'a str>,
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
pub struct ParamShape<'a> {
    pub fixed: Option<Vec<&'a str>>,
    pub variaditic: &'a str,
    /// Whether a `shape:` declaration was actually present.
    pub declared: bool,
}

#[derive(Debug, PartialEq, Clone, Copy)]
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
pub struct TypeDef<'a> {
    pub kind: &'a str,
    pub args: Vec<&'a str>,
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
                        return parser.fail(format!("Duplicated command: {name}"));
                    }
                    self.commands.insert(name, sub);
                }
                "shape" => {
                    parser.expect(':')?;
                    self.shape.parse(parser)?;
                }
                "meta" => {
                    if self.meta.is_some() {
                        return parser.fail("Duplicated meta block");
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
                        return parser.fail(format!("Duplicated type: {}", name));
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
                            return parser.fail(format!("Duplicated parameter: {label}"));
                        }
                        self.switch.insert(label, switch);
                        continue;
                    }

                    let param = Parameter::new(is_req).parse(parser)?;
                    let label = param.label.unwrap();

                    if self.options.contains_key(label) {
                        return parser.fail(format!("Duplicated parameter: {label}"));
                    }

                    self.options.insert(label, param);
                }
                _ => {
                    return parser.fail(format!("Unknown keyword: {}", word));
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
                "help_enabled" => {
                    self.help_enabled = parser.expect_bool()?;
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
                    return parser.fail(format!("Unknown meta key: {}", key));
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
        let flag = parser.next_token_with(64, true)?;
        let delim = parser.take_delim().expect(PARSER_EXPECT);

        self.long = if delim == '/' {
            if flag.len() > 1 {
                return parser.fail("Short flag cannot be longer than a single character");
            }
            self.short = flag.chars().next();

            Some(parser.next_token_with(64, true)?)
        } else if flag.len() == 1 {
            self.short = flag.chars().next();
            None
        } else {
            Some(flag)
        };

        parser.expect(':')?;
        let type_word = parser.next_token(16)?;

        match map_value_type(type_word) {
            Ok(value_type) => self.r#type = Some(value_type),
            Err(_) => {
                self.type_ref = Some(type_word);
                self.r#type = Some(ValueType::Str);
            }
        }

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

impl<'a> ParamShape<'a> {
    pub fn new() -> Self {
        Self {
            fixed: None,
            variaditic: "str",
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
                self.variaditic = word;

                if !fixed_args.is_empty() {
                    self.fixed = Some(fixed_args)
                };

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
            let flag = parser.next_token_with(64, true)?;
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
                    return parser.fail("Short flag cannot be longer than a single character");
                }
                arg.short = flag.chars().next();

                Some(parser.next_token_with(64, true)?)
            } else if flag.len() == 1 {
                arg.short = flag.chars().next();
                None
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

                    let min = parser.next_token(32)?;

                    parser.expect('.')?;
                    parser.expect('.')?;

                    let max = parser.next_token(32)?;

                    TypeDef {
                        kind: "range",
                        args: vec![min, max],
                    }
                }

                "files" | "folder" => {
                    parser.expect_whitespace()?;
                    let must_exist = parser.next_token(16)?;

                    TypeDef {
                        kind: word,
                        args: vec![must_exist],
                    }
                }

                "git" | "path" => {
                    parser.expect_whitespace()?;
                    let sub = parser.next_token(32)?;

                    TypeDef {
                        kind: word,
                        args: vec![sub],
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
                        kind: "regex",
                        args: vec![regex, transform],
                    }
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
                        return parser.fail(format!("Expected ',' or ']', found '{}'", delim));
                    }
                }
            }

            TypeDef {
                kind: "enum",
                args: values,
            }
        }

        _ => {
            return parser.fail(format!("Expected '=' or ':', found '{}'", delim));
        }
    };

    Ok((name, ty))
}

fn map_value_type(raw: &str) -> Result<ValueType, String> {
    match raw {
        "str" => Ok(ValueType::Str),
        "int" => Ok(ValueType::Int),
        "path" => Ok(ValueType::Path),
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
        let spec = "{ meta { help_enabled: false } }";

        with_parsed_capacity(spec, 4, |command| {
            let meta = command.meta.as_ref().unwrap();
            assert!(!meta.help_enabled);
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

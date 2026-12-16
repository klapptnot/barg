//! Help and error rendering, matching the appearance of `barg.sh`.
//!
//! Rendering operates on [`HelpSpec`], not on the `Command` AST, so the
//! renderer only needs the flat metadata.
//!
//! The layout mirrors `barg::gen_help_message` and `barg::exit_msg`:
//!
//! ```text
//! forge: Build and deploy project artifacts
//!
//! Usage:
//!  forge COMMAND [OPTIONS] ...
//!
//! Available subcommands:
//!   build            Compile project targets
//!
//! Options:
//!   -v, --verbose                 flag Enable verbose logging
//!   -h, --help                    flag Show this help message and exit
//! ```

use std::borrow::Cow;
use std::error::Error;
use std::fmt;

use crate::help_spec::{
    HelpSpec, OptionSpec, ShapeSpec, SwitchArgSpec, SwitchSpec, ValueCompletion,
};

/// ANSI palette used by `barg.sh`.
///
/// The `BARG_COLOR_PALETTE` environment variable overrides the six theme
/// colors with a colon-separated list of SGR codes:
/// `acc:cmd:req:err:str:any` (for example `38;5;50:38;5;230:38;5;203:38;5;9:38;5;2:38;5;3`).
#[derive(Debug, Clone)]
pub struct Palette {
    pub acc: Cow<'static, str>,
    pub cmd: Cow<'static, str>,
    pub req: Cow<'static, str>,
    pub err: Cow<'static, str>,
    pub str_: Cow<'static, str>,
    pub any: Cow<'static, str>,
    pub reset: Cow<'static, str>,
    pub bold: Cow<'static, str>,
    pub bold_italic: Cow<'static, str>,
    pub reset_bold_italic: Cow<'static, str>,
}

impl Palette {
    pub const ANSI: Self = Self {
        acc: Cow::Borrowed("\x1b[38;5;217m"),
        cmd: Cow::Borrowed("\x1b[38;5;230m"),
        req: Cow::Borrowed("\x1b[38;5;204m"),
        err: Cow::Borrowed("\x1b[38;5;197m"),
        str_: Cow::Borrowed("\x1b[38;5;2m"),
        any: Cow::Borrowed("\x1b[38;5;3m"),
        reset: Cow::Borrowed("\x1b[0m"),
        bold: Cow::Borrowed("\x1b[1m"),
        bold_italic: Cow::Borrowed("\x1b[1;3m"),
        reset_bold_italic: Cow::Borrowed("\x1b[22;23m"),
    };

    pub const PLAIN: Self = Self {
        acc: Cow::Borrowed(""),
        cmd: Cow::Borrowed(""),
        req: Cow::Borrowed(""),
        err: Cow::Borrowed(""),
        str_: Cow::Borrowed(""),
        any: Cow::Borrowed(""),
        reset: Cow::Borrowed(""),
        bold: Cow::Borrowed(""),
        bold_italic: Cow::Borrowed(""),
        reset_bold_italic: Cow::Borrowed(""),
    };

    /// Resolve the palette, honoring `BARG_COLOR_PALETTE` when colors are on.
    pub fn from_env(color: bool) -> Self {
        if !color {
            return Self::PLAIN;
        }

        match std::env::var("BARG_COLOR_PALETTE") {
            Ok(spec) if !spec.is_empty() => Self::from_spec(&spec),
            _ => Self::ANSI,
        }
    }

    /// Build a palette from a colon-separated list of SGR codes.
    ///
    /// Missing or empty entries fall back to the reset code, matching
    /// `barg.sh`'s `${palette[i]:-0}` behavior.
    pub fn from_spec(spec: &str) -> Self {
        let mut palette = Self::ANSI;
        let codes: Vec<&str> = spec.split(':').collect();

        let code = |index: usize| -> Cow<'static, str> {
            match codes.get(index) {
                Some(value) if !value.is_empty() => Cow::Owned(format!("\x1b[{value}m")),
                _ => Cow::Borrowed("\x1b[0m"),
            }
        };

        palette.acc = code(0);
        palette.cmd = code(1);
        palette.req = code(2);
        palette.err = code(3);
        palette.str_ = code(4);
        palette.any = code(5);

        palette
    }
}

#[derive(Debug, Clone)]
pub struct HelpConfig {
    /// Program name shown in the header and usage line (argv[0] equivalent).
    pub program: String,
    /// Emit ANSI colors.
    pub color: bool,
}

impl HelpConfig {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            color: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpError {
    UnknownCommand(String),
}

impl fmt::Display for HelpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HelpError::UnknownCommand(name) => write!(f, "unknown command: {name}"),
        }
    }
}

impl Error for HelpError {}

enum Entry<'a> {
    Option(&'a OptionSpec),
    Switch(&'a SwitchSpec),
}

impl Entry<'_> {
    fn sort_key(&self) -> String {
        match self {
            Entry::Option(option) => option
                .long
                .clone()
                .or_else(|| option.short.map(|c| c.to_string()))
                .unwrap_or_default(),
            Entry::Switch(switch) => switch
                .name
                .clone()
                .or_else(|| switch.label.clone())
                .unwrap_or_default(),
        }
    }
}

/// Render the help message for `root`, optionally descending into `path`
/// (a chain of subcommand names).
pub fn render_help(
    root: &HelpSpec,
    path: &[&str],
    config: &HelpConfig,
) -> Result<String, HelpError> {
    let mut spec = root;
    for segment in path {
        spec = spec
            .subcommands
            .iter()
            .find(|subcommand| subcommand.name == *segment)
            .map(|subcommand| &subcommand.help)
            .ok_or_else(|| HelpError::UnknownCommand((*segment).to_string()))?;
    }

    let palette = Palette::from_env(config.color);
    let mut out = String::new();

    let show_defaults = spec.show_defaults || root.show_defaults;

    // Options.
    let mut entries: Vec<Entry<'_>> = Vec::new();
    entries.extend(spec.options.iter().map(Entry::Option));
    entries.extend(spec.switches.iter().map(Entry::Switch));

    entries.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    let has_options = !entries.is_empty() || spec.help.is_some();

    // The flag column grows to fit the longest flag, capped at 26 chars.
    // Flags longer than that wrap their description onto the next line.
    let mut max_optstr = 0;
    for entry in &entries {
        match entry {
            Entry::Option(option) => {
                max_optstr = max_optstr.max(
                    option_string(option.short, option.long.as_deref())
                        .chars()
                        .count(),
                );
            }
            Entry::Switch(switch) => {
                for arg in &switch.args {
                    max_optstr = max_optstr.max(
                        option_string(arg.short, arg.long.as_deref())
                            .chars()
                            .count(),
                    );
                }
            }
        }
    }
    if let Some(help) = &spec.help {
        max_optstr = max_optstr.max(
            option_string(help.short, help.long.as_deref())
                .chars()
                .count(),
        );
    }
    let width = max_optstr.clamp(24, 26);

    // Header.
    if path.is_empty() {
        if let Some(summary) = &spec.summary {
            out.push_str(&format!(
                "{}{}{}{}: {}\n\n",
                palette.bold, palette.acc, config.program, palette.reset, summary
            ));
        }
    } else {
        let subcommand = path.join(" ");
        match &spec.summary {
            Some(summary) => out.push_str(&format!(
                "{}{}{}{} {}: {}\n\n",
                palette.bold, palette.acc, config.program, palette.reset, subcommand, summary
            )),
            None => out.push_str(&format!(
                "{}{}{}{} {}\n\n",
                palette.bold, palette.acc, config.program, palette.reset, subcommand
            )),
        }
    }

    // Usage.
    let subcommand_str = if root.subcommands.is_empty() {
        String::new()
    } else if !path.is_empty() {
        format!(" {}", path.join(" "))
    } else if root.subcommand_required {
        " COMMAND".to_string()
    } else {
        " [COMMAND]".to_string()
    };

    let options_str = if has_options { " [OPTIONS]" } else { "" };
    let spare = render_shape(&spec.shape);

    out.push_str(&format!(
        "{}Usage{}:\n {}{}{}{}{}{}\n\n",
        palette.acc,
        palette.reset,
        palette.cmd,
        config.program.to_lowercase(),
        palette.reset,
        subcommand_str,
        options_str,
        spare
    ));

    // Subcommands.
    if path.is_empty() && !spec.subcommands.is_empty() {
        out.push_str(&format!(
            "{}Available subcommands{}:\n",
            palette.acc, palette.reset
        ));

        for subcommand in &spec.subcommands {
            let desc = subcommand.help.summary.as_deref().unwrap_or("");
            out.push_str(&format!("  {:<16} {}\n", subcommand.name, desc));
        }

        out.push('\n');
    }

    if has_options {
        out.push_str(&format!("{}Options{}:\n", palette.acc, palette.reset));

        for entry in entries {
            match entry {
                Entry::Option(option) => {
                    render_option(&mut out, option, &palette, show_defaults, width)
                }
                Entry::Switch(switch) => {
                    for arg in &switch.args {
                        render_switch_arg(&mut out, switch, arg, &palette, width);
                    }
                }
            }
        }

        // The help flag is only advertised when the scope binds one.
        if let Some(help) = &spec.help {
            let option = OptionSpec {
                short: help.short,
                long: help.long.clone(),
                type_name: "flag".to_string(),
                required: false,
                default: None,
                desc: Some(help.text.clone()),
                value_completion: ValueCompletion::None,
            };

            render_option(&mut out, &option, &palette, false, width);
        }
    }

    // Footer.
    if let Some(epilog) = &spec.epilog {
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(&colorize(epilog, &palette));
        out.push('\n');
    }

    Ok(out)
}

/// Build the usage line for `spec`, prefixed with `command_path`.
///
/// This is shared by help and runtime errors so both use the same shape.
pub fn usage_line(spec: &HelpSpec, program: &str, path: &[&str]) -> String {
    let mut usage = format!("{{cmd}}{}{{r}}", escape_braces(program));

    if !path.is_empty() {
        usage.push(' ');
        usage.push_str(&escape_braces(&path.join(" ")));
    }

    if !spec.subcommands.is_empty() {
        if spec.subcommand_required {
            usage.push_str(" COMMAND");
        } else {
            usage.push_str(" [COMMAND]");
        }
    }

    for group in &spec.switches {
        if group.required {
            let forms: Vec<String> = group
                .args
                .iter()
                .map(|arg| match (arg.short, arg.long.as_deref()) {
                    (Some(short), _) => format!("-{short}"),
                    (None, Some(long)) => format!("--{long}"),
                    (None, None) => String::new(),
                })
                .collect();
            usage.push_str(" <");
            usage.push_str(&forms.join("|"));
            usage.push('>');
        }
    }

    let has_options = !spec.options.is_empty() || !spec.switches.is_empty() || spec.help.is_some();
    if has_options {
        usage.push_str(" [OPTIONS]");
    }

    usage.push_str(&render_shape(&spec.shape));

    usage
}

/// Full command path, e.g. `demo build`.
pub fn command_path(program: &str, path: &[&str]) -> String {
    if path.is_empty() {
        program.to_string()
    } else {
        format!("{program} {}", path.join(" "))
    }
}

/// Resolve the `HelpSpec` for a subcommand chain.
pub fn spec_at<'a>(root: &'a HelpSpec, path: &[&str]) -> &'a HelpSpec {
    let mut spec = root;

    for segment in path {
        if let Some(subcommand) = spec.subcommands.iter().find(|sub| sub.name == *segment) {
            spec = &subcommand.help;
        }
    }

    spec
}

/// Walk the leading subcommand chain from `args`, skipping flags that are
/// recognized in the current scope. Returns the chain and the index of the
/// first unconsumed token.
pub fn resolve_path<'a>(root: &'a HelpSpec, args: &'a [String]) -> (Vec<&'a str>, usize) {
    let mut path = Vec::new();
    let mut current = root;
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];

        if arg.starts_with('-') {
            match recognized_flag(current, arg) {
                Some(takes_value) => {
                    index += if takes_value && !arg.contains('=') {
                        2
                    } else {
                        1
                    };
                    continue;
                }
                None => break,
            }
        }

        if let Some(subcommand) = current.subcommands.iter().find(|sub| sub.name == *arg) {
            path.push(subcommand.name.as_str());
            current = &subcommand.help;
            index += 1;
        } else {
            break;
        }
    }

    (path, index)
}

/// Whether `arg` is a flag in `spec`'s scope, and whether it consumes the next
/// argument as its value.
fn recognized_flag(spec: &HelpSpec, arg: &str) -> Option<bool> {
    let (name, inline) = match arg.split_once('=') {
        Some((name, _)) => (name, true),
        None => (arg, false),
    };

    for option in &spec.options {
        if option
            .short
            .is_some_and(|short| name == format!("-{short}"))
            || option
                .long
                .as_ref()
                .is_some_and(|long| name == format!("--{long}"))
        {
            return Some(option.type_name != "flag" && !inline);
        }
    }

    for switch in &spec.switches {
        for arg in &switch.args {
            if arg.short.is_some_and(|short| name == format!("-{short}"))
                || arg
                    .long
                    .as_ref()
                    .is_some_and(|long| name == format!("--{long}"))
            {
                return Some(false);
            }
        }
    }

    if let Some(help) = &spec.help {
        if help.short.is_some_and(|short| name == format!("-{short}"))
            || help
                .long
                .as_ref()
                .is_some_and(|long| name == format!("--{long}"))
        {
            return Some(false);
        }
    }

    None
}

/// Format an option as `-s, --long <type>` (or the available subset).
pub fn option_signature(short: Option<char>, long: Option<&str>, type_name: &str) -> String {
    let mut signature = match (short, long) {
        (Some(short), Some(long)) => format!("-{short}, --{long}"),
        (Some(short), None) => format!("-{short}"),
        (None, Some(long)) => format!("--{long}"),
        (None, None) => String::new(),
    };

    if type_name != "flag" {
        signature.push_str(&format!(" <{type_name}>"));
    }

    signature
}

/// Escape `{` so [`colorize`] treats it as a literal brace.
///
/// Use this for any dynamic text (source lines, values, descriptions) that is
/// embedded in a colorized message.
pub fn escape_braces(text: &str) -> String {
    text.replace('{', "\\{")
}

/// Expand `{acc}`, `{cmd}`, `{req}`, `{err}`, `{str}`, `{any}`, and `{r}`
/// placeholders using `palette`. Unknown placeholders are left untouched,
/// matching `barg::colorize`.
///
/// A `{` preceded by `\` is treated as a literal `{` (the backslash is
/// consumed). No other escaping is handled.
pub fn colorize(text: &str, palette: &Palette) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find('{') {
        // `\{` escapes the brace: emit a literal `{` and keep scanning.
        if start > 0 && rest.as_bytes()[start - 1] == b'\\' {
            out.push_str(&rest[..start - 1]);
            out.push('{');
            rest = &rest[start + 1..];
            continue;
        }

        out.push_str(&rest[..start]);

        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };

        let key = &after[..end];
        let replacement = match key {
            "r" => Some(palette.reset.as_ref()),
            "acc" => Some(palette.acc.as_ref()),
            "cmd" => Some(palette.cmd.as_ref()),
            "req" => Some(palette.req.as_ref()),
            "err" => Some(palette.err.as_ref()),
            "str" => Some(palette.str_.as_ref()),
            "any" => Some(palette.any.as_ref()),
            "bi" => Some(palette.bold_italic.as_ref()),
            "rbi" => Some(palette.reset_bold_italic.as_ref()),
            _ => None,
        };

        match replacement {
            Some(color) => out.push_str(color),
            None => {
                out.push('{');
                out.push_str(key);
                out.push('}');
            }
        }

        rest = &after[end + 1..];
    }

    out.push_str(rest);
    out
}

fn render_shape(shape: &Option<ShapeSpec>) -> String {
    let Some(shape) = shape else {
        return String::new();
    };

    let mut out = String::new();

    for fixed in &shape.fixed {
        out.push_str(&format!(" <{fixed}>"));
    }

    if let Some(variadic) = &shape.variadic {
        out.push_str(&format!(" ...{variadic}"));
    }

    out
}

fn render_option(
    out: &mut String,
    option: &OptionSpec,
    palette: &Palette,
    show_defaults: bool,
    width: usize,
) {
    let optstr = option_string(option.short, option.long.as_deref());
    let type_name = option.type_name.as_str();

    let stype = if option.required {
        format!("<{type_name}>")
    } else {
        type_name.to_string()
    };

    let mut desc = option.desc.clone().unwrap_or_default();

    if show_defaults
        && !option.required
        && let Some(default) = &option.default
        && !default.is_empty()
    {
        let default_str = if type_name == "str" {
            let truncated = if default.chars().count() > 45 {
                let mut value: String = default.chars().take(44).collect();
                value.push('…');
                value
            } else {
                default.clone()
            };
            format!("{}\"{}\"", palette.str_, truncated)
        } else {
            format!("{}{}", palette.any, default)
        };

        desc.push_str(&format!(
            " ({}def{}: {}{})",
            palette.acc, palette.reset, default_str, palette.reset
        ));
    }

    render_line(out, &optstr, &stype, &desc, option.required, palette, width);
}

fn render_switch_arg(
    out: &mut String,
    switch: &SwitchSpec,
    arg: &SwitchArgSpec,
    palette: &Palette,
    width: usize,
) {
    let optstr = option_string(arg.short, arg.long.as_deref());
    let name = switch
        .name
        .as_deref()
        .or(switch.label.as_deref())
        .unwrap_or("switch");
    let stype = match &arg.type_name {
        Some(type_name) => format!("*{type_name}"),
        None => format!("*{name}"),
    };
    let desc = arg.desc.as_deref().unwrap_or("");

    render_line(out, &optstr, &stype, desc, false, palette, width);
}

fn option_string(short: Option<char>, long: Option<&str>) -> String {
    match (short, long) {
        (Some(short), Some(long)) => format!("  -{short}, --{long}"),
        (Some(short), None) => format!("  -{short}"),
        (None, Some(long)) => format!("      --{long}"),
        (None, None) => "  ".to_string(),
    }
}

fn render_line(
    out: &mut String,
    optstr: &str,
    stype: &str,
    desc: &str,
    required: bool,
    palette: &Palette,
    width: usize,
) {
    let required_color: &str = if required { palette.req.as_ref() } else { "" };
    let opt_len = optstr.chars().count();
    let stype_len = stype.chars().count();
    let type_pad = 11usize.saturating_sub(stype_len);

    if opt_len > 26 {
        // Too long for the flag column: keep the type on the first line and
        // put the description below, aligned with the start of the type.
        out.push_str(&format!(
            "{}{}{} {}{:>11}{}\n",
            required_color, optstr, palette.reset, palette.acc, stype, palette.reset
        ));
        let indent = opt_len + 1 + type_pad;
        out.push_str(&format!(
            "{}{}{}\n",
            " ".repeat(indent),
            desc,
            palette.reset
        ));
    } else {
        out.push_str(&format!(
            "{}{:<width$}{} {}{:>11}{} {}{}\n",
            required_color,
            optstr,
            palette.reset,
            palette.acc,
            stype,
            palette.reset,
            desc,
            palette.reset,
            width = width
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Command;
    use crate::parser::Parser;
    use crate::types::StringPool;
    use std::io::{BufReader, Cursor, Read};

    fn with_parsed<R>(spec: &str, f: impl FnOnce(&Command<'_>) -> R) -> R {
        let pool = StringPool::new(1024);
        let reader =
            BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();
        let command = Command::new(None).parse(&parser).unwrap();
        f(&command)
    }

    fn config(program: &str) -> HelpConfig {
        HelpConfig {
            program: program.to_string(),
            color: false,
        }
    }

    #[test]
    fn palette_from_spec() {
        let palette = Palette::from_spec("1:2:3:4:5:6");
        assert_eq!(palette.acc.as_ref(), "\x1b[1m");
        assert_eq!(palette.cmd.as_ref(), "\x1b[2m");
        assert_eq!(palette.req.as_ref(), "\x1b[3m");
        assert_eq!(palette.err.as_ref(), "\x1b[4m");
        assert_eq!(palette.str_.as_ref(), "\x1b[5m");
        assert_eq!(palette.any.as_ref(), "\x1b[6m");
        assert_eq!(palette.reset.as_ref(), "\x1b[0m");
        assert_eq!(palette.bold.as_ref(), "\x1b[1m");
    }

    #[test]
    fn palette_missing_entries_reset() {
        let palette = Palette::from_spec("38;5;50");
        assert_eq!(palette.acc.as_ref(), "\x1b[38;5;50m");
        assert_eq!(palette.cmd.as_ref(), "\x1b[0m");
        assert_eq!(palette.any.as_ref(), "\x1b[0m");
    }

    #[test]
    fn colorizes_epilog_placeholders() {
        let palette = Palette::from_spec("1:2:3:4:5:6");
        assert_eq!(
            colorize("{acc}Examples{r}: {cmd}forge{r} {unknown}", &palette),
            "\x1b[1mExamples\x1b[0m: \x1b[2mforge\x1b[0m {unknown}"
        );
    }

    #[test]
    fn colorize_plain_strips_placeholders() {
        assert_eq!(colorize("{acc}Examples{r}", &Palette::PLAIN), "Examples");
    }

    #[test]
    fn colorizes_bold_italic() {
        let palette = Palette::from_spec("1:2:3:4:5:6");
        assert_eq!(
            colorize("{bi}memories{rbi}", &palette),
            "\x1b[1;3mmemories\x1b[22;23m"
        );
        assert_eq!(colorize("{bi}memories{rbi}", &Palette::PLAIN), "memories");
    }

    #[test]
    fn colorize_escaped_brace() {
        let palette = Palette::from_spec("1:2:3:4:5:6");

        assert_eq!(
            colorize(r"\{acc} {acc}Examples{r}", &palette),
            "{acc} \x1b[1mExamples\x1b[0m"
        );
        assert_eq!(colorize(r"\\{acc}", &palette), r"\{acc}");
        assert_eq!(colorize(r"\{", &palette), "{");
    }

    #[test]
    fn renders_root_help() {
        let spec = r#"{
            meta {
                name: "forge"
                summary: 'Build and deploy project artifacts'
                subcommand_required: true
            }
            command "build" {
                meta { summary: 'Compile project targets' }
            }
            let v/verbose :flag => ENABLE_VERBOSE "Enable verbose logging"
        }"#;

        with_parsed(spec, |command| {
            let help_spec = HelpSpec::from_command(command);
            let help = render_help(&help_spec, &[], &config("forge")).unwrap();

            assert!(help.contains("forge: Build and deploy project artifacts"));
            assert!(help.contains("Usage:"));
            assert!(help.contains("forge COMMAND [OPTIONS]"));
            assert!(help.contains("Available subcommands:"));
            assert!(help.contains("build"));
            assert!(help.contains("-v, --verbose"));
            assert!(help.contains("-h, --help"));
        });
    }

    #[test]
    fn renders_subcommand_help_with_defaults() {
        let spec = r#"{
            meta {
                name: "forge"
                show_defaults: true
            }
            command "build" {
                meta { summary: 'Compile project targets' }
                let o/output :str "./dist" => BUILD_OUTPUT "Output directory"
                let j/jobs :int "4" => BUILD_JOBS "Maximum parallel build jobs"
            }
        }"#;

        with_parsed(spec, |command| {
            let help_spec = HelpSpec::from_command(command);
            let help = render_help(&help_spec, &["build"], &config("forge")).unwrap();

            assert!(help.contains("forge build: Compile project targets"));
            assert!(help.contains("forge build [OPTIONS]"));
            assert!(help.contains("-o, --output"));
            assert!(help.contains("(def: \"./dist\")"));
            assert!(help.contains("-j, --jobs"));
            assert!(help.contains("(def: 4)"));
        });
    }

    #[test]
    fn renders_escaped_brace_in_epilog() {
        let spec = r#"{
            meta {
                name: "forge"
                epilog: "\{acc}literal{r}"
            }
        }"#;

        with_parsed(spec, |command| {
            let help_spec = HelpSpec::from_command(command);
            let help = render_help(&help_spec, &[], &config("forge")).unwrap();

            assert!(help.contains("{acc}literal"));
        });
    }

    #[test]
    fn renders_from_decoded_spec() {
        let spec = r#"{
            meta {
                name: "forge"
                summary: 'Build and deploy project artifacts'
                subcommand_required: true
            }
            command "build" {
                meta { summary: 'Compile project targets' }
                let o/output :str "./dist" => BUILD_OUTPUT "Output directory"
            }
        }"#;

        with_parsed(spec, |command| {
            let encoded = HelpSpec::from_command(command).encode();
            let decoded = HelpSpec::decode(&encoded).unwrap();
            let help = render_help(&decoded, &["build"], &config("forge")).unwrap();

            assert!(help.contains("forge build: Compile project targets"));
            assert!(help.contains("-o, --output"));
        });
    }

    #[test]
    fn wraps_long_flags_and_expands_padding() {
        let spec = r#"{
            meta { name: "demo" }
            let a/alpha :flag => ALPHA "Alpha"
            let very-long-option-name :str "" => LONG "A very long option"
            let b/beta :flag => BETA "Beta"
        }"#;

        with_parsed(spec, |command| {
            let help_spec = HelpSpec::from_command(command);
            let help = render_help(&help_spec, &[], &config("demo")).unwrap();
            let lines: Vec<&str> = help.lines().collect();

            let long_idx = lines
                .iter()
                .position(|line| line.contains("--very-long-option-name"))
                .unwrap();
            assert!(lines[long_idx].trim_end().ends_with("str"));
            assert_eq!(lines[long_idx + 1].trim_start(), "A very long option");

            let type_col = lines[long_idx].find("str").unwrap();
            let desc_col = lines[long_idx + 1].find("A very long option").unwrap();
            assert_eq!(type_col, desc_col);

            let alpha_col = lines
                .iter()
                .find(|line| line.contains("--alpha"))
                .and_then(|line| line.find("flag"))
                .unwrap();
            let beta_col = lines
                .iter()
                .find(|line| line.contains("--beta"))
                .and_then(|line| line.find("flag"))
                .unwrap();
            assert_eq!(alpha_col, beta_col);
        });
    }
}

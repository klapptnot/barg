//! Unified, colorized diagnostics.
//!
//! Every user-facing error is rendered through [`Diagnostic::render`], which
//! expands `{acc}`, `{cmd}`, `{req}`, `{err}`, `{str}`, `{any}`, and `{r}`
//! placeholders with [`crate::help::colorize`]. Color is controlled by
//! [`ColorChoice`], which honors `NO_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`, and
//! `TERM=dumb`.
//!
//! The layout mirrors `barg::exit_msg` from `barg.sh`:
//!
//! ```text
//! ERROR: forge -> Unknown flag... --verbos is not a recognized option
//! help: did you mean --verbose?
//! ```

use std::error::Error;
use std::fmt;
use std::io::{self, IsTerminal, Write};

use crate::command::ScopeError;
use crate::emitter::EmitError;
use crate::help::{HelpError, Palette, colorize, escape_braces, usage_line};
use crate::help_spec::{HelpSpec, HelpSpecError};
use crate::hydrate::{HydrateError, SwitchMember};
use crate::parser::ParseError;
use crate::regex::RegexError;

/// When to emit ANSI colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorChoice {
    /// Color only when stderr is a terminal.
    Auto,
    /// Always color.
    Always,
    /// Never color.
    Never,
}

impl ColorChoice {
    /// Resolve from the environment.
    ///
    /// Precedence: `NO_COLOR` (any value) and `CLICOLOR=0` disable color;
    /// `CLICOLOR_FORCE` (non-zero) and `TERM=dumb` are also honored.
    pub fn from_env() -> Self {
        if std::env::var_os("NO_COLOR").is_some() {
            return Self::Never;
        }

        if let Some(force) = std::env::var_os("CLICOLOR_FORCE")
            && force != "0"
        {
            return Self::Always;
        }

        if let Some(clicolor) = std::env::var_os("CLICOLOR")
            && clicolor == "0"
        {
            return Self::Never;
        }

        if std::env::var_os("TERM").is_some_and(|term| term == "dumb") {
            return Self::Never;
        }

        Self::Auto
    }

    pub fn enabled(self) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => io::stderr().is_terminal(),
        }
    }
}

/// Palette plus the resolved color decision, shared by help and diagnostics.
#[derive(Debug, Clone)]
pub struct RenderConfig {
    pub palette: Palette,
    pub color: bool,
}

impl RenderConfig {
    pub fn from_env() -> Self {
        let color = ColorChoice::from_env().enabled();
        Self {
            palette: Palette::from_env(color),
            color,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

impl Severity {
    fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warning => "WARNING",
            Self::Note => "NOTE",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Error => "{err}",
            Self::Warning => "{any}",
            Self::Note => "{acc}",
        }
    }
}

/// A single user-facing message.
///
/// `message`, `help`, and `note` may contain `{acc}`-style placeholders; they
/// are expanded by [`Diagnostic::render`]. Dynamic user text should be passed
/// through [`escape_braces`] first.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: Severity,
    pub program: String,
    pub kind: String,
    pub message: String,
    pub help: Option<String>,
    pub note: Option<String>,
}

impl Diagnostic {
    pub fn error(
        program: impl Into<String>,
        kind: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: Severity::Error,
            program: program.into(),
            kind: kind.into(),
            message: message.into(),
            help: None,
            note: None,
        }
    }

    pub fn warning(
        program: impl Into<String>,
        kind: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(program, kind, message)
        }
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Render the message, expanding palette placeholders.
    pub fn render(&self, palette: &Palette) -> String {
        let mut text = String::new();
        text.push_str(self.severity.placeholder());
        text.push_str(self.severity.label());
        text.push_str(": ");
        text.push_str(&escape_braces(&self.program));
        text.push_str(" -> ");
        text.push_str(&escape_braces(&self.kind));
        text.push_str("...{r} ");
        text.push_str(&self.message);

        if let Some(help) = &self.help {
            text.push_str("\n{acc}help:{r} ");
            text.push_str(help);
        }

        if let Some(note) = &self.note {
            text.push_str("\n{acc}note:{r} ");
            text.push_str(note);
        }

        colorize(&text, palette)
    }

    pub fn emit(&self, palette: &Palette) {
        let mut stderr = io::stderr().lock();
        let _ = writeln!(stderr, "{}", self.render(palette));
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.render(&Palette::PLAIN))
    }
}

impl Error for Diagnostic {}

/// Convert an error into a [`Diagnostic`].
pub trait IntoDiagnostic {
    fn diagnostic(&self, program: &str) -> Diagnostic;
}

impl IntoDiagnostic for EmitError {
    fn diagnostic(&self, program: &str) -> Diagnostic {
        match self {
            EmitError::UnknownFormat(format) => Diagnostic::error(
                program,
                "Unknown output format",
                format!(
                    "`{}` is not a supported output format",
                    escape_braces(format)
                ),
            )
            .with_help("expected one of: bash3, bash4, python3, json"),
        }
    }
}

impl IntoDiagnostic for HelpError {
    fn diagnostic(&self, program: &str) -> Diagnostic {
        match self {
            HelpError::UnknownCommand(name) => Diagnostic::error(
                program,
                "Unknown command",
                format!("`{}` is not a known command", escape_braces(name)),
            )
            .with_help("run with --help to see the available commands"),
        }
    }
}

impl IntoDiagnostic for RegexError {
    fn diagnostic(&self, program: &str) -> Diagnostic {
        Diagnostic::error(program, "Invalid regex", escape_braces(&self.to_string()))
            .with_help("check the pattern syntax")
    }
}

impl IntoDiagnostic for HelpSpecError {
    fn diagnostic(&self, program: &str) -> Diagnostic {
        Diagnostic::error(
            program,
            "Invalid help spec",
            escape_braces(&self.to_string()),
        )
        .with_help("the help metadata is corrupted")
    }
}

/// Build a diagnostic for any boxed error, downcasting to the structured types
/// when possible and falling back to the error's `Display` text.
pub fn diagnostic_for(err: &(dyn Error + 'static), program: &str) -> Diagnostic {
    if let Some(diagnostic) = err.downcast_ref::<Diagnostic>() {
        return diagnostic.clone();
    }

    macro_rules! downcast {
        ($ty:ty) => {
            if let Some(error) = err.downcast_ref::<$ty>() {
                return error.diagnostic(program);
            }
        };
    }

    downcast!(EmitError);
    downcast!(HelpError);
    downcast!(RegexError);
    downcast!(HelpSpecError);

    if let Some(error) = err.downcast_ref::<io::Error>() {
        return Diagnostic::error(program, "I/O error", escape_braces(&error.to_string()));
    }

    Diagnostic::error(program, "Error", escape_braces(&err.to_string()))
}

/// Render and print an error to stderr.
pub fn emit_error(err: &(dyn Error + 'static), program: &str, palette: &Palette) {
    diagnostic_for(err, program).emit(palette);
}

/// Render a schema error (`error: file:line: message` + `help:`) with color.
pub fn render_schema_error(err: &(dyn Error + 'static), palette: &Palette) -> Option<String> {
    if let Some(error) = err.downcast_ref::<ParseError>() {
        return Some(render_schema_message(
            &error.source,
            error.line,
            &error.message,
            error.help.as_deref(),
            palette,
            error.raw,
        ));
    }

    if let Some(error) = err.downcast_ref::<ScopeError>() {
        return Some(render_schema_message(
            &error.source,
            error.line,
            &error.message,
            error.help.as_deref(),
            palette,
            false,
        ));
    }

    None
}

/// Print a schema error to stderr, returning `false` when `err` is not one.
pub fn emit_schema_error(err: &(dyn Error + 'static), palette: &Palette) -> bool {
    match render_schema_error(err, palette) {
        Some(rendered) => {
            eprintln!("{rendered}");
            true
        }
        None => false,
    }
}

fn render_schema_message(
    source: &str,
    line: usize,
    message: &str,
    help: Option<&str>,
    palette: &Palette,
    raw: bool,
) -> String {
    let message = if raw {
        message.to_string()
    } else {
        escape_braces(message)
    };
    let mut text = format!(
        "{{err}}error:{{r}} {}:{}: {}",
        escape_braces(source),
        line,
        message
    );

    if let Some(help) = help {
        let help = if raw {
            help.to_string()
        } else {
            escape_braces(help)
        };
        text.push_str(&format!("\n{{acc}}help:{{r}} {help}"));
    }

    colorize(&text, palette)
}

/// Return the closest candidate to `input`, if it is close enough.
///
/// A candidate matches when it shares `input` as a prefix or is within two
/// edits. At most one suggestion is returned.
pub fn closest<'a>(input: &str, candidates: &'a [String]) -> Option<&'a str> {
    if input.is_empty() {
        return None;
    }

    candidates
        .iter()
        .filter(|candidate| {
            candidate.starts_with(input) || levenshtein(input, candidate.as_str()) <= 2
        })
        .min_by_key(|candidate| levenshtein(input, candidate.as_str()))
        .map(|candidate| candidate.as_str())
}

/// A clap/cargo-style runtime error caused by the person running a program.
#[derive(Debug, Clone)]
pub struct RuntimeError {
    pub message: String,
    pub detail: Option<String>,
    pub tip: Option<String>,
    pub usage: Option<String>,
    pub hint: Option<String>,
}

impl RuntimeError {
    pub fn render(&self, palette: &Palette) -> String {
        let mut text = format!("{{err}}error:{{r}} {}\n", escape_braces(&self.message));

        if let Some(detail) = &self.detail {
            for line in detail.lines() {
                text.push_str(&format!("  {}\n", escape_braces(line)));
            }
        }

        if let Some(tip) = &self.tip {
            text.push_str(&format!("  {{acc}}tip:{{r}} {}\n", escape_braces(tip)));
        }

        if let Some(usage) = &self.usage {
            text.push_str(&format!("\n{{acc}}Usage:{{r}} {usage}\n"));
        }

        if let Some(hint) = &self.hint {
            text.push_str(&format!("\n{}\n", escape_braces(hint)));
        }

        colorize(&text, palette)
    }

    pub fn emit(&self, palette: &Palette) {
        eprint!("{}", self.render(palette));
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.render(&Palette::PLAIN))
    }
}

impl Error for RuntimeError {}

/// Build the runtime error for a hydration failure.
pub fn runtime_error_from_hydrate(
    error: &HydrateError,
    spec: &HelpSpec,
    program: &str,
    path: &[&str],
) -> RuntimeError {
    let command_path = crate::help::command_path(program, path);

    match error {
        HydrateError::MissingRequired { option, detail } => RuntimeError {
            message: "the following required option was not provided:".to_string(),
            detail: Some(match detail {
                Some(detail) => format!("{option}\n{detail}"),
                None => option.clone(),
            }),
            tip: None,
            usage: Some(usage_line(spec, program, path)),
            hint: help_hint(spec, &command_path),
        },
        HydrateError::MissingSwitch { name, members } => RuntimeError {
            message: format!("one of the '{name}' options is required"),
            detail: Some(render_switch_members(members)),
            tip: None,
            usage: Some(usage_line(spec, program, path)),
            hint: help_hint(spec, &command_path),
        },
        HydrateError::ConflictingSwitch { first, second } => RuntimeError {
            message: format!("'{first}' cannot be used with '{second}'"),
            detail: None,
            tip: None,
            usage: None,
            hint: None,
        },
        HydrateError::MissingValue { option } => RuntimeError {
            message: format!("a value is required for '{option}' but none was supplied"),
            detail: None,
            tip: None,
            usage: None,
            hint: None,
        },
        HydrateError::UnknownFlag { flag, suggestion } => RuntimeError {
            message: format!("unexpected argument '{flag}' in '{command_path}'"),
            detail: None,
            tip: suggestion
                .as_ref()
                .map(|suggestion| format!("a similar argument exists: '{suggestion}'")),
            usage: Some(usage_line(spec, program, path)),
            hint: help_hint(spec, &command_path),
        },
        HydrateError::Type {
            option,
            value,
            detail,
        } => RuntimeError {
            message: format!("invalid value '{value}' for '{option}'"),
            detail: Some(detail.clone()),
            tip: None,
            usage: Some(usage_line(spec, program, path)),
            hint: help_hint(spec, &command_path),
        },
        HydrateError::UnknownType(name) => RuntimeError {
            message: format!("unknown type '{name}'"),
            detail: Some("define it with `def <name>: ...`".to_string()),
            tip: None,
            usage: None,
            hint: None,
        },
    }
}

/// The "try --help" footer, omitted when the scope has `help -`.
pub fn help_hint(spec: &HelpSpec, command_path: &str) -> Option<String> {
    spec.help
        .as_ref()
        .map(|_| format!("For more information, try '{command_path} --help'."))
}

/// The "list of commands" footer, omitted when the scope has `help -`.
pub fn commands_hint(spec: &HelpSpec, command_path: &str) -> Option<String> {
    spec.help
        .as_ref()
        .map(|_| format!("For the list of commands, try '{command_path} --help'."))
}

fn render_switch_members(members: &[SwitchMember]) -> String {
    if members.len() > 6 {
        members
            .iter()
            .map(|member| member.flag.clone())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        members
            .iter()
            .map(|member| format!("{:<17} {}", member.flag, member.desc))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];

    for (i, a_char) in a.iter().enumerate() {
        current[0] = i + 1;

        for (j, b_char) in b.iter().enumerate() {
            let cost = usize::from(a_char != b_char);
            current[j + 1] = (previous[j] + cost)
                .min(previous[j + 1] + 1)
                .min(current[j] + 1);
        }

        std::mem::swap(&mut previous, &mut current);
    }

    previous[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_plain_diagnostic() {
        let diagnostic = Diagnostic::error("forge", "Unknown flag", "--nope is not recognized")
            .with_help("run with --help");

        assert_eq!(
            diagnostic.render(&Palette::PLAIN),
            "ERROR: forge -> Unknown flag... --nope is not recognized\nhelp: run with --help"
        );
    }

    #[test]
    fn renders_colored_diagnostic() {
        let diagnostic = Diagnostic::error("forge", "Unknown flag", "--nope");

        assert_eq!(
            diagnostic.render(&Palette::ANSI),
            "\x1b[38;5;197mERROR: forge -> Unknown flag...\x1b[0m --nope"
        );
    }

    #[test]
    fn escapes_dynamic_braces() {
        let diagnostic = Diagnostic::error("forge", "Invalid value", escape_braces("{acc}literal"));

        assert_eq!(
            diagnostic.render(&Palette::ANSI),
            "\x1b[38;5;197mERROR: forge -> Invalid value...\x1b[0m {acc}literal"
        );
    }

    #[test]
    fn color_choice_enabled() {
        assert!(ColorChoice::Always.enabled());
        assert!(!ColorChoice::Never.enabled());
    }

    #[test]
    fn suggests_close_flags() {
        let candidates = vec!["--verbose".to_string(), "--version".to_string()];

        assert_eq!(closest("--verbos", &candidates), Some("--verbose"));
        assert_eq!(closest("--nope", &candidates), None);
    }
}

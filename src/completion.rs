//! Shell completion generation from a [`HelpSpec`].
//!
//! This mirrors `barg::dynamic_completion` and `barg::nucompletion_adapter`:
//! `@tsvcomp` emits `value\tcolor\ttype description` lines, and `@nucomp`
//! emits the Nushell JSON array.
//!
//! When the previous word is an option that expects a value, the engine only
//! completes values. If the option has no value completion data it returns
//! nothing, which is the fixed `barg.sh` behavior. [`ValueCompletion`] is the
//! extension point for future schema features (sets, ranges, custom providers).

use crate::help_spec::{HelpSpec, OptionSpec, SwitchArgSpec, SwitchSpec, ValueCompletion};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Subcommand,
    Optional,
    Required,
    Value,
}

impl CompletionKind {
    fn color(self) -> u8 {
        match self {
            CompletionKind::Subcommand => 0,
            CompletionKind::Optional => 1,
            CompletionKind::Required => 2,
            CompletionKind::Value => 3,
        }
    }

    fn nu_color(self) -> &'static str {
        match self {
            CompletionKind::Subcommand => "xterm_violet",
            CompletionKind::Optional => "xterm_lightsteelblue",
            CompletionKind::Required => "xterm_hotpinka",
            CompletionKind::Value => "xterm_plum2",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub value: String,
    pub kind: CompletionKind,
    pub type_label: String,
    pub description: String,
}

impl Completion {
    fn tsv_description(&self) -> String {
        match self.kind {
            CompletionKind::Subcommand => self.description.clone(),
            CompletionKind::Value => format!("{:>11} {}", self.type_label, self.description),
            CompletionKind::Optional | CompletionKind::Required => {
                format!("{:<10} {}", self.type_label, self.description)
            }
        }
    }

    pub fn to_tsv(&self) -> String {
        match self.kind {
            CompletionKind::Subcommand => format!("{}\t0\t{}\n", self.value, self.description),
            _ => format!(
                "{}\t{}\t{}\n",
                self.value,
                self.kind.color(),
                self.tsv_description()
            ),
        }
    }
}

pub fn to_tsv(completions: &[Completion]) -> String {
    completions.iter().map(Completion::to_tsv).collect()
}

pub fn to_nu_json(completions: &[Completion]) -> String {
    let mut out = String::from("[");

    for (index, completion) in completions.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }

        out.push_str(&format!(
            "{{\"value\":\"{} \", \"display\": \"{}\", \"description\": \"{}\", \"style\": {{\"fg\": \"{}\"}}}}",
            json_escape(&completion.value),
            json_escape(&completion.value),
            json_escape(&completion.tsv_description()),
            completion.kind.nu_color()
        ));
    }

    out.push(']');
    out
}

/// Complete `args`, where the last element is the word being completed.
pub fn complete(root: &HelpSpec, args: &[String]) -> Vec<Completion> {
    let curr = args.last().map(String::as_str).unwrap_or("");
    let prev = if args.len() >= 2 {
        args[args.len() - 2].as_str()
    } else {
        ""
    };

    // Navigate to the command being completed, using everything before the
    // current word. Flags are skipped; matching non-flags descend.
    let mut spec = root;
    let mut selected_subcommand = false;
    let mut seen_flag = false;
    let mut positional_count = 0;
    let mut in_subcommands = true;

    for arg in args.iter().take(args.len().saturating_sub(1)) {
        if arg.starts_with('-') {
            seen_flag = true;
            break;
        }

        if in_subcommands {
            if let Some(subcommand) = spec.subcommands.iter().find(|sub| sub.name == *arg) {
                spec = &subcommand.help;
                selected_subcommand = true;
                continue;
            }
            in_subcommands = false;
        }

        positional_count += 1;
    }

    // A value is expected: complete it, or return nothing (the fixed behavior).
    if let Some(option) = find_option(spec, root, prev) {
        if option.type_name != "flag" {
            return complete_values(option, prev, curr);
        }
    }

    // Command position: suggest subcommands only before any flag is seen.
    if !seen_flag && positional_count == 0 && !spec.subcommands.is_empty() && !curr.starts_with('-')
    {
        return spec
            .subcommands
            .iter()
            .filter(|subcommand| subcommand.name.starts_with(curr))
            .map(|subcommand| Completion {
                value: subcommand.name.clone(),
                kind: CompletionKind::Subcommand,
                type_label: String::new(),
                description: subcommand.help.summary.clone().unwrap_or_default(),
            })
            .collect();
    }

    if spec.subcommand_required && !selected_subcommand {
        if spec.help_enabled && curr.starts_with('-') {
            return help_completions(curr);
        }
        return Vec::new();
    }

    // Positional shape: suggest enum values for the current positional.
    if !curr.starts_with('-') {
        if let Some(completions) = complete_shape(spec, positional_count, curr) {
            return completions;
        }
    }

    let show_defaults = spec.show_defaults || root.show_defaults;
    let mut long_opts = Vec::new();
    let mut short_opts = Vec::new();

    let mut options: Vec<&OptionSpec> = spec.options.iter().collect();
    let mut switches: Vec<&SwitchSpec> = spec.switches.iter().collect();

    // Root options/switches are global, so they also apply to subcommands.
    if !std::ptr::eq(spec, root) {
        for option in &root.options {
            if !spec
                .options
                .iter()
                .any(|local| local.long == option.long && local.short == option.short)
            {
                options.push(option);
            }
        }

        for switch in &root.switches {
            if !spec
                .switches
                .iter()
                .any(|local| local.name == switch.name && local.label == switch.label)
            {
                switches.push(switch);
            }
        }
    }

    options.sort_by_key(|option| {
        option
            .long
            .clone()
            .or_else(|| option.short.map(|short| short.to_string()))
            .unwrap_or_default()
    });

    switches.sort_by_key(|switch| {
        switch
            .name
            .clone()
            .or_else(|| switch.label.clone())
            .unwrap_or_default()
    });

    for option in options {
        if is_used(args, option.short, option.long.as_deref()) {
            continue;
        }
        push_option_completions(option, curr, show_defaults, &mut long_opts, &mut short_opts);
    }

    for switch in switches {
        for arg in &switch.args {
            if is_used(args, arg.short, arg.long.as_deref()) {
                continue;
            }
            push_switch_completions(switch, arg, curr, &mut long_opts, &mut short_opts);
        }
    }

    if spec.help_enabled {
        push_help_completions(curr, &mut long_opts, &mut short_opts);
    }

    long_opts.extend(short_opts);
    long_opts
}

fn complete_shape(spec: &HelpSpec, position: usize, curr: &str) -> Option<Vec<Completion>> {
    let shape = spec.shape.as_ref()?;

    let (type_name, values) = if position < shape.fixed.len() {
        (
            shape.fixed[position].as_str(),
            shape.fixed_values.get(position)?,
        )
    } else {
        (shape.variadic.as_ref()?.as_str(), &shape.variadic_values)
    };

    if values.is_empty() {
        return None;
    }

    let curr = curr.to_lowercase();

    Some(
        values
            .iter()
            .filter(|value| value.to_lowercase().starts_with(&curr))
            .map(|value| Completion {
                value: value.clone(),
                kind: CompletionKind::Value,
                type_label: "*set".to_string(),
                description: format!("value for {type_name}"),
            })
            .collect(),
    )
}

fn find_option<'a>(spec: &'a HelpSpec, root: &'a HelpSpec, prev: &str) -> Option<&'a OptionSpec> {
    if prev.is_empty() {
        return None;
    }

    spec.options
        .iter()
        .chain(root.options.iter())
        .find(|option| {
            option
                .long
                .as_ref()
                .map(|long| format!("--{long}") == prev)
                .unwrap_or(false)
                || option
                    .short
                    .map(|short| format!("-{short}") == prev)
                    .unwrap_or(false)
        })
}

fn complete_values(option: &OptionSpec, prev: &str, curr: &str) -> Vec<Completion> {
    match &option.value_completion {
        ValueCompletion::None => Vec::new(),
        ValueCompletion::Values(values) => {
            let curr = curr.to_lowercase();

            values
                .iter()
                .filter(|value| value.to_lowercase().starts_with(&curr))
                .map(|value| Completion {
                    value: value.clone(),
                    kind: CompletionKind::Value,
                    type_label: "*set".to_string(),
                    description: format!("value for {prev}"),
                })
                .collect()
        }
    }
}

fn is_used(args: &[String], short: Option<char>, long: Option<&str>) -> bool {
    let short = short.map(|short| format!("-{short}"));
    let long = long.map(|long| format!("--{long}"));

    args.iter()
        .take(args.len().saturating_sub(1))
        .any(|arg| short.as_deref() == Some(arg.as_str()) || long.as_deref() == Some(arg.as_str()))
}

fn push_option_completions(
    option: &OptionSpec,
    curr: &str,
    show_defaults: bool,
    long_opts: &mut Vec<Completion>,
    short_opts: &mut Vec<Completion>,
) {
    let kind = if option.required {
        CompletionKind::Required
    } else {
        CompletionKind::Optional
    };

    let mut description = option.desc.clone().unwrap_or_default();

    if show_defaults {
        if let Some(default) = &option.default {
            if !default.is_empty() {
                let default = if option.type_name == "str" {
                    let truncated = if default.chars().count() > 45 {
                        let mut value: String = default.chars().take(44).collect();
                        value.push('…');
                        value
                    } else {
                        default.clone()
                    };
                    format!("\"{truncated}\"")
                } else {
                    default.clone()
                };

                description.push_str(&format!(" (def: {default})"));
            }
        }
    }

    let type_label = option.type_name.clone();

    if let Some(long) = &option.long {
        let value = format!("--{long}");
        if should_emit_long(curr) && value.starts_with(curr) {
            long_opts.push(Completion {
                value,
                kind,
                type_label: type_label.clone(),
                description: description.clone(),
            });
        }
    }

    if let Some(short) = &option.short {
        let value = format!("-{short}");
        if should_emit_short(curr) && value.starts_with(curr) {
            short_opts.push(Completion {
                value,
                kind,
                type_label,
                description,
            });
        }
    }
}

fn push_switch_completions(
    switch: &SwitchSpec,
    arg: &SwitchArgSpec,
    curr: &str,
    long_opts: &mut Vec<Completion>,
    short_opts: &mut Vec<Completion>,
) {
    let type_label = switch
        .name
        .as_deref()
        .or(switch.label.as_deref())
        .unwrap_or("switch")
        .to_string();
    let description = arg.desc.clone().unwrap_or_default();

    if let Some(long) = &arg.long {
        let value = format!("--{long}");
        if should_emit_long(curr) && value.starts_with(curr) {
            long_opts.push(Completion {
                value,
                kind: CompletionKind::Optional,
                type_label: type_label.clone(),
                description: description.clone(),
            });
        }
    }

    if let Some(short) = &arg.short {
        let value = format!("-{short}");
        if should_emit_short(curr) && value.starts_with(curr) {
            short_opts.push(Completion {
                value,
                kind: CompletionKind::Optional,
                type_label,
                description,
            });
        }
    }
}

fn push_help_completions(
    curr: &str,
    long_opts: &mut Vec<Completion>,
    short_opts: &mut Vec<Completion>,
) {
    let description = "Show this help message and exit".to_string();

    if should_emit_long(curr) && "--help".starts_with(curr) {
        long_opts.push(Completion {
            value: "--help".to_string(),
            kind: CompletionKind::Optional,
            type_label: "flag".to_string(),
            description: description.clone(),
        });
    }

    if should_emit_short(curr) && "-h".starts_with(curr) {
        short_opts.push(Completion {
            value: "-h".to_string(),
            kind: CompletionKind::Optional,
            type_label: "flag".to_string(),
            description,
        });
    }
}

fn help_completions(curr: &str) -> Vec<Completion> {
    let mut long_opts = Vec::new();
    let mut short_opts = Vec::new();
    push_help_completions(curr, &mut long_opts, &mut short_opts);
    long_opts.extend(short_opts);
    long_opts
}

fn should_emit_long(curr: &str) -> bool {
    curr.is_empty() || curr.starts_with("--")
}

fn should_emit_short(curr: &str) -> bool {
    !curr.starts_with("--")
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());

    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::help_spec::{OptionSpec, SubcommandSpec};

    fn subcommand(name: &str, summary: &str) -> SubcommandSpec {
        SubcommandSpec {
            name: name.to_string(),
            help: HelpSpec {
                summary: Some(summary.to_string()),
                ..Default::default()
            },
        }
    }

    fn option(long: &str, type_name: &str, value_completion: ValueCompletion) -> OptionSpec {
        OptionSpec {
            short: None,
            long: Some(long.to_string()),
            type_name: type_name.to_string(),
            required: false,
            default: None,
            desc: Some(format!("{long} description")),
            value_completion,
        }
    }

    fn with_parsed<R>(spec: &str, f: impl FnOnce(&crate::command::Command<'_>) -> R) -> R {
        use crate::parser::Parser;
        use crate::types::StringPool;
        use std::io::{BufReader, Cursor, Read};

        let pool = StringPool::new(1024);
        let reader =
            BufReader::new(Box::new(Cursor::new(spec.as_bytes().to_vec())) as Box<dyn Read>);
        let parser = Parser::new(reader, &pool).unwrap();
        let command = crate::command::Command::new(None).parse(&parser).unwrap();
        f(&command)
    }

    fn root_with_subcommands() -> HelpSpec {
        HelpSpec {
            program: "wayshot".to_string(),
            subcommand_required: true,
            help_enabled: true,
            subcommands: vec![
                subcommand("screen", "Capture entire screen"),
                subcommand("region", "Capture selected region"),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn completes_subcommands() {
        let completions = complete(&root_with_subcommands(), &[]);

        assert_eq!(completions.len(), 2);
        assert_eq!(completions[0].value, "screen");
        assert_eq!(completions[1].value, "region");
        assert_eq!(
            to_tsv(&completions),
            "screen\t0\tCapture entire screen\nregion\t0\tCapture selected region\n"
        );
    }

    #[test]
    fn completes_set_values() {
        let mut spec = root_with_subcommands();
        spec.subcommands[1].help.options = vec![option(
            "filetype",
            "set",
            ValueCompletion::Values(vec![
                "png".to_string(),
                "ppm".to_string(),
                "jpeg".to_string(),
            ]),
        )];

        let args = vec![
            "region".to_string(),
            "--filetype".to_string(),
            String::new(),
        ];
        let completions = complete(&spec, &args);

        assert_eq!(completions.len(), 3);
        assert_eq!(completions[0].value, "png");
        assert_eq!(completions[0].kind, CompletionKind::Value);
        assert_eq!(
            to_tsv(&completions),
            "png\t3\t       *set value for --filetype\n\
             ppm\t3\t       *set value for --filetype\n\
             jpeg\t3\t       *set value for --filetype\n"
        );
    }

    #[test]
    fn returns_nothing_when_value_has_no_completion() {
        let spec = HelpSpec {
            program: "cmd".to_string(),
            options: vec![option("name", "str", ValueCompletion::None)],
            ..Default::default()
        };

        let args = vec!["--name".to_string(), String::new()];
        assert!(complete(&spec, &args).is_empty());
    }

    #[test]
    fn completes_long_flags() {
        let spec = HelpSpec {
            program: "cmd".to_string(),
            help_enabled: true,
            options: vec![option("name", "str", ValueCompletion::None)],
            ..Default::default()
        };

        let completions = complete(&spec, &["--".to_string()]);
        assert_eq!(completions.len(), 2);
        assert_eq!(completions[0].value, "--name");
        assert_eq!(completions[1].value, "--help");
    }

    #[test]
    fn emits_nu_json() {
        let completions = complete(&root_with_subcommands(), &[]);
        let json = to_nu_json(&completions);

        assert!(json.starts_with('['));
        assert!(json.contains("\"value\":\"screen \""));
        assert!(json.contains("\"style\": {\"fg\": \"xterm_violet\"}"));
    }

    #[test]
    fn emits_nu_json_for_values() {
        let mut spec = root_with_subcommands();
        spec.subcommands[1].help.options = vec![option(
            "filetype",
            "set",
            ValueCompletion::Values(vec!["png".to_string()]),
        )];

        let args = vec![
            "region".to_string(),
            "--filetype".to_string(),
            String::new(),
        ];
        let json = to_nu_json(&complete(&spec, &args));

        assert!(json.contains("\"value\":\"png \""));
        assert!(json.contains("\"description\": \"       *set value for --filetype\""));
        assert!(json.contains("\"style\": {\"fg\": \"xterm_plum2\"}"));
    }

    #[test]
    fn completes_enum_option_values() {
        let spec = r#"{
            meta { name: "demo" }
            def types: enum ["jpeg", "png"]
            let t/type :types "png" => TYPE "Type"
        }"#;

        with_parsed(spec, |command| {
            let help_spec = HelpSpec::from_command(command);
            let args = vec!["--type".to_string(), String::new()];
            let completions = complete(&help_spec, &args);

            assert_eq!(completions.len(), 2);
            assert_eq!(completions[0].value, "jpeg");
            assert_eq!(completions[1].value, "png");
            assert_eq!(completions[0].kind, CompletionKind::Value);
        });
    }

    #[test]
    fn completes_shape_enum_values() {
        let spec = r#"{
            meta { name: "demo" }
            def types: enum ["jpeg", "png"]
            shape: *types
        }"#;

        with_parsed(spec, |command| {
            let help_spec = HelpSpec::from_command(command);
            let completions = complete(&help_spec, &[String::new()]);

            assert_eq!(completions.len(), 2);
            assert_eq!(completions[0].value, "jpeg");
            assert_eq!(completions[1].value, "png");
        });
    }
}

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

use crate::help_spec::{
    HelpFlagSpec, HelpSpec, OptionSpec, SwitchArgSpec, SwitchSpec, ValueCompletion,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Subcommand,
    Optional,
    Required,
    Value,
    Pid,
}

impl CompletionKind {
    fn color(self) -> u8 {
        match self {
            CompletionKind::Subcommand => 0,
            CompletionKind::Optional => 1,
            CompletionKind::Required => 2,
            CompletionKind::Value => 3,
            CompletionKind::Pid => 3,
        }
    }

    fn nu_color(self) -> &'static str {
        match self {
            CompletionKind::Subcommand => "xterm_violet",
            CompletionKind::Optional => "xterm_lightsteelblue",
            CompletionKind::Required => "xterm_hotpinka",
            CompletionKind::Value => "xterm_plum2",
            CompletionKind::Pid => "xterm_plum2",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub value: String,
    /// Text shown in the completion menu. Defaults to `value` when `None`.
    pub display: Option<String>,
    pub kind: CompletionKind,
    pub type_label: String,
    pub description: String,
}

impl Completion {
    fn display(&self) -> &str {
        self.display.as_deref().unwrap_or(&self.value)
    }

    fn tsv_description(&self) -> String {
        match self.kind {
            CompletionKind::Subcommand | CompletionKind::Pid => self.description.clone(),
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
            json_escape(completion.display()),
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
    if let Some(option) = find_option(spec, prev) {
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
                display: None,
                kind: CompletionKind::Subcommand,
                type_label: String::new(),
                description: subcommand.help.summary.clone().unwrap_or_default(),
            })
            .collect();
    }

    if spec.subcommand_required && !selected_subcommand {
        if let Some(help) = &spec.help
            && curr.starts_with('-')
        {
            return help_completions(help, curr);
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
        // Once one variant of a switch group is used, the rest are not valid.
        if switch
            .args
            .iter()
            .any(|arg| is_used(args, arg.short, arg.long.as_deref()))
        {
            continue;
        }

        for arg in &switch.args {
            push_switch_completions(switch, arg, curr, &mut long_opts, &mut short_opts);
        }
    }

    if let Some(help) = &spec.help {
        push_help_completions(help, curr, &mut long_opts, &mut short_opts);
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
                display: None,
                kind: CompletionKind::Value,
                type_label: "*set".to_string(),
                description: format!("value for {type_name}"),
            })
            .collect(),
    )
}

fn find_option<'a>(spec: &'a HelpSpec, prev: &str) -> Option<&'a OptionSpec> {
    if prev.is_empty() {
        return None;
    }

    spec.options.iter().find(|option| {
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
                    display: None,
                    kind: CompletionKind::Value,
                    type_label: "*set".to_string(),
                    description: format!("value for {prev}"),
                })
                .collect()
        }
        ValueCompletion::Pids => {
            let curr = curr.to_lowercase();

            process_completions()
                .into_iter()
                .filter(|(_, command, _)| command.to_lowercase().starts_with(&curr))
                .map(|(pid, command, cmdline)| Completion {
                    value: pid.clone(),
                    display: Some(command),
                    kind: CompletionKind::Pid,
                    type_label: "pid".to_string(),
                    description: format!("{pid}: {}", truncate_description(&cmdline)),
                })
                .collect()
        }
    }
}

const PID_DESCRIPTION_MAX: usize = 48;

fn truncate_description(text: &str) -> String {
    if text.chars().count() <= PID_DESCRIPTION_MAX {
        return text.to_string();
    }

    let mut truncated: String = text.chars().take(PID_DESCRIPTION_MAX).collect();
    truncated.push_str("...");
    truncated
}

#[cfg(target_os = "linux")]
fn process_completions() -> Vec<(String, String, String)> {
    use std::fs;

    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };

    let mut processes: Vec<(u32, String, String)> = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|pid| !pid.is_empty() && pid.chars().all(|ch| ch.is_ascii_digit()))
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };

        let raw = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let mut parts = raw
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned());

        let command = parts.next().unwrap_or_default();
        let cmdline = if command.is_empty() {
            String::new()
        } else {
            std::iter::once(command.clone())
                .chain(parts)
                .collect::<Vec<_>>()
                .join(" ")
        };

        let (command, cmdline) = if command.is_empty() {
            let comm = fs::read_to_string(format!("/proc/{pid}/comm"))
                .map(|comm| comm.trim().to_string())
                .unwrap_or_default();
            (comm.clone(), comm)
        } else {
            (command, cmdline)
        };

        processes.push((pid, command, cmdline));
    }

    processes.sort_by_key(|(pid, _, _)| *pid);
    processes
        .into_iter()
        .map(|(pid, command, cmdline)| (pid.to_string(), command, cmdline))
        .collect()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_completions() -> Vec<(String, String, String)> {
    use std::process::Command;

    let Ok(output) = Command::new("ps").args(["-eo", "pid=,command="]).output() else {
        return Vec::new();
    };

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let (pid, rest) = line.split_once(char::is_whitespace)?;
            let rest = rest.trim();
            let command = rest.split_whitespace().next().unwrap_or("").to_string();
            Some((pid.to_string(), command, rest.to_string()))
        })
        .collect()
}

#[cfg(not(unix))]
fn process_completions() -> Vec<(String, String, String)> {
    Vec::new()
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
                display: None,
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
                display: None,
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
                display: None,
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
                display: None,
                kind: CompletionKind::Optional,
                type_label,
                description,
            });
        }
    }
}

fn push_help_completions(
    help: &HelpFlagSpec,
    curr: &str,
    long_opts: &mut Vec<Completion>,
    short_opts: &mut Vec<Completion>,
) {
    let description = help.text.clone();

    if let Some(long) = &help.long {
        let value = format!("--{long}");
        if should_emit_long(curr) && value.starts_with(curr) {
            long_opts.push(Completion {
                value,
                display: None,
                kind: CompletionKind::Optional,
                type_label: "flag".to_string(),
                description: description.clone(),
            });
        }
    }

    if let Some(short) = help.short {
        let value = format!("-{short}");
        if should_emit_short(curr) && value.starts_with(curr) {
            short_opts.push(Completion {
                value,
                display: None,
                kind: CompletionKind::Optional,
                type_label: "flag".to_string(),
                description,
            });
        }
    }
}

fn help_completions(help: &HelpFlagSpec, curr: &str) -> Vec<Completion> {
    let mut long_opts = Vec::new();
    let mut short_opts = Vec::new();
    push_help_completions(help, curr, &mut long_opts, &mut short_opts);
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
    use crate::help_spec::{OptionSpec, SubcommandSpec, SwitchArgSpec, SwitchSpec};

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

    fn builtin_help() -> HelpFlagSpec {
        HelpFlagSpec {
            short: Some('h'),
            long: Some("help".to_string()),
            ident: None,
            text: "Show this help message and exit".to_string(),
        }
    }

    fn root_with_subcommands() -> HelpSpec {
        HelpSpec {
            program: "wayshot".to_string(),
            subcommand_required: true,
            help: Some(builtin_help()),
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
            help: Some(builtin_help()),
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
    fn truncates_pid_descriptions() {
        assert_eq!(truncate_description("short"), "short");

        let long = "x".repeat(60);
        assert_eq!(
            truncate_description(&long),
            format!("{}...", "x".repeat(48))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn completes_pids() {
        let pid = std::process::id().to_string();
        let processes = process_completions();
        let (_, command, _) = processes
            .iter()
            .find(|(process_pid, _, _)| *process_pid == pid)
            .expect("current process should be listed");

        let completions = complete_values(
            &option("pid", "pid", ValueCompletion::Pids),
            "--pid",
            command,
        );

        let completion = completions
            .iter()
            .find(|completion| completion.value == pid)
            .expect("current process should be completed");

        assert_eq!(completion.kind, CompletionKind::Pid);
        assert!(
            completion
                .display
                .as_deref()
                .is_some_and(|display| !display.is_empty())
        );
        assert!(completion.description.starts_with(&format!("{pid}: ")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pid_display_is_command_without_args() {
        let pid = std::process::id().to_string();
        let processes = process_completions();
        let (_, command, cmdline) = processes
            .iter()
            .find(|(process_pid, _, _)| *process_pid == pid)
            .expect("current process should be listed");

        assert!(!command.is_empty());
        assert!(cmdline.starts_with(command));
    }

    #[test]
    fn pid_options_use_process_completion() {
        let spec = r#"{
            meta { name: "demo" }
            let p/pid :pid "1" => PID "Process id"
        }"#;

        with_parsed(spec, |command| {
            let help_spec = HelpSpec::from_command(command);
            assert_eq!(help_spec.options[0].value_completion, ValueCompletion::Pids);
        });
    }

    fn switch_spec() -> HelpSpec {
        HelpSpec {
            program: "demo".to_string(),
            switches: vec![SwitchSpec {
                name: Some("mode".to_string()),
                label: Some("MODE".to_string()),
                required: false,
                args: vec![
                    SwitchArgSpec {
                        short: Some('a'),
                        long: Some("analize".to_string()),
                        desc: Some("Analize DB".to_string()),
                    },
                    SwitchArgSpec {
                        short: Some('d'),
                        long: Some("dump".to_string()),
                        desc: Some("Dump DB".to_string()),
                    },
                ],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn shows_switch_variants_before_selection() {
        let completions = complete(&switch_spec(), &[String::new()]);
        let values: Vec<&str> = completions.iter().map(|c| c.value.as_str()).collect();

        assert!(values.contains(&"--analize"));
        assert!(values.contains(&"--dump"));
    }

    #[test]
    fn hides_switch_siblings_after_selection() {
        let completions = complete(&switch_spec(), &["--analize".to_string(), String::new()]);
        let values: Vec<&str> = completions.iter().map(|c| c.value.as_str()).collect();

        assert!(!values.contains(&"--analize"));
        assert!(!values.contains(&"--dump"));
        assert!(!values.contains(&"-a"));
        assert!(!values.contains(&"-d"));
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

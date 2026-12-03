use barg::command::Command;
use barg::completion::{complete, to_nu_json, to_tsv};
use barg::emitter::{Format, emit};
use barg::help::{HelpConfig, missing_subcommand_error, render_help};
use barg::help_spec::{HelpSpec, ShapeSpec, SubcommandSpec};
use barg::hydrate::hydrate;
use barg::parser::{Parser, Source};
use barg::types::StringPool;
use memmap2::Mmap;
use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::process::ExitCode;

enum Mode {
    Run(Format),
    Comp(CompFormat),
}

enum CompFormat {
    Tsv,
    Nu,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        eprintln!("Usage: barg [run:<fmt>|comp:<fmt>] <file|-> [args...]");
        eprintln!("       barg help [run|comp|help]");
        return Ok(ExitCode::FAILURE);
    }

    if args[1] == "help" {
        let config = HelpConfig {
            program: "barg".to_string(),
            color: env::var_os("NO_COLOR").is_none(),
        };
        let spec = cli_help_spec();
        let path: Vec<&str> = match args.get(2).map(String::as_str) {
            Some("run") => vec!["run"],
            Some("comp") => vec!["comp"],
            Some("help") => vec!["help"],
            _ => Vec::new(),
        };

        print!("{}", render_help(&spec, &path, &config)?);
        return Ok(ExitCode::SUCCESS);
    }

    let (mode, spec_index) = parse_mode(&args[1])?;

    if spec_index >= args.len() {
        eprintln!("Usage: barg [run:<fmt>|comp:<fmt>] <file|-> [args...]");
        eprintln!("       barg help [run|comp|help]");
        return Ok(ExitCode::FAILURE);
    }

    let spec_path = &args[spec_index];
    let user_args = &args[spec_index + 1..];

    let source_name = if spec_path == "-" {
        "<stdin>"
    } else {
        spec_path.as_str()
    };

    let source = if spec_path == "-" {
        let mut input = String::new();
        io::stdin().read_to_string(&mut input)?;
        Source::from_string(input)
    } else {
        let file = File::open(spec_path)?;
        let mmap = unsafe { Mmap::map(&file)? };
        Source::from_mmap(mmap)?
    };

    let pool = StringPool::new(1 * 1024);
    let parser = Parser::from_source(source, &pool).with_name(source_name);
    let command = Command::new(None).parse(&parser)?;

    // The help renderer only needs the flat `HelpSpec`, not the AST. A compiled
    // artifact would decode this from its help section instead.
    let help_spec = HelpSpec::from_command(&command);

    match mode {
        Mode::Comp(format) => {
            let completions = complete(&help_spec, user_args);

            match format {
                CompFormat::Tsv => print!("{}", to_tsv(&completions)),
                CompFormat::Nu => print!("{}", to_nu_json(&completions)),
            }

            Ok(ExitCode::SUCCESS)
        }
        Mode::Run(format) => {
            let config = HelpConfig {
                program: help_spec.program.clone(),
                color: env::var_os("NO_COLOR").is_none(),
            };

            let path = resolve_path(&help_spec, user_args);
            let wants_help = user_args.iter().any(|arg| arg == "-h" || arg == "--help");

            if wants_help && help_spec.help_enabled {
                print!("{}", render_help(&help_spec, &path, &config)?);
                return Ok(ExitCode::SUCCESS);
            }

            if path.is_empty() && help_spec.subcommand_required && !help_spec.subcommands.is_empty()
            {
                eprintln!("{}", missing_subcommand_error(&help_spec, &config));
                return Ok(ExitCode::FAILURE);
            }

            let result = hydrate(&command, user_args)?;
            print!("{}", emit(format, &result));

            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Help for the `barg` CLI itself, rendered with the same `HelpSpec` engine.
fn cli_help_spec() -> HelpSpec {
    HelpSpec {
        program: "barg".to_string(),
        summary: Some(
            "DSL/VM based argument parser, help generator, and completion engine".to_string(),
        ),
        help_enabled: false,
        subcommand_required: true,
        subcommands: vec![
            SubcommandSpec {
                name: "run".to_string(),
                help: HelpSpec {
                    summary: Some(
                        "Parse args and emit results (bash3, bash4, python3, json)".to_string(),
                    ),
                    shape: Some(ShapeSpec {
                        fixed: vec!["file".to_string()],
                        variadic: Some("cmd".to_string()),
                    }),
                    epilog: Some(
                        "{acc}Examples{r}:\n  {cmd}barg{r} run:json spec.barg build --release\n  {cmd}barg{r} run:bash3 spec.barg deploy --github --token \"$TOKEN\"\n  {cmd}barg{r} run:python3 spec.barg build --jobs 8"
                            .to_string(),
                    ),
                    ..Default::default()
                },
            },
            SubcommandSpec {
                name: "comp".to_string(),
                help: HelpSpec {
                    summary: Some("Emit shell completions (tsv, nu)".to_string()),
                    shape: Some(ShapeSpec {
                        fixed: vec!["file".to_string()],
                        variadic: Some("cmd".to_string()),
                    }),
                    epilog: Some(
                        "{acc}Examples{r}:\n  {cmd}barg{r} comp:tsv spec.barg build --\n  {cmd}barg{r} comp:nu spec.barg"
                            .to_string(),
                    ),
                    ..Default::default()
                },
            },
            SubcommandSpec {
                name: "help".to_string(),
                help: HelpSpec {
                    summary: Some("Show this help message".to_string()),
                    epilog: Some(
                        "{acc}Examples{r}:\n  {cmd}barg{r} help\n  {cmd}barg{r} help run\n  {cmd}barg{r} help comp"
                            .to_string(),
                    ),
                    ..Default::default()
                },
            },
        ],
        epilog: Some(
            "{acc}Examples{r}:\n  {cmd}barg{r} run:json spec.barg build --release\n  {cmd}barg{r} comp:tsv spec.barg build --"
                .to_string(),
        ),
        ..Default::default()
    }
}

/// Parse the leading `run:<fmt>` / `comp:<fmt>` subcommand.
///
/// Anything else is treated as the spec path with `run:json` as the default.
fn parse_mode(arg: &str) -> Result<(Mode, usize), Box<dyn std::error::Error>> {
    if let Some(format) = arg.strip_prefix("run:") {
        let format = if format.is_empty() {
            Format::Json
        } else {
            Format::parse(format)?
        };

        Ok((Mode::Run(format), 2))
    } else if let Some(format) = arg.strip_prefix("comp:") {
        let format = match format {
            "" | "tsv" | "tsvcomp" => CompFormat::Tsv,
            "nu" | "nucomp" => CompFormat::Nu,
            _ => return Err(format!("unknown completion format: {format}").into()),
        };

        Ok((Mode::Comp(format), 2))
    } else {
        Ok((Mode::Run(Format::Json), 1))
    }
}

/// Walk the leading subcommand chain from `args`. Commands stack at the left
/// of options, so the chain stops at the first flag or non-subcommand token.
fn resolve_path<'a>(root: &'a HelpSpec, args: &'a [String]) -> Vec<&'a str> {
    let mut path = Vec::new();
    let mut current = root;

    for arg in args {
        if arg.starts_with('-') {
            break;
        }

        if let Some(subcommand) = current
            .subcommands
            .iter()
            .find(|subcommand| subcommand.name == *arg)
        {
            path.push(subcommand.name.as_str());
            current = &subcommand.help;
        } else {
            break;
        }
    }

    path
}

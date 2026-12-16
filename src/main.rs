use barg::command::Command;
use barg::completion::{complete, to_nu_json, to_tsv};
use barg::emitter::{Format, Value as EmitterValue, emit};
use barg::help::{
    HelpConfig, colorize, command_path, escape_braces, render_help, resolve_path, spec_at,
    usage_line,
};
use barg::help_spec::{HelpFlagSpec, HelpSpec, ShapeSpec, SubcommandSpec};
use barg::hydrate::{HydrateError, hydrate};
use barg::parser::{ParseError, Parser, Source};
use barg::report::{self, RenderConfig};
use barg::types::StringPool;

use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::ExitCode;

enum Mode {
    Run(Format),
    Comp(CompFormat),
}

#[derive(Clone, Copy)]
enum CompFormat {
    Tsv,
    Nu,
}

fn main() -> ExitCode {
    let config = RenderConfig::from_env();
    let program = cli_program_name();

    match run(&config) {
        Ok(code) => code,
        Err(err) => {
            if report::emit_schema_error(&*err, &config.palette) {
                ExitCode::FAILURE
            } else if let Some(runtime) = err.downcast_ref::<report::RuntimeError>() {
                runtime.emit(&config.palette);
                ExitCode::from(2)
            } else {
                report::emit_error(&*err, &program, &config.palette);
                ExitCode::FAILURE
            }
        }
    }
}

fn cli_program_name() -> String {
    env::args_os()
        .next()
        .and_then(|arg| {
            Path::new(&arg)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "barg".to_string())
}

fn run(config: &RenderConfig) -> Result<ExitCode, Box<dyn std::error::Error>> {
    // `env::args()` panics on non-UTF-8 argv as barg error
    let mut args: Vec<String> = Vec::new();
    for (index, arg) in env::args_os().enumerate() {
        match arg.into_string() {
            Ok(arg) => args.push(arg),
            Err(_) => {
                return Err(Box::new(report::Diagnostic::error(
                    "barg",
                    "Invalid argument",
                    format!("argument {index} is not valid UTF-8"),
                )));
            }
        }
    }

    if args.len() < 2 {
        print_usage(config);
        return Ok(ExitCode::FAILURE);
    }

    if args[1] == "help" {
        return help_mode(&args, config);
    }

    if args[1] == "-h" || args[1] == "--help" {
        let help_config = HelpConfig {
            program: "barg".to_string(),
            color: config.color,
        };

        print!("{}", render_help(&cli_help_spec(), &[], &help_config)?);
        return Ok(ExitCode::SUCCESS);
    }

    if args[1] == "version" {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    }
    let (mode, spec_index) = parse_mode(&args[1])?;

    if spec_index >= args.len() {
        print_usage(config);
        return Ok(ExitCode::FAILURE);
    }

    let spec_path = &args[spec_index];
    let user_args = &args[spec_index + 1..];
    // posix everything after the first `--` is positional
    let split = user_args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(user_args.len());
    let parse_args = &user_args[..split];

    let source = load_source(spec_path)?;
    let pool = StringPool::new(1 * 1024);
    let parser = Parser::from_source(source, &pool).with_name(source_name(spec_path));
    let command = Command::new(None).parse(&parser)?;

    if let Err(errors) = command.validate(source_name(spec_path)) {
        for error in errors {
            report::emit_schema_error(&error, &config.palette);
        }
        return Ok(ExitCode::FAILURE);
    }

    // The help renderer only needs the flat `HelpSpec`, not the AST.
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
            let help_config = HelpConfig {
                program: help_spec.program.clone(),
                color: config.color,
            };

            let (path, next_index) = resolve_path(&help_spec, parse_args);
            let current_spec = spec_at(&help_spec, &path);
            let command_path = command_path(&help_spec.program, &path);
            let help_flag = current_spec.help.as_ref();
            let wants_help = help_flag.is_some_and(|help| {
                parse_args.iter().any(|arg| {
                    help.short.is_some_and(|short| arg == &format!("-{short}"))
                        || help
                            .long
                            .as_ref()
                            .is_some_and(|long| arg == &format!("--{long}"))
                })
            });

            if wants_help && help_flag.is_some_and(|help| help.ident.is_none()) {
                print!("{}", render_help(&help_spec, &path, &help_config)?);
                return Ok(ExitCode::SUCCESS);
            }

            if current_spec.subcommand_required && !current_spec.subcommands.is_empty() {
                let next = parse_args.get(next_index);

                if let Some(token) = next.filter(|arg| !arg.starts_with('-')) {
                    let candidates: Vec<String> = current_spec
                        .subcommands
                        .iter()
                        .map(|subcommand| subcommand.name.clone())
                        .collect();
                    let suggestion = report::closest(token, &candidates);

                    report::RuntimeError {
                        message: format!("unrecognized subcommand '{token}'"),
                        detail: None,
                        tip: suggestion.map(|suggestion| {
                            format!("a similar subcommand exists: '{suggestion}'")
                        }),
                        usage: Some(usage_line(current_spec, &help_spec.program, &path)),
                        hint: report::help_hint(current_spec, &command_path),
                    }
                    .emit(&config.palette);
                    return Ok(ExitCode::from(2));
                }

                report::RuntimeError {
                    message: "missing subcommand".to_string(),
                    detail: None,
                    tip: None,
                    usage: Some(usage_line(current_spec, &help_spec.program, &path)),
                    hint: report::commands_hint(current_spec, &command_path),
                }
                .emit(&config.palette);
                return Ok(ExitCode::from(2));
            }

            let mut hydrate_args: Vec<String> = parse_args.to_vec();
            if let Some(help) = help_flag.filter(|help| wants_help && help.ident.is_some()) {
                hydrate_args.retain(|arg| {
                    !(help.short.is_some_and(|short| arg == &format!("-{short}"))
                        || help
                            .long
                            .as_ref()
                            .is_some_and(|long| arg == &format!("--{long}")))
                });
            }

            // Re-attach the terminator and tail; `hydrate` treats it as spare args.
            hydrate_args.extend_from_slice(&user_args[split..]);

            let mut result = match hydrate(&command, &hydrate_args) {
                Ok(result) => result,
                Err(HydrateError::UnknownType(name)) => {
                    let text = format!(
                        "{{err}}error:{{r}} unknown type '{}'\n{{acc}}help:{{r}} define it with `def {}: ...`",
                        escape_braces(&name),
                        escape_braces(&name)
                    );
                    eprintln!("{}", colorize(&text, &config.palette));
                    return Ok(ExitCode::FAILURE);
                }
                Err(error) => {
                    report::runtime_error_from_hydrate(
                        &error,
                        current_spec,
                        &help_spec.program,
                        &path,
                    )
                    .emit(&config.palette);
                    return Ok(ExitCode::from(2));
                }
            };

            if wants_help && let Some(ident) = help_flag.and_then(|help| help.ident.as_ref()) {
                result.insert(ident.clone(), EmitterValue::Scalar("true".to_string()));
            }

            print!("{}", emit(format, &result));

            Ok(ExitCode::SUCCESS)
        }
    }
}

fn help_mode(
    args: &[String],
    config: &RenderConfig,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let help_config = HelpConfig {
        program: "barg".to_string(),
        color: config.color,
    };
    let spec = cli_help_spec();
    let path: Vec<&str> = match args.get(2).map(String::as_str) {
        Some("run") => vec!["run"],
        Some("comp") => vec!["comp"],
        Some("version") => vec!["version"],
        Some("help") => vec!["help"],
        _ => Vec::new(),
    };

    print!("{}", render_help(&spec, &path, &help_config)?);
    Ok(ExitCode::SUCCESS)
}

fn print_usage(config: &RenderConfig) {
    let text = "{err}Usage:{r} barg [run:<fmt>|comp:<fmt>] <file|-> [args...]\n       barg version\n       barg help [run|comp|version|help]\n       barg -h | --help";
    eprintln!("{}", colorize(text, &config.palette));
}

fn load_source(spec_path: &str) -> Result<Source, Box<dyn std::error::Error>> {
    if spec_path == "-" {
        let mut bytes = Vec::new();
        io::stdin().read_to_end(&mut bytes)?;
        let text = std::str::from_utf8(&bytes).map_err(|error| {
            let offset = error.valid_up_to();
            let line = 1 + bytes[..offset]
                .iter()
                .filter(|&&byte| byte == b'\n')
                .count();
            Box::new(ParseError {
                source: "<stdin>".to_string(),
                line,
                message: format!("invalid UTF-8 at byte {offset}"),
                help: Some("the schema must be valid UTF-8".to_string()),
                raw: false,
            }) as Box<dyn std::error::Error>
        })?;
        return Ok(Source::from_string(text.to_string()));
    }

    let mut file = File::open(spec_path).map_err(|error| {
        Box::new(
            report::Diagnostic::error(
                "barg",
                "Cannot open schema",
                format!("{}: {error}", escape_braces(spec_path)),
            )
            .with_help("check that the path exists and is readable"),
        ) as Box<dyn std::error::Error>
    })?;

    let mut input = String::new();
    match file.read_to_string(&mut input) {
        Ok(_) => Ok(Source::from_string(input)),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            let bytes = std::fs::read(spec_path)?;
            let utf8_error = std::str::from_utf8(&bytes).unwrap_err();
            let offset = utf8_error.valid_up_to();
            let line = 1 + bytes[..offset]
                .iter()
                .filter(|&&byte| byte == b'\n')
                .count();
            Err(Box::new(ParseError {
                source: spec_path.to_string(),
                line,
                message: format!("invalid UTF-8 at byte {offset}"),
                help: Some("the schema must be valid UTF-8".to_string()),
                raw: false,
            }) as Box<dyn std::error::Error>)
        }
        Err(error) => Err(Box::new(report::Diagnostic::error(
            "barg",
            "Cannot read schema",
            format!("{}: {error}", escape_braces(spec_path)),
        )) as Box<dyn std::error::Error>),
    }
}

fn source_name(spec_path: &str) -> &str {
    if spec_path == "-" {
        "<stdin>"
    } else {
        spec_path
    }
}

/// Help for the `barg` CLI itself, rendered with the same `HelpSpec` engine.
fn cli_help_spec() -> HelpSpec {
    HelpSpec {
        program: "barg".to_string(),
        summary: Some(
            "DSL based argument parser, help generator, and completion engine".to_string(),
        ),
        shape: Some(ShapeSpec {
            fixed: vec![],
            variadic: Some("args".to_string()),
            ..Default::default()
        }),
        help: Some(HelpFlagSpec {
            short: Some('h'),
            long: Some("help".to_string()),
            ident: None,
            text: "Show this help message and exit".to_string(),
        }),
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
                        ..Default::default()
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
                        ..Default::default()
                    }),
                    epilog: Some(
                        "{acc}Examples{r}:\n  {cmd}barg{r} comp:tsv spec.barg build --\n  {cmd}barg{r} comp:nu spec.barg"
                            .to_string(),
                    ),
                    ..Default::default()
                },
            },
            SubcommandSpec {
                name: "version".to_string(),
                help: HelpSpec {
                    summary: Some("Show the barg version".to_string()),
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
            "{acc}Examples{r}:\n  {cmd}barg{r} run:json spec.barg build --release\n  {cmd}barg{r} comp:tsv spec.barg build --\n\n{acc}Note{r}: -h/--help are treated as help only when they are the file argument."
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
            Format::parse(format).map_err(|_| report::RuntimeError {
                message: format!("unknown output format '{format}'"),
                detail: Some("expected one of: bash3, bash4, python3, json".to_string()),
                tip: None,
                usage: None,
                hint: Some("For more information, try 'barg help'.".to_string()),
            })?
        };

        Ok((Mode::Run(format), 2))
    } else if let Some(format) = arg.strip_prefix("comp:") {
        let format = match format {
            "" => {
                return Err(Box::new(report::RuntimeError {
                    message: "expected a format for 'comp'".to_string(),
                    detail: Some("expected one of: tsv, nu".to_string()),
                    tip: None,
                    usage: None,
                    hint: Some("For more information, try 'barg help'.".to_string()),
                }));
            }
            "tsv" => CompFormat::Tsv,
            "nu" => CompFormat::Nu,
            other => {
                return Err(Box::new(report::RuntimeError {
                    message: format!("unknown completion format '{other}'"),
                    detail: Some("expected one of: tsv, nu".to_string()),
                    tip: None,
                    usage: None,
                    hint: Some("For more information, try 'barg help'.".to_string()),
                }));
            }
        };

        Ok((Mode::Comp(format), 2))
    } else if arg == "run" {
        Ok((Mode::Run(Format::Json), 2))
    } else if arg == "comp" {
        Err(Box::new(report::RuntimeError {
            message: "expected a format for 'comp'".to_string(),
            detail: Some("expected one of: tsv, nu".to_string()),
            tip: None,
            usage: None,
            hint: Some("For more information, try 'barg help'.".to_string()),
        }))
    } else {
        Ok((Mode::Run(Format::Json), 1))
    }
}

use barg::barg::{load_mmap, write as write_binary};
use barg::command::Command;
use barg::compile::compile;
use barg::completion::{complete, to_nu_json, to_tsv};
use barg::emitter::{Format, Value as EmitterValue, emit};
use barg::help::{HelpConfig, missing_subcommand_error, render_help};
use barg::help_spec::{HelpSpec, ShapeSpec, SubcommandSpec};
use barg::hydrate::hydrate;
use barg::parser::{Parser, Source};
use barg::types::StringPool;
use barg::vm::{CompactVM, Value as VmValue};
use memmap2::Mmap;
use std::collections::BTreeMap;
use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::process::ExitCode;

enum Mode {
    Run(Format),
    Comp(CompFormat),
    Exec(Format),
}

#[derive(Clone, Copy)]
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
        print_usage();
        return Ok(ExitCode::FAILURE);
    }

    if args[1] == "help" {
        return help_mode(&args);
    }

    if args[1] == "version" {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    }

    if args[1] == "compile" {
        return compile_mode(&args);
    }

    let (mode, spec_index) = parse_mode(&args[1])?;

    if spec_index >= args.len() {
        print_usage();
        return Ok(ExitCode::FAILURE);
    }

    let spec_path = &args[spec_index];
    let user_args = &args[spec_index + 1..];

    match &mode {
        Mode::Exec(format) => return exec_mode(*format, spec_path, user_args),
        Mode::Comp(format) if is_binary(spec_path) => {
            let spec = load_mmap(spec_path)?;
            let help_bytes = spec.help.ok_or("binary has no help section")?;
            let help_spec = HelpSpec::decode(help_bytes)?;
            let completions = complete(&help_spec, user_args);

            match format {
                CompFormat::Tsv => print!("{}", to_tsv(&completions)),
                CompFormat::Nu => print!("{}", to_nu_json(&completions)),
            }

            return Ok(ExitCode::SUCCESS);
        }
        Mode::Run(format) if is_binary(spec_path) => {
            return exec_mode(*format, spec_path, user_args);
        }
        _ => {}
    }

    let source = load_source(spec_path)?;
    let pool = StringPool::new(1 * 1024);
    let parser = Parser::from_source(source, &pool).with_name(source_name(spec_path));
    let command = Command::new(None).parse(&parser)?;

    if let Err(errors) = command.validate(source_name(spec_path)) {
        for error in errors {
            eprintln!("{error}");
        }
        return Ok(ExitCode::FAILURE);
    }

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
        Mode::Exec(_) => unreachable!(),
    }
}

fn compile_mode(args: &[String]) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if args.len() < 4 {
        eprintln!("Usage: barg compile <spec> <output>");
        return Ok(ExitCode::FAILURE);
    }

    let spec_path = &args[2];
    let output_path = &args[3];

    let source = load_source(spec_path)?;
    let pool = StringPool::new(1 * 1024);
    let parser = Parser::from_source(source, &pool).with_name(source_name(spec_path));
    let command = Command::new(None).parse(&parser)?;

    if let Err(errors) = command.validate(source_name(spec_path)) {
        for error in errors {
            eprintln!("{error}");
        }
        return Ok(ExitCode::FAILURE);
    }

    let compiled = compile(&command)?;

    write_binary(
        output_path,
        &compiled.strings,
        Some(&compiled.data),
        &compiled.bytecode,
        Some(&compiled.help),
    )?;

    Ok(ExitCode::SUCCESS)
}

fn exec_mode(
    format: Format,
    binary_path: &str,
    user_args: &[String],
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let spec = load_mmap(binary_path)?;
    let data = spec.data.unwrap_or(&[]);

    let help_spec = match spec.help {
        Some(help_bytes) => Some(HelpSpec::decode(help_bytes)?),
        None => None,
    };

    let path = match &help_spec {
        Some(help_spec) => resolve_path(help_spec, user_args),
        None => Vec::new(),
    };

    if let Some(help_spec) = &help_spec {
        let config = HelpConfig {
            program: help_spec.program.clone(),
            color: env::var_os("NO_COLOR").is_none(),
        };
        let wants_help = user_args.iter().any(|arg| arg == "-h" || arg == "--help");

        if wants_help && help_spec.help_enabled {
            print!("{}", render_help(help_spec, &path, &config)?);
            return Ok(ExitCode::SUCCESS);
        }

        if path.is_empty() && help_spec.subcommand_required && !help_spec.subcommands.is_empty() {
            eprintln!("{}", missing_subcommand_error(help_spec, &config));
            return Ok(ExitCode::FAILURE);
        }
    }

    // The VM treats argv[0] as the program name.
    let mut argv: Vec<&str> = Vec::with_capacity(user_args.len() + 1);
    argv.push(binary_path);
    argv.extend(user_args.iter().map(String::as_str));

    let mut vm = CompactVM::new(spec.strings, data, spec.bytecode);
    let output = vm.run(&argv)?;

    let mut result = BTreeMap::new();

    for (name, value) in output {
        let value = match value {
            VmValue::None => continue,
            VmValue::U64(value) => EmitterValue::Scalar(value.to_string()),
            VmValue::I32(value) => EmitterValue::Scalar(value.to_string()),
            VmValue::Str(value) => EmitterValue::Scalar(value.to_string()),
            VmValue::Bool(value) => EmitterValue::Scalar(value.to_string()),
        };

        result.insert(name.to_string(), value);
    }

    if let Some(help_spec) = &help_spec {
        let mut command_path = vec![help_spec.program.clone()];
        command_path.extend(path.iter().map(|segment| segment.to_string()));
        result.insert(
            "BARG_COMMAND".to_string(),
            EmitterValue::Array(command_path),
        );
    }

    print!("{}", emit(format, &result));
    Ok(ExitCode::SUCCESS)
}

fn help_mode(args: &[String]) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let config = HelpConfig {
        program: "barg".to_string(),
        color: env::var_os("NO_COLOR").is_none(),
    };
    let spec = cli_help_spec();
    let path: Vec<&str> = match args.get(2).map(String::as_str) {
        Some("run") => vec!["run"],
        Some("comp") => vec!["comp"],
        Some("compile") => vec!["compile"],
        Some("exec") => vec!["exec"],
        Some("version") => vec!["version"],
        Some("help") => vec!["help"],
        _ => Vec::new(),
    };

    print!("{}", render_help(&spec, &path, &config)?);
    Ok(ExitCode::SUCCESS)
}

fn print_usage() {
    eprintln!("Usage: barg [run:<fmt>|comp:<fmt>|exec:<fmt>] <file|-> [args...]");
    eprintln!("       barg compile <spec> <output>");
    eprintln!("       barg version");
    eprintln!("       barg help [run|comp|compile|exec|version|help]");
}

fn is_binary(path: &str) -> bool {
    if path == "-" {
        return false;
    }

    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut magic = [0u8; 4];

    file.read_exact(&mut magic).is_ok() && &magic == b"barg"
}

fn load_source(spec_path: &str) -> Result<Source, Box<dyn std::error::Error>> {
    if spec_path == "-" {
        let mut input = String::new();
        io::stdin().read_to_string(&mut input)?;
        Ok(Source::from_string(input))
    } else {
        let file = File::open(spec_path)?;
        let mmap = unsafe { Mmap::map(&file)? };
        Ok(Source::from_mmap(mmap)?)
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
            "DSL/VM based argument parser, help generator, and completion engine".to_string(),
        ),
        shape: Some(ShapeSpec {
            fixed: vec![],
            variadic: Some("args".to_string()),
            ..Default::default()
        }),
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
                name: "compile".to_string(),
                help: HelpSpec {
                    summary: Some("Compile a schema to a binary".to_string()),
                    shape: Some(ShapeSpec {
                        fixed: vec!["file".to_string(), "output".to_string()],
                        variadic: None,
                        ..Default::default()
                    }),
                    epilog: Some(
                        "{acc}Examples{r}:\n  {cmd}barg{r} compile spec.barg spec.bin"
                            .to_string(),
                    ),
                    ..Default::default()
                },
            },
            SubcommandSpec {
                name: "exec".to_string(),
                help: HelpSpec {
                    summary: Some(
                        "Run a compiled binary (bash3, bash4, python3, json)".to_string(),
                    ),
                    shape: Some(ShapeSpec {
                        fixed: vec!["file".to_string()],
                        variadic: Some("cmd".to_string()),
                        ..Default::default()
                    }),
                    epilog: Some(
                        "{acc}Examples{r}:\n  {cmd}barg{r} exec:json spec.bin build --release"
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
            "{acc}Examples{r}:\n  {cmd}barg{r} run:json spec.barg build --release\n  {cmd}barg{r} comp:tsv spec.barg build --"
                .to_string(),
        ),
        ..Default::default()
    }
}

/// Parse the leading `run:<fmt>` / `comp:<fmt>` / `exec:<fmt>` subcommand.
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
    } else if let Some(format) = arg.strip_prefix("exec:") {
        let format = if format.is_empty() {
            Format::Json
        } else {
            Format::parse(format)?
        };

        Ok((Mode::Exec(format), 2))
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

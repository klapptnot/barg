use barg::command::Command;
use barg::completion::{complete, to_nu_json, to_tsv};
use barg::help::{HelpConfig, missing_subcommand_error, render_help};
use barg::help_spec::HelpSpec;
use barg::parser::Parser;
use barg::types::StringPool;
use std::env;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::process::ExitCode;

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
        eprintln!("Usage: barg [file|-] [args...]");
        return Ok(ExitCode::FAILURE);
    }

    let input_fd: Box<dyn Read> = if args[1] != "-" {
        Box::new(File::open(&args[1])?)
    } else {
        Box::new(io::stdin())
    };

    let reader = BufReader::new(input_fd);
    let pool = StringPool::new(1 * 1024);
    let parser = Parser::new(reader, &pool);
    let command = Command::new(None).parse(&parser)?;

    // The help renderer only needs the flat `HelpSpec`, not the AST. A compiled
    // artifact would decode this from its help section instead.
    let help_spec = HelpSpec::from_command(&command);

    // Completion modes: `barg <spec> @tsvcomp <prog> <args...>`.
    if args.len() >= 3 && (args[2] == "@tsvcomp" || args[2] == "@nucomp") {
        let mode = args[2].as_str();
        let completion_args = if args.len() > 4 { &args[4..] } else { &[] };
        let completions = complete(&help_spec, completion_args);

        match mode {
            "@tsvcomp" => print!("{}", to_tsv(&completions)),
            "@nucomp" => print!("{}", to_nu_json(&completions)),
            _ => unreachable!(),
        }

        return Ok(ExitCode::SUCCESS);
    }

    let user_args = &args[2..];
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

    if path.is_empty() && help_spec.subcommand_required && !help_spec.subcommands.is_empty() {
        eprintln!("{}", missing_subcommand_error(&help_spec, &config));
        return Ok(ExitCode::FAILURE);
    }

    // No help requested and no missing subcommand: keep the debug dump for now.
    println!("{command:?}\n\n{pool:?}");

    Ok(ExitCode::SUCCESS)
}

/// Walk the leading subcommand chain from `args`, ignoring flags and values.
fn resolve_path<'a>(root: &'a HelpSpec, args: &'a [String]) -> Vec<&'a str> {
    let mut path = Vec::new();
    let mut current = root;

    for arg in args {
        if arg.starts_with('-') {
            continue;
        }

        if let Some(subcommand) = current
            .subcommands
            .iter()
            .find(|subcommand| subcommand.name == *arg)
        {
            path.push(subcommand.name.as_str());
            current = &subcommand.help;
        }
    }

    path
}

use barg::command::Command;
use barg::parser::Parser;
use barg::types::StringPool;
use std::env;
use std::fs::File;
use std::io::{self, BufReader, Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        return Err("Usage: barg [file|-]\n".into());
    }

    let input_fd: Box<dyn Read> = if args[1] != "-" {
        Box::new(File::open(&args[1])?)
    } else {
        Box::new(io::stdin())
    };

    let reader = BufReader::new(input_fd);
    let pool = StringPool::new(1 * 1024);
    let mut parser = Parser::new(reader, &pool);

    let command = Command::new(None).parse(&mut parser)?;

    println!("{command:#?}\n\n{pool:?}");

    // let user_argv = if args.len() > 2 { &args[2..] } else { &[] };
    // recurse type, need to be nested for tables in supporte langs
    // let var_hm = command.hydrate(user_argv)?;

    // let mut stdout = io::stdout();
    // emitter::emit(&mut stdout, &var_hm)?;

    Ok(())
}

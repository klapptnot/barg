//! Bash loadable builtin that parses a schema and sets the result variables.
//!
//! The first argument is either an inline schema string or a schema file:
//!
//! ```sh
//! wayshot() { barg "$BARG_SCHEMA" "${@}"; }
//! wayshot() { barg spec.barg "${@}"; }
//! ```
//!
//! `comp:tsv` / `comp:nu` emit completions, while a plain invocation parses
//! the arguments and sets the variables in the current shell.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::Write;
use std::os::raw::c_char;
use std::ptr;

use memmap2::Mmap;

use barg::command::Command;
use barg::completion::{complete, to_nu_json, to_tsv};
use barg::emitter::{Format, Value, emit};
use barg::help::{HelpConfig, command_path, render_help, resolve_path, spec_at, usage_line};
use barg::help_spec::HelpSpec;
use barg::hydrate::hydrate;
use barg::parser::{Parser, Source};
use barg::report::{self, RenderConfig, RuntimeError};
use barg::types::StringPool;

#[repr(C)]
pub struct BashWord {
    pub val: *const c_char,
    pub flags: i32,
}

#[repr(C)]
pub struct BashWordList {
    pub next: *mut BashWordList,
    pub word: *mut BashWord,
}

#[repr(C)]
pub struct Builtin {
    pub name: *const c_char,
    pub function: extern "C" fn(*mut BashWordList) -> i32,
    pub flags: i32,
    pub long_doc: *const *const c_char,
    pub short_doc: *const c_char,
    pub handle: *mut std::ffi::c_void,
}

unsafe extern "C" {
    fn bind_variable(
        name: *const c_char,
        value: *const c_char,
        flags: i32,
    ) -> *mut std::ffi::c_void;
    fn bind_array_variable(
        name: *const c_char,
        index: i64,
        value: *const c_char,
        flags: i32,
    ) -> *mut std::ffi::c_void;
    fn bind_assoc_variable(
        name: *const c_char,
        key: *const c_char,
        value: *const c_char,
        flags: i32,
    ) -> *mut std::ffi::c_void;
    fn unbind_variable(name: *const c_char) -> i32;
    fn exit_shell(status: i32) -> !;
}

enum Mode {
    SetVars,
    CompTsv,
    CompNu,
    Run(Format),
}

fn word_ptrs(list: *mut BashWordList) -> Vec<*const c_char> {
    let mut ptrs = Vec::new();
    let mut current = list;

    unsafe {
        while !current.is_null() {
            let word = (*current).word;

            if !word.is_null() && !(*word).val.is_null() {
                ptrs.push((*word).val);
            }

            current = (*current).next;
        }
    }

    ptrs
}

fn set_scalar(name: &str, value: &str) {
    let c_name = CString::new(name).unwrap();
    let c_value = CString::new(value).unwrap();

    unsafe {
        bind_variable(c_name.as_ptr(), c_value.as_ptr(), 0);
    }
}

fn set_array(name: &str, values: &[String]) {
    let c_name = CString::new(name).unwrap();

    unsafe {
        unbind_variable(c_name.as_ptr());

        for (index, value) in values.iter().enumerate() {
            let c_value = CString::new(value.as_str()).unwrap();
            bind_array_variable(c_name.as_ptr(), index as i64, c_value.as_ptr(), 0);
        }
    }
}

fn set_assoc(name: &str, entries: &[(String, String)]) {
    let c_name = CString::new(name).unwrap();

    unsafe {
        unbind_variable(c_name.as_ptr());

        for (key, value) in entries {
            let c_key = CString::new(key.as_str()).unwrap();
            let c_value = CString::new(value.as_str()).unwrap();
            bind_assoc_variable(c_name.as_ptr(), c_key.as_ptr(), c_value.as_ptr(), 0);
        }
    }
}

fn set_variables(result: std::collections::BTreeMap<String, Value>) {
    for (name, value) in result {
        match value {
            Value::Scalar(value) => set_scalar(&name, &value),
            Value::Array(values) => set_array(&name, &values),
            Value::Assoc(entries) => set_assoc(&name, &entries),
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn barg_builtin(list: *mut BashWordList) -> i32 {
    let ptrs = word_ptrs(list);

    let Some(first_ptr) = ptrs.first().copied() else {
        eprintln!("barg: usage: barg <schema|spec.barg> [args...]");
        return 1;
    };

    let first = match unsafe { CStr::from_ptr(first_ptr) }.to_str() {
        Ok(first) => first,
        Err(_) => {
            eprintln!("barg: schema is not valid UTF-8");
            return 1;
        }
    };

    let user_args: Vec<String> = ptrs[1..]
        .iter()
        .map(|ptr| unsafe { CStr::from_ptr(*ptr).to_string_lossy().into_owned() })
        .collect();

    let is_inline = first.trim_start().starts_with('{');
    let source_name = if is_inline { "<schema>" } else { first };

    let source = if is_inline {
        // SAFETY: `first` points into the Bash word list, which outlives this call.
        unsafe { Source::from_borrowed(first) }
    } else {
        let file = match File::open(first) {
            Ok(file) => file,
            Err(error) => {
                eprintln!("barg: cannot open '{first}': {error}");
                return 1;
            }
        };

        let mmap = match unsafe { Mmap::map(&file) } {
            Ok(mmap) => mmap,
            Err(error) => {
                eprintln!("barg: cannot read '{first}': {error}");
                return 1;
            }
        };

        match Source::from_mmap(mmap) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("barg: invalid schema '{first}': {error}");
                return 1;
            }
        }
    };

    let pool = StringPool::new(1024);
    let parser = Parser::from_source(source, &pool).with_name(source_name);
    let command = match Command::new(None).parse(&parser) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };

    if let Err(errors) = command.validate(source_name) {
        for error in errors {
            eprintln!("{error}");
        }
        return 1;
    }

    let help_spec = HelpSpec::from_command(&command);

    let (mode, user_args) = match user_args.first().map(String::as_str) {
        Some("comp:tsv") => (Mode::CompTsv, &user_args[1..]),
        Some("comp:nu") => (Mode::CompNu, &user_args[1..]),
        Some("run:json") => (Mode::Run(Format::Json), &user_args[1..]),
        Some("run:python3") => (Mode::Run(Format::Python3), &user_args[1..]),
        Some("run:bash3") | Some("run:bash4") | Some("run:") => (Mode::SetVars, &user_args[1..]),
        _ => (Mode::SetVars, &user_args[..]),
    };

    match mode {
        Mode::CompTsv => {
            print!("{}", to_tsv(&complete(&help_spec, user_args)));
            let _ = std::io::stdout().flush();
            0
        }
        Mode::CompNu => {
            print!("{}", to_nu_json(&complete(&help_spec, user_args)));
            let _ = std::io::stdout().flush();
            0
        }
        Mode::Run(format) => {
            let result = match hydrate(&command, user_args) {
                Ok(result) => result,
                Err(error) => {
                    eprintln!("{error}");
                    return 1;
                }
            };

            print!("{}", emit(format, &result));
            let _ = std::io::stdout().flush();
            0
        }
        Mode::SetVars => {
            let config = RenderConfig::from_env();
            let (path, next_index) = resolve_path(&help_spec, user_args);
            let current_spec = spec_at(&help_spec, &path);
            let command_path = command_path(&help_spec.program, &path);

            let help_flag = current_spec.help.as_ref();
            let wants_help = help_flag.is_some_and(|help| {
                user_args.iter().any(|arg| {
                    help.short.is_some_and(|short| arg == &format!("-{short}"))
                        || help
                            .long
                            .as_ref()
                            .is_some_and(|long| arg == &format!("--{long}"))
                })
            });

            if wants_help && help_flag.is_some_and(|help| help.ident.is_none()) {
                let help_config = HelpConfig {
                    program: help_spec.program.clone(),
                    color: config.color,
                };

                match render_help(&help_spec, &path, &help_config) {
                    Ok(help) => {
                        print!("{help}");
                        let _ = std::io::stdout().flush();
                        unsafe { exit_shell(0) };
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        unsafe { exit_shell(1) };
                    }
                }
            }

            let mut hydrate_args: Vec<String> = user_args.to_vec();
            if let Some(help) = help_flag.filter(|help| wants_help && help.ident.is_some()) {
                hydrate_args.retain(|arg| {
                    !(help.short.is_some_and(|short| arg == &format!("-{short}"))
                        || help
                            .long
                            .as_ref()
                            .is_some_and(|long| arg == &format!("--{long}")))
                });
            }

            if current_spec.subcommand_required && !current_spec.subcommands.is_empty() {
                let next = user_args.get(next_index);

                if let Some(token) = next.filter(|arg| !arg.starts_with('-')) {
                    let candidates: Vec<String> = current_spec
                        .subcommands
                        .iter()
                        .map(|subcommand| subcommand.name.clone())
                        .collect();
                    let suggestion = report::closest(token, &candidates);

                    RuntimeError {
                        message: format!("unrecognized subcommand '{token}'"),
                        detail: None,
                        tip: suggestion.map(|suggestion| {
                            format!("a similar subcommand exists: '{suggestion}'")
                        }),
                        usage: Some(usage_line(current_spec, &help_spec.program, &path)),
                        hint: Some(format!(
                            "For more information, try '{command_path} --help'."
                        )),
                    }
                    .emit(&config.palette);
                    unsafe { exit_shell(2) };
                }

                RuntimeError {
                    message: "missing subcommand".to_string(),
                    detail: None,
                    tip: None,
                    usage: Some(usage_line(current_spec, &help_spec.program, &path)),
                    hint: Some(format!(
                        "For the list of commands, try '{command_path} --help'."
                    )),
                }
                .emit(&config.palette);
                unsafe { exit_shell(2) };
            }

            let result = match hydrate(&command, &hydrate_args) {
                Ok(result) => result,
                Err(error) => {
                    report::runtime_error_from_hydrate(
                        &error,
                        current_spec,
                        &help_spec.program,
                        &path,
                    )
                    .emit(&config.palette);
                    unsafe { exit_shell(2) };
                }
            };

            set_variables(result);

            if wants_help && let Some(ident) = help_flag.and_then(|help| help.ident.as_ref()) {
                set_scalar(ident, "true");
            }

            0
        }
    }
}

const LONG_DOC: [*const c_char; 2] = [
    c"barg: parse a schema string or file and set the result variables".as_ptr(),
    ptr::null(),
];
const SHORT_DOC: *const c_char =
    c"barg <schema|spec.barg> [comp:tsv|comp:nu|run:<fmt>] [args...]".as_ptr();

#[unsafe(no_mangle)]
pub static mut barg_struct: Builtin = Builtin {
    name: c"barg".as_ptr(),
    function: barg_builtin,
    flags: 1,
    long_doc: LONG_DOC.as_ptr(),
    short_doc: SHORT_DOC,
    handle: ptr::null_mut(),
};

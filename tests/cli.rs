use std::io::Write;
use std::process::{Command, Output, Stdio};

const SCHEMA: &str = r#"{
  meta {
    name: "demo"
    subcommand_required: true
  }
  def mm: "\w+" -> "(<<<{0}>>>)"
  pin let r/root-opt :mm "hey" => ROOT_OPT "Root option"
  command "build" {
    meta { summary: "Build" }
    let f/force :flag => FORCE "Force"
    let j/jobs :int "4" => JOBS "Jobs"
    set o/output :str => OUTPUT "Output"
  }
  command "deploy" {
    meta { summary: "Deploy" }
    set t/token :str => TOKEN "Token"
  }
}"#;

fn run_with(schema: &str, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_barg"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn barg");

    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(schema.as_bytes()).expect("write schema");
    drop(stdin);

    child.wait_with_output().expect("wait for barg")
}

fn run(args: &[&str]) -> Output {
    run_with(SCHEMA, args)
}

fn run_args(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_barg"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run barg")
}

fn assert_usage_error(output: Output, expected: &str) {
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "stdout should be empty");
    assert_eq!(String::from_utf8_lossy(&output.stderr), expected);
}

#[test]
fn missing_subcommand() {
    let output = run(&["run:json", "-"]);

    assert_usage_error(
        output,
        "error: missing subcommand\n\
         \n\
         Usage: demo COMMAND [OPTIONS]\n\
         \n\
         For the list of commands, try 'demo --help'.\n",
    );
}

#[test]
fn unknown_subcommand() {
    let output = run(&["run:json", "-", "buidl"]);

    assert_usage_error(
        output,
        "error: unrecognized subcommand 'buidl'\n\
         \x20 tip: a similar subcommand exists: 'build'\n\
         \n\
         Usage: demo COMMAND [OPTIONS]\n\
         \n\
         For more information, try 'demo --help'.\n",
    );
}

#[test]
fn unknown_flag() {
    let output = run(&["run:json", "-", "build", "--output", "out", "--forse"]);

    assert_usage_error(
        output,
        "error: unexpected argument '--forse' in 'demo build'\n\
         \x20 tip: a similar argument exists: '--force'\n\
         \n\
         Usage: demo build [OPTIONS]\n\
         \n\
         For more information, try 'demo build --help'.\n",
    );
}

#[test]
fn invalid_value() {
    let output = run(&[
        "run:json",
        "-",
        "build",
        "--output",
        "out",
        "--root-opt",
        "j-m",
    ]);

    assert_usage_error(
        output,
        "error: invalid value 'j-m' for '-r, --root-opt <mm>'\n\
         \x20 expected a match for /\\w+/\n\
         \n\
         Usage: demo build [OPTIONS]\n\
         \n\
         For more information, try 'demo build --help'.\n",
    );
}

#[test]
fn missing_required_option() {
    let output = run(&["run:json", "-", "deploy"]);

    assert_usage_error(
        output,
        "error: the following required option was not provided:\n\
         \x20 -t, --token <str>\n\
         \n\
         Usage: demo deploy [OPTIONS]\n\
         \n\
         For more information, try 'demo deploy --help'.\n",
    );
}

#[test]
fn missing_value() {
    let output = run(&["run:json", "-", "build", "--output"]);

    assert_usage_error(
        output,
        "error: a value is required for '-o, --output <str>' but none was supplied\n",
    );
}

#[test]
fn run_without_format_defaults_to_json() {
    let output = run(&["run", "-", "build", "--output", "out"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert!(String::from_utf8_lossy(&output.stdout).starts_with('{'));
}

#[test]
fn comp_without_format() {
    let output = run_args(&["comp"]);

    assert_usage_error(
        output,
        "error: expected a format for 'comp'\n\
         \x20 expected one of: tsv, nu\n\
         \n\
         For more information, try 'barg help'.\n",
    );
}

#[test]
fn comp_empty_format() {
    let output = run_args(&["comp:", "-"]);

    assert_usage_error(
        output,
        "error: expected a format for 'comp'\n\
         \x20 expected one of: tsv, nu\n\
         \n\
         For more information, try 'barg help'.\n",
    );
}

#[test]
fn run_empty_format_defaults_to_json() {
    let output = run(&["run:", "-", "build", "--output", "out"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert!(String::from_utf8_lossy(&output.stdout).starts_with('{'));
}

const SWITCH_SCHEMA: &str = r#"{
  meta { name: "spec" }
  command "build" {
    meta { summary: "Build" }
    set switch "profile" => BUILD_PROFILE {
      d/debug: "debug" "Compile without optimizations"
      r/release: "release" "Compile with full optimizations"
      p/profiling: "profiling" "Compile with debug symbols and light optimization"
    }
  }
}"#;

const HELP_PASSTHROUGH_SCHEMA: &str = r#"{
  meta { name: "demo" }
  command "x" {
    help -
    let help :flag => HELP "Custom help"
  }
}"#;

const HELP_DISABLED_SCHEMA: &str = r#"{
  meta { name: "demo" }
  command "x" {
    help -
    let v/verbose :flag => V "Verbose"
  }
}"#;

#[test]
fn missing_switch() {
    let output = run_with(SWITCH_SCHEMA, &["run:json", "-", "build"]);

    assert_usage_error(
        output,
        "error: one of the 'profile' options is required\n\
         \x20 -d, --debug       Compile without optimizations\n\
         \x20 -r, --release     Compile with full optimizations\n\
         \x20 -p, --profiling   Compile with debug symbols and light optimization\n\
         \n\
         Usage: spec build <-d|-r|-p> [OPTIONS]\n\
         \n\
         For more information, try 'spec build --help'.\n",
    );
}

#[test]
fn conflicting_switch() {
    let output = run_with(SWITCH_SCHEMA, &["run:json", "-", "build", "-d", "-r"]);

    assert_usage_error(
        output,
        "error: '-d, --debug' cannot be used with '-r, --release'\n",
    );
}

#[test]
fn help_disabled_passes_help_through() {
    let output = run_with(HELP_PASSTHROUGH_SCHEMA, &["run:json", "-", "x", "--help"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"BARG_COMMAND\":[\"demo\",\"x\"],\"HELP\":\"true\"}"
    );
}

#[test]
fn help_disabled_hides_help_completion() {
    let output = run_with(HELP_DISABLED_SCHEMA, &["comp:tsv", "-", "x", "--"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("--help"));
}

#[test]
fn global_flag_before_subcommand() {
    let output = run(&[
        "run:json",
        "-",
        "--root-opt",
        "jm",
        "build",
        "--output",
        "out",
    ]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("\"BARG_COMMAND\":[\"demo\",\"build\"]"));
    assert!(stdout.contains("\"ROOT_OPT\":\"(<<<jm>>>)\""));
}

#[test]
fn unknown_global_flag_before_subcommand() {
    let output = run(&["run:json", "-", "--nope", "build", "--output", "out"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing subcommand"));
}

#[test]
fn cli_help_flags() {
    for flag in ["-h", "--help"] {
        let output = run_args(&[flag]);

        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("barg: DSL based argument parser")
        );
    }
}

#[test]
fn unknown_completion_format() {
    let output = run_args(&["comp:nus", "-"]);

    assert_usage_error(
        output,
        "error: unknown completion format 'nus'\n\
         \x20 expected one of: tsv, nu\n\
         \n\
         For more information, try 'barg help'.\n",
    );
}

const SPARE_SCHEMA: &str = r#"{
  meta { spare_args_var: "REST" }
  let a/aa :str "x" => A "Option"
  shape: *str
}"#;

#[test]
fn double_dash_ends_options() {
    let output = run_with(SPARE_SCHEMA, &["run:json", "-", "-a", "1", "--", "-y", "z"]);

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(r#""A":"1""#), "{stdout}");
    assert!(stdout.contains(r#""REST":["-y","z"]"#), "{stdout}");
    assert!(stdout.contains(r#""REST_COUNT":"2""#), "{stdout}");
}

#[test]
fn double_dash_does_not_trigger_help() {
    let schema = "{ meta { spare_args_var: \"REST\" }\n help h/help \"Help\"\n shape: *str }";
    let output = run_with(schema, &["run:json", "-", "--", "-h"]);

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(r#""REST":["-h"]"#), "{stdout}");
}

#[test]
fn flag_before_double_dash_still_rejected() {
    let output = run_with(SPARE_SCHEMA, &["run:json", "-", "-q", "--", "z"]);

    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn variable_name_cannot_start_with_digit() {
    let output = run_with("{ let a :str \"x\" => 1X \"d\" }", &["run:bash4", "-"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid variable name `1X`"));
}

#[cfg(unix)]
#[test]
fn non_utf8_argument_is_an_error_not_an_abort() {
    use std::os::unix::ffi::OsStrExt;

    let output = Command::new(env!("CARGO_BIN_EXE_barg"))
        .arg("run:json")
        .arg("-")
        .arg(std::ffi::OsStr::from_bytes(b"\xff"))
        .stdin(Stdio::null())
        .output()
        .expect("run barg");

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not valid UTF-8"));
}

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
        "{\"BARG_COMMAND\":[\"demo\",\"x\"],\"BARG_SPARE\":[],\"BARG_SPARE_COUNT\":\"0\",\"HELP\":\"true\"}"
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
fn empty_spare_args_var_is_rejected() {
    let schema = r#"{
        meta { name: "t" spare_args_var: "" }
        shape: *str
    }"#;
    let output = run_with(schema, &["run:json", "-", "item007"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "stdout should be empty");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("`spare_args_var` cannot be empty"),
        "{stderr}"
    );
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

const LIST_SCHEMA: &str = r#"{
  meta { name: "demo" }
  def coord: "(-?\d+)x(-?\d+)" -> "({1}, {2})"
  def coords: list coord
  def color: enum ["red", "green", "blue"]
  def colors: list color
  let c/coords :coords => COORDINATES "Coordinates"
  let C/colors :colors => COLORS "Colors"
  set r/req :coords => REQUIRED "Required coords"
}"#;

#[test]
fn list_option_repeated_json() {
    let output = run_with(
        LIST_SCHEMA,
        &["run:json", "-", "-r", "1x1", "-c", "2x32", "-c", "43x57"],
    );

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(r#""COORDINATES":["(2, 32)","(43, 57)"]"#),
        "{stdout}"
    );
}

#[test]
fn list_option_absent_bash4() {
    let output = run_with(LIST_SCHEMA, &["run:bash4", "-", "-r", "1x1"]);

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("declare -a COORDINATES=()"), "{stdout}");
    assert!(stdout.contains("declare -a COLORS=()"), "{stdout}");
}

#[test]
fn list_option_default_rejected() {
    let schema = r#"{
        meta { name: "demo" }
        def tags: list str
        let t/tag :tags "x" => TAGS "Tags"
    }"#;
    let output = run_with(schema, &["run:json", "-"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "stdout should be empty");
    assert!(String::from_utf8_lossy(&output.stderr).contains("list types take no default"));
}

#[test]
fn list_option_required_missing() {
    let output = run_with(LIST_SCHEMA, &["run:json", "-"]);

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("the following required option was not provided:"),
        "{stderr}"
    );
    assert!(stderr.contains("-r, --req <coord...>"), "{stderr}");
}

#[test]
fn list_option_joint_forms() {
    let output = run_with(
        LIST_SCHEMA,
        &["run:json", "-", "-r", "1x1", "-c2x32", "--coords=43x57"],
    );

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(r#""COORDINATES":["(2, 32)","(43, 57)"]"#),
        "{stdout}"
    );
}

#[test]
fn list_option_enum_element() {
    let output = run_with(
        LIST_SCHEMA,
        &["run:json", "-", "-r", "1x1", "-C", "red", "-C", "blue"],
    );
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(r#""COLORS":["red","blue"]"#), "{stdout}");

    let output = run_with(LIST_SCHEMA, &["run:json", "-", "-r", "1x1", "-C", "pink"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid value 'pink' for '-C, --colors <color...>'"),
        "{stderr}"
    );
}

#[test]
fn list_flag_rejected() {
    let schema = r#"{
        meta { name: "demo" }
        def flags: list flag
    }"#;
    let output = run_with(schema, &["run:json", "-"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("`list` cannot wrap `flag`"));
}

#[test]
fn list_option_completion() {
    let output = run_with(LIST_SCHEMA, &["comp:tsv", "-", "-C", ""]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("red\t3"), "{stdout}");
    assert!(stdout.contains("green\t3"), "{stdout}");
    assert!(stdout.contains("blue\t3"), "{stdout}");

    let output = run_with(
        LIST_SCHEMA,
        &["comp:tsv", "-", "-r", "1x1", "-C", "red", "-"],
    );
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--colors"), "{stdout}");
    assert!(stdout.contains("-C"), "{stdout}");
}

#[test]
fn fixed_shape_without_sentinel() {
    let schema = r#"{
        meta { name: "t" spare_args_var: "SPARE" }
        shape: int str
    }"#;

    let output = run_with(schema, &["run:json", "-", "1", "a"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(r#""SPARE":["1","a"]"#), "{stdout}");

    let output = run_with(schema, &["run:json", "-", "1", "a", "2"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("expected exactly 2 positional argument(s), got 3"),
        "{stderr}"
    );
}

#[test]
fn shape_ends_at_newline() {
    let schema = r#"{
        meta { name: "t" spare_args_var: "SPARE" }
        shape: int str
        let v/verbose :flag => V "Verbose"
    }"#;

    let output = run_with(schema, &["run:json", "-", "1", "a"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(r#""SPARE":["1","a"]"#), "{stdout}");
    assert!(stdout.contains(r#""V":"false""#), "{stdout}");
}

#[test]
fn shape_bang_is_rejected() {
    let schema = r#"{
        meta { name: "t" }
        shape: str!
    }"#;

    let output = run_with(schema, &["run:json", "-", "a"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected `!` in shape"), "{stderr}");
}

#[test]
fn def_list_missing_type_sees_newline() {
    let schema = "{\ndef my: list # shh\nlet was-taken-as-type :flag => MAM\n}";
    let output = run_with(schema, &["run:json", "-"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("expected a type after `list`"), "{stderr}");

    let schema = "{\ndef my: list # shh\n}";
    let output = run_with(schema, &["run:json", "-"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("expected a type after `list`"), "{stderr}");
}

#[test]
fn def_enum_bracket_must_be_on_same_line() {
    let schema = "{\ndef my: enum\n[\"a\"]\n}";
    let output = run_with(schema, &["run:json", "-"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("expected '[', found end of line"),
        "{stderr}"
    );
}

#[test]
fn def_enum_contents_can_be_multiline() {
    let schema = r#"{
        def my: enum [
            "a" "desc a",
            "b" "desc b"
        ]
        let x/x :my "a" => X "x"
    }"#;
    let output = run_with(schema, &["run:json", "-", "-x", "b"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(r#""X":"b""#), "{stdout}");
}

#[test]
fn def_range_missing_max_sees_newline() {
    let schema = "{\ndef my: range 1..\nlet x/x :str \"a\" => X \"x\"\n}";
    let output = run_with(schema, &["run:json", "-"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("expected a range maximum"), "{stderr}");
}

#[test]
fn def_regex_keyword_form() {
    let schema = r#"{
        meta { name: "demo" }
        def coord: regex "(-?[0-9]+)x(-?[0-9]+)" -> "({1}, {2})"
        def coords: list coord
        let c/coords :coords => COORDINATES "Coordinates"
    }"#;
    let output = run_with(schema, &["run:json", "-", "-c", "2x32", "-c", "43x57"]);

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(r#""COORDINATES":["(2, 32)","(43, 57)"]"#),
        "{stdout}"
    );
}

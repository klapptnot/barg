//! A tiny UTF-8 aware regex engine, ported from `rx.lua`.
//!
//! Pipeline: pattern → codepoints → AST → Pike VM program → NFA simulation.
//! No backtracking: all live states advance together, so matching is O(n·m).
//!
//! Supports literals, `.`, `|`, `*`, `+`, `?`, `()`, `[a-z]`, `[^...]`, `^`,
//! `$`, `\d`, `\w`, `\s`, `\D`, `\W`, `\S`, `\n`, `\t`, `\r`, and escapes.
//! Groups are numbered from 1 and captured as `&str` slices of the input.

use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegexError {
    UnexpectedEnd,
    MissingParen,
    UnmatchedParen,
    MissingBracket,
    TrailingBackslash,
    NothingToRepeat,
    BadRange,
    UnsupportedClass,
}

impl fmt::Display for RegexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            RegexError::UnexpectedEnd => "unexpected end of pattern",
            RegexError::MissingParen => "missing `)`",
            RegexError::UnmatchedParen => "unmatched `)`",
            RegexError::MissingBracket => "missing `]`",
            RegexError::TrailingBackslash => "trailing backslash at end of pattern",
            RegexError::NothingToRepeat => {
                "nothing to repeat (quantifier has no preceding expression)"
            }
            RegexError::BadRange => "bad character range (start is greater than end)",
            RegexError::UnsupportedClass => "unsupported class escape",
        };

        write!(f, "{message}")
    }
}

impl Error for RegexError {}

enum Node {
    Char(char),
    Any,
    Set {
        ranges: Vec<(char, char)>,
        neg: bool,
    },
    Bol,
    Eol,
    Cat(Vec<Node>),
    Alt(Box<Node>, Box<Node>),
    Star(Box<Node>),
    Plus(Box<Node>),
    Quest(Box<Node>),
    Save(usize),
}

enum Inst {
    Char(char),
    Any,
    Set {
        ranges: Vec<(char, char)>,
        neg: bool,
    },
    Bol,
    Eol,
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Match,
}

struct Thread {
    pc: usize,
    caps: Vec<Option<usize>>,
}

pub struct Regex {
    program: Vec<Inst>,
    caps_len: usize,
}

impl Regex {
    pub fn new(pattern: &str) -> Result<Self, RegexError> {
        let (node, groups) = Parser::parse(pattern)?;
        let program = compile(&node);

        Ok(Self {
            program,
            caps_len: 2 * groups,
        })
    }

    /// Whole-string match.
    pub fn is_match(&self, input: &str) -> bool {
        let (cps, _) = decode(input);
        let n = cps.len();

        match run(&self.program, &cps, n, 0, self.caps_len) {
            Some(caps) => caps.get(1).copied().flatten() == Some(n),
            None => false,
        }
    }

    /// Whole-string match with captures.
    pub fn captures_whole<'a>(&self, input: &'a str) -> Option<Captures<'a>> {
        let (cps, offsets) = decode(input);
        let n = cps.len();
        let caps = run(&self.program, &cps, n, 0, self.caps_len)?;

        if caps.get(1).copied().flatten() != Some(n) {
            return None;
        }

        Some(Captures {
            input,
            slots: to_byte_slots(&caps, &offsets),
        })
    }

    /// Leftmost-longest search with captures.
    pub fn captures<'a>(&self, input: &'a str) -> Option<Captures<'a>> {
        let (cps, offsets) = decode(input);
        let n = cps.len();

        for start in 0..=n {
            if let Some(caps) = run(&self.program, &cps, n, start, self.caps_len) {
                return Some(Captures {
                    input,
                    slots: to_byte_slots(&caps, &offsets),
                });
            }
        }

        None
    }

    /// Leftmost-longest match.
    pub fn find<'a>(&self, input: &'a str) -> Option<&'a str> {
        self.captures(input).and_then(|caps| caps.get(0))
    }
}

pub struct Captures<'a> {
    input: &'a str,
    slots: Vec<Option<(usize, usize)>>,
}

impl<'a> Captures<'a> {
    /// Group 0 is the whole match; groups are numbered from 1.
    pub fn get(&self, index: usize) -> Option<&'a str> {
        self.slots
            .get(index)
            .and_then(|slot| *slot)
            .map(|(start, end)| &self.input[start..end])
    }

    /// Substitute `{1}`, `{2}`, ... with the captured groups.
    pub fn expand(&self, template: &str) -> String {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;

        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);

            let after = &rest[start + 1..];
            let Some(end) = after.find('}') else {
                out.push_str(&rest[start..]);
                return out;
            };

            let key = &after[..end];

            match key.parse::<usize>() {
                Ok(index) => {
                    if let Some(value) = self.get(index) {
                        out.push_str(value);
                    }
                }
                Err(_) => {
                    out.push('{');
                    out.push_str(key);
                    out.push('}');
                }
            }

            rest = &after[end + 1..];
        }

        out.push_str(rest);
        out
    }
}

fn to_byte_slots(caps: &[Option<usize>], offsets: &[usize]) -> Vec<Option<(usize, usize)>> {
    caps.chunks(2)
        .map(|pair| match (pair[0], pair[1]) {
            (Some(start), Some(end)) => Some((offsets[start], offsets[end])),
            _ => None,
        })
        .collect()
}

fn decode(input: &str) -> (Vec<char>, Vec<usize>) {
    let mut cps = Vec::new();
    let mut offsets = Vec::new();

    for (offset, ch) in input.char_indices() {
        cps.push(ch);
        offsets.push(offset);
    }

    offsets.push(input.len());
    (cps, offsets)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    groups: usize,
}

impl Parser {
    fn parse(pattern: &str) -> Result<(Node, usize), RegexError> {
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            pos: 0,
            groups: 1,
        };

        let node = parser.parse_alt()?;

        if parser.pos < parser.chars.len() {
            return Err(RegexError::UnmatchedParen);
        }

        Ok((node, parser.groups))
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self) -> Option<char> {
        let c = self.peek();
        self.pos += 1;
        c
    }

    fn parse_alt(&mut self) -> Result<Node, RegexError> {
        let mut left = self.parse_cat()?;

        while self.peek() == Some('|') {
            self.eat();
            let right = self.parse_cat()?;
            left = Node::Alt(Box::new(left), Box::new(right));
        }

        Ok(left)
    }

    fn parse_cat(&mut self) -> Result<Node, RegexError> {
        let mut kids = Vec::new();

        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            kids.push(self.parse_rep()?);
        }

        Ok(Node::Cat(kids))
    }

    fn parse_rep(&mut self) -> Result<Node, RegexError> {
        let mut node = self.parse_atom()?;

        loop {
            match self.peek() {
                Some('*') => {
                    self.eat();
                    node = Node::Star(Box::new(node));
                }
                Some('+') => {
                    self.eat();
                    node = Node::Plus(Box::new(node));
                }
                Some('?') => {
                    self.eat();
                    node = Node::Quest(Box::new(node));
                }
                _ => break,
            }
        }

        Ok(node)
    }

    fn parse_atom(&mut self) -> Result<Node, RegexError> {
        let c = self.eat().ok_or(RegexError::UnexpectedEnd)?;

        match c {
            '(' => {
                let group = self.groups;
                self.groups += 1;
                let inner = self.parse_alt()?;

                if self.peek() != Some(')') {
                    return Err(RegexError::MissingParen);
                }
                self.eat();

                Ok(Node::Cat(vec![
                    Node::Save(2 * group),
                    inner,
                    Node::Save(2 * group + 1),
                ]))
            }
            '[' => self.parse_class(),
            '.' => Ok(Node::Any),
            '^' => Ok(Node::Bol),
            '$' => Ok(Node::Eol),
            '\\' => {
                let e = self.eat().ok_or(RegexError::TrailingBackslash)?;

                if let Some((ranges, neg)) = short_class(e) {
                    Ok(Node::Set { ranges, neg })
                } else {
                    Ok(Node::Char(escape_char(e)))
                }
            }
            '*' | '+' | '?' => Err(RegexError::NothingToRepeat),
            _ => Ok(Node::Char(c)),
        }
    }

    fn parse_class(&mut self) -> Result<Node, RegexError> {
        let neg = if self.peek() == Some('^') {
            self.eat();
            true
        } else {
            false
        };

        let mut ranges = Vec::new();
        let mut first = true;

        loop {
            let c = self.peek().ok_or(RegexError::MissingBracket)?;

            if c == ']' && !first {
                self.eat();
                break;
            }
            first = false;
            self.eat();

            let lo = if c == '\\' {
                let e = self.eat().ok_or(RegexError::TrailingBackslash)?;

                if let Some((r, n)) = short_class(e) {
                    if n {
                        return Err(RegexError::UnsupportedClass);
                    }
                    ranges.extend(r);
                    continue;
                }

                escape_char(e)
            } else {
                c
            };

            let mut hi = lo;

            if self.peek() == Some('-') && self.chars.get(self.pos + 1).copied() != Some(']') {
                self.eat();
                let h = self.eat().ok_or(RegexError::TrailingBackslash)?;
                hi = if h == '\\' {
                    escape_char(self.eat().ok_or(RegexError::TrailingBackslash)?)
                } else {
                    h
                };

                if hi < lo {
                    return Err(RegexError::BadRange);
                }
            }

            ranges.push((lo, hi));
        }

        Ok(Node::Set { ranges, neg })
    }
}

fn short_class(c: char) -> Option<(Vec<(char, char)>, bool)> {
    match c {
        'd' => Some((vec![('0', '9')], false)),
        'w' => Some((vec![('0', '9'), ('A', 'Z'), ('a', 'z'), ('_', '_')], false)),
        's' => Some((vec![(' ', ' '), ('\t', '\r')], false)),
        'D' => Some((vec![('0', '9')], true)),
        'W' => Some((vec![('0', '9'), ('A', 'Z'), ('a', 'z'), ('_', '_')], true)),
        'S' => Some((vec![(' ', ' '), ('\t', '\r')], true)),
        _ => None,
    }
}

fn escape_char(c: char) -> char {
    match c {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        _ => c,
    }
}

fn in_set(ranges: &[(char, char)], neg: bool, c: char) -> bool {
    let hit = ranges.iter().any(|&(lo, hi)| c >= lo && c <= hi);
    hit != neg
}

fn compile(node: &Node) -> Vec<Inst> {
    let mut prog = Vec::new();
    emit(&mut prog, Inst::Save(0));
    compile_node(&mut prog, node);
    emit(&mut prog, Inst::Save(1));
    emit(&mut prog, Inst::Match);
    prog
}

fn emit(prog: &mut Vec<Inst>, inst: Inst) -> usize {
    prog.push(inst);
    prog.len() - 1
}

fn compile_node(prog: &mut Vec<Inst>, node: &Node) {
    match node {
        Node::Char(c) => {
            emit(prog, Inst::Char(*c));
        }
        Node::Any => {
            emit(prog, Inst::Any);
        }
        Node::Set { ranges, neg } => {
            emit(
                prog,
                Inst::Set {
                    ranges: ranges.clone(),
                    neg: *neg,
                },
            );
        }
        Node::Bol => {
            emit(prog, Inst::Bol);
        }
        Node::Eol => {
            emit(prog, Inst::Eol);
        }
        Node::Save(slot) => {
            emit(prog, Inst::Save(*slot));
        }
        Node::Cat(kids) => {
            for kid in kids {
                compile_node(prog, kid);
            }
        }
        Node::Alt(a, b) => {
            let split = emit(prog, Inst::Split(0, 0));
            let x = prog.len();
            compile_node(prog, a);
            let jmp = emit(prog, Inst::Jmp(0));
            let y = prog.len();
            compile_node(prog, b);
            let end = prog.len();

            prog[split] = Inst::Split(x, y);
            prog[jmp] = Inst::Jmp(end);
        }
        Node::Star(e) => {
            let split = emit(prog, Inst::Split(0, 0));
            let x = prog.len();
            compile_node(prog, e);
            emit(prog, Inst::Jmp(split));
            let y = prog.len();

            prog[split] = Inst::Split(x, y);
        }
        Node::Plus(e) => {
            let start = prog.len();
            compile_node(prog, e);
            let split = emit(prog, Inst::Split(start, 0));
            let y = prog.len();

            prog[split] = Inst::Split(start, y);
        }
        Node::Quest(e) => {
            let split = emit(prog, Inst::Split(0, 0));
            let x = prog.len();
            compile_node(prog, e);
            let y = prog.len();

            prog[split] = Inst::Split(x, y);
        }
    }
}

fn run(
    prog: &[Inst],
    cps: &[char],
    n: usize,
    start: usize,
    caps_len: usize,
) -> Option<Vec<Option<usize>>> {
    let mut clist = Vec::new();
    let mut seen = vec![false; prog.len()];
    add_thread(
        prog,
        &mut clist,
        &mut seen,
        0,
        vec![None; caps_len],
        start,
        n,
    );

    let mut best = None;
    let mut p = start;

    while !clist.is_empty() {
        let mut nlist = Vec::new();
        let mut nseen = vec![false; prog.len()];

        for thread in clist {
            match &prog[thread.pc] {
                Inst::Match => {
                    best = Some(thread.caps.clone());
                }
                Inst::Char(c) => {
                    if p < n && cps[p] == *c {
                        add_thread(
                            prog,
                            &mut nlist,
                            &mut nseen,
                            thread.pc + 1,
                            thread.caps.clone(),
                            p + 1,
                            n,
                        );
                    }
                }
                Inst::Any => {
                    if p < n && cps[p] != '\n' {
                        add_thread(
                            prog,
                            &mut nlist,
                            &mut nseen,
                            thread.pc + 1,
                            thread.caps.clone(),
                            p + 1,
                            n,
                        );
                    }
                }
                Inst::Set { ranges, neg } => {
                    if p < n && in_set(ranges, *neg, cps[p]) {
                        add_thread(
                            prog,
                            &mut nlist,
                            &mut nseen,
                            thread.pc + 1,
                            thread.caps.clone(),
                            p + 1,
                            n,
                        );
                    }
                }
                _ => {}
            }
        }

        clist = nlist;
        p += 1;
    }

    best
}

fn add_thread(
    prog: &[Inst],
    list: &mut Vec<Thread>,
    seen: &mut [bool],
    pc: usize,
    mut caps: Vec<Option<usize>>,
    pos: usize,
    n: usize,
) {
    if seen[pc] {
        return;
    }
    seen[pc] = true;

    match &prog[pc] {
        Inst::Jmp(x) => add_thread(prog, list, seen, *x, caps, pos, n),
        Inst::Split(x, y) => {
            add_thread(prog, list, seen, *x, caps.clone(), pos, n);
            add_thread(prog, list, seen, *y, caps, pos, n);
        }
        Inst::Save(slot) => {
            caps[*slot] = Some(pos);
            add_thread(prog, list, seen, pc + 1, caps, pos, n);
        }
        Inst::Bol => {
            if pos == 0 {
                add_thread(prog, list, seen, pc + 1, caps, pos, n);
            }
        }
        Inst::Eol => {
            if pos == n {
                add_thread(prog, list, seen, pc + 1, caps, pos, n);
            }
        }
        _ => {
            list.push(Thread { pc, caps });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_whole_string() {
        let re = Regex::new("abc").unwrap();
        assert!(re.is_match("abc"));
        assert!(!re.is_match("abcd"));
        assert!(!re.is_match("xabc"));
    }

    #[test]
    fn captures_groups() {
        let re = Regex::new(r"(\d+)x(\d+)").unwrap();
        let caps = re.captures_whole("1920x1080").unwrap();

        assert_eq!(caps.get(0), Some("1920x1080"));
        assert_eq!(caps.get(1), Some("1920"));
        assert_eq!(caps.get(2), Some("1080"));
    }

    #[test]
    fn expands_template() {
        let re = Regex::new(r"(\d+)x(\d+)").unwrap();
        let caps = re.captures_whole("1920x1080").unwrap();

        assert_eq!(caps.expand("({1}, {2})"), "(1920, 1080)");
    }

    #[test]
    fn utf8_aware() {
        let one = Regex::new(".").unwrap();
        let two = Regex::new("..").unwrap();

        assert!(one.is_match("🍕"));
        assert!(!two.is_match("🍕"));
        assert!(two.is_match("🍕🍕"));
    }

    #[test]
    fn leftmost_longest() {
        let re = Regex::new("a|ab|abc").unwrap();
        assert_eq!(re.find("abcd"), Some("abc"));
    }

    #[test]
    fn anchors_and_classes() {
        assert!(Regex::new("^a$").unwrap().is_match("a"));
        assert!(Regex::new("[a-c]+").unwrap().is_match("abcabc"));
        assert!(!Regex::new("[a-c]+").unwrap().is_match("abd"));
        assert!(Regex::new(r"\w+@\w+\.com").unwrap().is_match("me@x.com"));
    }

    #[test]
    fn rejects_bad_patterns() {
        assert!(Regex::new("(a").is_err());
        assert!(Regex::new("a)").is_err());
        assert!(Regex::new("*a").is_err());
        assert!(Regex::new("[a").is_err());
        assert!(Regex::new("[z-a]").is_err());
        assert!(Regex::new("a\\").is_err());
    }
}

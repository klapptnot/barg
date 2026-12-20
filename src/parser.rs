use crate::types::StringPool;
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::fmt;
use std::io::{self, BufReader, Read};

pub static PARSER_EXPECT: &str = "This parser:: variant should not return Option::None";

/// A parse error with the source location and an optional hint.
#[derive(Debug, Clone)]
pub struct ParseError {
    pub source: String,
    pub line: usize,
    pub message: String,
    pub help: Option<String>,
    /// When true, `message`/`help` may contain palette placeholders.
    pub raw: bool,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error: {}:{}: {}", self.source, self.line, self.message)?;

        if let Some(help) = &self.help {
            write!(f, "\nhelp: {help}")?;
        }

        Ok(())
    }
}

impl Error for ParseError {}

#[allow(dead_code)]
enum Backing {
    Owned(String),
    Borrowed,
}

/// Whole-input source with line/column tracking.
///
/// The schema text is owned (or borrowed for inline schemas). The `text` view is
/// tied to the backing storage, which the `Source` owns.
pub struct Source {
    _backing: Backing,
    text: &'static str,
    pos: usize,
    line: usize,
    column: usize,
}

impl Source {
    pub fn from_string(input: String) -> Self {
        // SAFETY: moving the `String` into `_backing` does not move its heap
        // allocation, and the `String` lives as long as `self`.
        let text: &'static str = unsafe { std::mem::transmute(input.as_str()) };

        Self {
            _backing: Backing::Owned(input),
            text,
            pos: 0,
            line: 1,
            column: 1,
        }
    }

    /// Borrow a schema string without copying it.
    ///
    /// # Safety
    ///
    /// `text` must outlive the returned `Source`.
    pub unsafe fn from_borrowed(text: &str) -> Self {
        // SAFETY: the caller guarantees `text` outlives the `Source`.
        let text: &'static str = unsafe { std::mem::transmute(text) };

        Self {
            _backing: Backing::Borrowed,
            text,
            pos: 0,
            line: 1,
            column: 1,
        }
    }

    fn fill_buf(&self) -> io::Result<&[u8]> {
        Ok(&self.text.as_bytes()[self.pos..])
    }

    fn fill_str(&self) -> &str {
        &self.text[self.pos..]
    }

    fn consume(&mut self, n: usize) {
        let end = (self.pos + n).min(self.text.len());

        for ch in self.text[self.pos..end].chars() {
            if ch == '\n' {
                self.line += 1;
                self.column = 1;
            } else {
                self.column += 1;
            }
        }

        self.pos = end;
    }

    fn position(&self) -> (usize, usize) {
        (self.line, self.column)
    }
}

pub struct Parser<'a> {
    reader: RefCell<Source>,
    pool: &'a StringPool,
    token: RefCell<Option<&'a str>>,
    delim: RefCell<Option<char>>,
    last_position: Cell<(usize, usize)>,
    next_type_id: Cell<u16>,
    source_name: String,
}

impl<'a> Parser<'a> {
    pub fn new(
        mut reader: BufReader<Box<dyn Read>>,
        pool: &'a StringPool,
    ) -> Result<Self, io::Error> {
        let mut input = String::new();
        reader.read_to_string(&mut input)?;

        Ok(Self::from_source(Source::from_string(input), pool))
    }

    pub fn from_source(source: Source, pool: &'a StringPool) -> Self {
        Self {
            reader: RefCell::new(source),
            pool,
            token: RefCell::new(None),
            delim: RefCell::new(None),
            last_position: Cell::new((1, 1)),
            next_type_id: Cell::new(0),
            source_name: "<input>".to_string(),
        }
    }

    /// Allocate the next custom type id, or `None` once all 256 ids are used.
    pub fn next_type_id(&self) -> Option<u8> {
        let id = self.next_type_id.get();

        if id > u8::MAX as u16 {
            return None;
        }

        self.next_type_id.set(id + 1);
        Some(id as u8)
    }

    /// Name used in error messages (usually the schema path).
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.source_name = name.into();
        self
    }

    pub fn take_delim(&self) -> Option<char> {
        let delim = (*self.delim.borrow_mut()).take();
        if let Some(delim) = delim {
            self.reader.borrow_mut().consume(delim.len_utf8());
        }

        delim
    }

    pub fn peek_delim(&self) -> Option<char> {
        *self.delim.borrow()
    }

    pub fn get_char(&self) -> Result<char, Box<dyn Error>> {
        let mut reader = self.reader.borrow_mut();
        let (_, _, position) = skip_whitespace(&mut reader)?;

        self.last_position.set(position);

        let ch = reader.fill_str().chars().next().ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected end of file")
        })?;
        reader.consume(ch.len_utf8());

        Ok(ch)
    }

    /// Like [`Parser::get_char`], but skips only horizontal whitespace so a
    /// newline or comment is returned as the next character.
    pub fn get_char_line(&self) -> Result<char, Box<dyn Error>> {
        let mut reader = self.reader.borrow_mut();
        skip_spaces(&mut reader)?;

        self.last_position.set(reader.position());

        let ch = reader.fill_str().chars().next().ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected end of file")
        })?;
        reader.consume(ch.len_utf8());

        Ok(ch)
    }

    /// Peek at the next non-whitespace character without consuming it.
    pub fn peek_char(&self) -> Result<char, Box<dyn Error>> {
        let mut reader = self.reader.borrow_mut();
        let (_, _, _) = skip_whitespace(&mut reader)?;

        Ok(reader.fill_str().chars().next().unwrap())
    }

    pub fn next_token(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        self.next_token_with(max_size, false)
    }

    /// Read a token, skipping only horizontal whitespace (spaces and tabs).
    /// Newlines, comments, and `}` are left in place as delimiters so callers
    /// can stop at the end of the current line.
    pub fn next_token_line(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        let buf = &mut [0u8; 512];
        let tok = self.next_token_line_ephemeral(buf, max_size, false)?;
        Ok(self.pool.push(tok))
    }

    /// Like [`Parser::next_token`], for names that become shell/Python variables
    /// (`=> NAME`). Rejects anything that is not a valid identifier.
    pub fn next_ident(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        let tok = self.next_word(max_size)?;
        self.check_ident(tok)
    }

    /// Read a whitespace-delimited word, including any invalid characters, so
    /// identifier errors can report the whole name.
    fn next_word(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        self.next_word_until(max_size, false)
    }

    /// Read a word up to whitespace, `#`, or (optionally) `:`.
    pub fn next_word_until(
        &self,
        max_size: usize,
        stop_at_colon: bool,
    ) -> Result<&'a str, Box<dyn std::error::Error>> {
        if let Some(tok) = self.token.borrow_mut().take() {
            return Ok(tok);
        }

        let mut reader = self.reader.borrow_mut();
        let (_, _, _) = skip_whitespace(&mut reader)?;
        let text = reader.fill_str();
        let mut word = String::new();
        let mut consumed = 0;
        let mut delim = Some(' ');

        for ch in text.chars() {
            if ch.is_whitespace() {
                delim = Some(ch);
                break;
            }
            if ch == '#' {
                delim = Some(' ');
                break;
            }
            if stop_at_colon && ch == ':' {
                delim = Some(':');
                break;
            }
            if word.len() + ch.len_utf8() > max_size {
                let position = reader.position();
                drop(reader);
                return Err(self.error_at_help(
                    position,
                    format!("word exceeds {max_size} bytes"),
                    Some("shorten the token or split it".to_string()),
                ));
            }
            word.push(ch);
            consumed += ch.len_utf8();
        }

        reader.consume(consumed);
        drop(reader);
        *self.delim.borrow_mut() = delim;

        Ok(self.pool.push(&word))
    }

    /// Read and validate a flag spec: `short/long`, `long`, or `short`.
    pub fn next_flag_spec(
        &self,
        max_size: usize,
        stop_at_colon: bool,
    ) -> Result<(Option<char>, Option<&'a str>), Box<dyn std::error::Error>> {
        let word = self.next_word_until(max_size, stop_at_colon)?;
        self.parse_flag_spec(word)
    }

    pub fn parse_flag_spec(
        &self,
        word: &'a str,
    ) -> Result<(Option<char>, Option<&'a str>), Box<dyn std::error::Error>> {
        if word.is_empty() {
            return self.fail_with_help(
                "invalid flag name",
                "flag names may only contain letters, digits, `_`, `-`, and non-ASCII characters",
            );
        }

        let mut parts = word.split('/');
        let first = parts.next().unwrap();
        let second = parts.next();
        if parts.next().is_some() {
            return self.fail_with_help(
                format!("invalid flag name `{word}`"),
                "use at most one `/` between the short and long forms",
            );
        }

        let valid_chars = |s: &str| s.chars().all(|ch| is_token_char(ch, true));

        match second {
            Some(long) => {
                if first.chars().count() != 1 {
                    return self.fail_with_help(
                        format!("invalid flag name `{word}`"),
                        "the short flag must be a single character",
                    );
                }
                if !valid_chars(first) || long.is_empty() || !valid_chars(long) {
                    return self.fail_with_help(
                        format!("invalid flag name `{word}`"),
                        "flag names may only contain letters, digits, `_`, `-`, and non-ASCII characters",
                    );
                }
                Ok((first.chars().next(), Some(long)))
            }
            None => {
                if !valid_chars(first) {
                    return self.fail_with_help(
                        format!("invalid flag name `{word}`"),
                        "flag names may only contain letters, digits, `_`, `-`, and non-ASCII characters",
                    );
                }
                if first.chars().count() == 1 {
                    Ok((first.chars().next(), None))
                } else {
                    Ok((None, Some(first)))
                }
            }
        }
    }

    pub fn check_ident(&self, tok: &'a str) -> Result<&'a str, Box<dyn std::error::Error>> {
        if tok.is_empty() {
            return self.fail_with_help(
                "invalid variable name",
                "variable names must start with a letter or `_`",
            );
        }
        if tok.starts_with(|c: char| c.is_ascii_digit()) {
            return self.fail_with_help(
                format!("invalid variable name `{tok}`"),
                "variable names cannot start with a digit",
            );
        }
        if !tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return self.fail_with_help(
                format!("invalid variable name `{tok}`"),
                "variable names may only contain letters, digits, and `_`",
            );
        }
        Ok(tok)
    }

    /// Like [`Parser::next_token`], but optionally allows `-` inside the token
    pub fn next_token_with(
        &self,
        max_size: usize,
        allow_hyphen: bool,
    ) -> Result<&'a str, Box<dyn std::error::Error>> {
        let buf = &mut [0u8; 512];
        let tok = self.next_token_ephemeral(buf, max_size, allow_hyphen)?;
        Ok(self.pool.push(tok))
    }

    pub fn next_token_ephemeral<'r>(
        &self,
        buf: &'r mut [u8],
        max_size: usize,
        allow_hyphen: bool,
    ) -> Result<&'r str, Box<dyn std::error::Error>>
    where
        'a: 'r,
    {
        if let Some(tok) = self.token.borrow_mut().take() {
            return Ok(tok);
        }
        let mut reader = self.reader.borrow_mut();
        let mut buf_len = 0;
        let mut len = 0;
        let mut byte = None;
        let word;

        loop {
            let (_, skipped, _) = skip_whitespace(&mut reader)?;
            if skipped > 0 && buf_len > 0 {
                word = self.pool.push(str::from_utf8(&buf[..len])?);
                byte = Some(' ');
                break;
            }

            let text = reader.fill_str();
            for ch in text.chars() {
                if ch == '#' {
                    byte = Some(' ');
                    break;
                }

                if !is_token_char(ch, allow_hyphen) {
                    byte = Some(ch);
                    break;
                }

                let ch_len = ch.len_utf8();
                if len + ch_len > max_size {
                    let position = reader.position();
                    drop(reader);
                    return Err(self.error_at_help(
                        position,
                        format!("word exceeds {max_size} bytes"),
                        Some("shorten the token or split it".to_string()),
                    ));
                }

                len += ch_len;
            }

            let new = len - buf_len;

            if byte.is_some() {
                buf[buf_len..len].copy_from_slice(&text.as_bytes()[..new]);
                word = str::from_utf8(&buf[..len])?;
                reader.consume(new);
                break;
            }

            buf[buf_len..len].copy_from_slice(&text.as_bytes()[..new]);
            buf_len = len;
            reader.consume(new);
        }

        *self.delim.borrow_mut() = byte;
        Ok(word)
    }

    fn next_token_line_ephemeral<'r>(
        &self,
        buf: &'r mut [u8],
        max_size: usize,
        allow_hyphen: bool,
    ) -> Result<&'r str, Box<dyn std::error::Error>>
    where
        'a: 'r,
    {
        if let Some(tok) = self.token.borrow_mut().take() {
            return Ok(tok);
        }
        let mut reader = self.reader.borrow_mut();
        skip_spaces(&mut reader)?;
        let text = reader.fill_str();
        if text.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected end of file while parsing the schema",
            )
            .into());
        }
        let mut len = 0;
        let mut byte = None;
        for ch in text.chars() {
            if !is_token_char(ch, allow_hyphen) {
                byte = Some(ch);
                break;
            }
            let ch_len = ch.len_utf8();
            if len + ch_len > max_size {
                let position = reader.position();
                return Err(self.error_at_help(
                    position,
                    format!("word exceeds {max_size} bytes"),
                    Some("shorten the token or split it".to_string()),
                ));
            }
            len += ch_len;
        }
        buf[..len].copy_from_slice(&text.as_bytes()[..len]);
        let word = str::from_utf8(&buf[..len])?;
        reader.consume(len);
        *self.delim.borrow_mut() = byte;
        Ok(word)
    }

    pub fn expect(&self, target: char) -> Result<(), Box<dyn Error>> {
        let char = self.get_char()?;

        if char == target {
            Ok(())
        } else {
            Err(self.error_at_help(
                self.last_position.get(),
                format!("expected '{}', found '{}'", target, char),
                Some(expect_help(target).to_string()),
            ))
        }
    }

    /// Like [`Parser::expect`], but skips only horizontal whitespace so a
    /// newline or comment is reported instead of being skipped.
    pub fn expect_line(&self, target: char) -> Result<(), Box<dyn Error>> {
        let char = self.get_char_line()?;

        if char == target {
            Ok(())
        } else {
            Err(self.error_at_help(
                self.last_position.get(),
                format!("expected '{}', found {}", target, describe_found(char)),
                Some(expect_help(target).to_string()),
            ))
        }
    }

    pub fn expect_whitespace(&self) -> Result<(), Box<dyn Error>> {
        if self.token.borrow().is_none() {
            return Ok(());
        }

        let (position, found, skipped) = {
            let mut reader = self.reader.borrow_mut();
            let (_, skipped, position) = skip_whitespace(&mut reader)?;
            let found = reader.fill_str().chars().next().unwrap_or('\0');
            (position, found, skipped)
        };

        if skipped > 0 {
            Ok(())
        } else {
            Err(self.error_at_help(
                position,
                format!("expected whitespace, found '{found}'"),
                Some("add a space between tokens".to_string()),
            ))
        }
    }

    pub fn expect_string(&self) -> Result<&'a str, Box<dyn Error>> {
        let quote = self.get_char()?;
        let position = self.last_position.get();

        let result = match quote {
            '\'' => parse_lit(&mut self.reader.borrow_mut(), self.pool),
            '"' => parse_unesc(&mut self.reader.borrow_mut(), self.pool),
            _ => {
                return Err(self.error_at_help(
                    position,
                    format!("expected a quoted string, found '{quote}'"),
                    Some("wrap the value in single or double quotes".to_string()),
                ));
            }
        };

        result.map_err(|error| self.error_at_help(position, error.message, Some(error.help)))
    }

    /// Like [`Parser::expect_string`], but skips only horizontal whitespace so
    /// a newline or comment is reported instead of being skipped.
    pub fn expect_string_line(&self) -> Result<&'a str, Box<dyn Error>> {
        let quote = self.get_char_line()?;
        let position = self.last_position.get();

        let result = match quote {
            '\'' => parse_lit(&mut self.reader.borrow_mut(), self.pool),
            '"' => parse_unesc(&mut self.reader.borrow_mut(), self.pool),
            _ => {
                return Err(self.error_at_help(
                    position,
                    format!("expected a quoted string, found {}", describe_found(quote)),
                    Some("wrap the value in single or double quotes".to_string()),
                ));
            }
        };

        result.map_err(|error| self.error_at_help(position, error.message, Some(error.help)))
    }

    pub fn expect_bool(&self) -> Result<bool, Box<dyn Error>> {
        let buf = &mut [0u8; 8];
        let position = self.reader.borrow().position();
        let w = self.next_token_ephemeral(buf, 5, false)?;

        match w {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(self.error_at_help(
                position,
                format!("expected a boolean, found '{w}'"),
                Some("expected `true` or `false`".to_string()),
            )),
        }
    }

    /// Format an error with the source line and a caret at `position`.
    pub fn error_at(
        &self,
        (line, column): (usize, usize),
        message: impl Into<String>,
    ) -> Box<dyn Error> {
        self.error_at_help((line, column), message, None)
    }

    /// Like [`Parser::error_at`], with an actionable hint.
    pub fn error_at_help(
        &self,
        (line, _column): (usize, usize),
        message: impl Into<String>,
        help: Option<String>,
    ) -> Box<dyn Error> {
        Box::new(ParseError {
            source: self.source_name.clone(),
            line,
            message: message.into(),
            help,
            raw: false,
        })
    }

    /// Like [`Parser::error_at_help`], but keeps palette placeholders in the
    /// message and help unescaped.
    pub fn error_at_styled_help(
        &self,
        (line, _column): (usize, usize),
        message: impl Into<String>,
        help: Option<String>,
    ) -> Box<dyn Error> {
        Box::new(ParseError {
            source: self.source_name.clone(),
            line,
            message: message.into(),
            help,
            raw: true,
        })
    }

    /// Name used in error messages (usually the schema path).
    pub fn source_name(&self) -> &str {
        &self.source_name
    }

    /// Format an error at the current position.
    pub fn error(&self, message: impl Into<String>) -> Box<dyn Error> {
        self.error_at(self.reader.borrow().position(), message)
    }

    /// Current source line (1-based).
    pub fn line(&self) -> usize {
        self.reader.borrow().position().0
    }

    /// Stage a token so the next `next_token` returns it.
    pub fn stage_set(&self, token: &'a str) {
        *self.token.borrow_mut() = Some(token);
    }

    /// Return an error at the current position with a hint.
    pub fn fail_with_help<T>(
        &self,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Result<T, Box<dyn Error>> {
        Err(self.error_at_help(self.reader.borrow().position(), message, Some(help.into())))
    }

    pub fn fail_with_styled_help<T>(
        &self,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Result<T, Box<dyn Error>> {
        Err(self.error_at_styled_help(self.reader.borrow().position(), message, Some(help.into())))
    }
}

fn is_token_char(ch: char, allow_hyphen: bool) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || (allow_hyphen && ch == '-') || !ch.is_ascii()
}

fn describe_found(ch: char) -> String {
    match ch {
        '\n' | '\r' | '#' => "end of line".to_string(),
        _ => format!("'{ch}'"),
    }
}

fn expect_help(target: char) -> &'static str {
    match target {
        '{' => "a schema block starts with `{`",
        '}' => "close the block with `}`",
        ':' => "expected `:` after the key",
        '=' | '>' => "expected `=>` before the output variable name",
        '[' => "expected `[` to start the list",
        ']' => "expected `]` to close the list",
        ',' => "expected `,` between list items",
        '-' => "expected `->` in the type definition",
        '.' => "expected `..` in the range definition",
        _ => "check the schema syntax",
    }
}

fn skip_whitespace(reader: &mut Source) -> io::Result<(&[u8], usize, (usize, usize))> {
    let mut skipped = 0;
    let mut in_comment = false;

    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected end of file while parsing the schema",
            ));
        }

        if in_comment {
            let end = comment_end(buffer);
            let done = buffer[end - 1] == b'\n';
            reader.consume(end);
            skipped += end;
            in_comment = !done;
            continue;
        }

        let ws = buffer
            .iter()
            .position(|&b| !b.is_ascii_whitespace())
            .unwrap_or(buffer.len());
        let all_whitespace = ws == buffer.len();

        if ws > 0 {
            reader.consume(ws);
            skipped += ws;
        }

        if all_whitespace {
            continue;
        }

        let buffer = reader.fill_buf()?;
        if buffer[0] == b'#' {
            let end = comment_end(buffer);
            let done = buffer[end - 1] == b'\n';
            reader.consume(end);
            skipped += end;
            in_comment = !done;
            continue;
        }

        let position = reader.position();
        return Ok((reader.fill_buf()?, skipped, position));
    }
}

/// Skip only horizontal whitespace (spaces and tabs), leaving newlines and
/// comments for the caller to handle.
fn skip_spaces(reader: &mut Source) -> io::Result<usize> {
    let mut skipped = 0;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(skipped);
        }
        let buffer_len = buffer.len();
        let ws = buffer
            .iter()
            .position(|&b| b != b' ' && b != b'\t')
            .unwrap_or(buffer_len);
        if ws > 0 {
            reader.consume(ws);
            skipped += ws;
        }
        if ws < buffer_len {
            break;
        }
    }
    Ok(skipped)
}

fn comment_end(buffer: &[u8]) -> usize {
    buffer
        .iter()
        .position(|&b| b == b'\n')
        .map(|i| i + 1)
        .unwrap_or(buffer.len())
}

struct StringError {
    message: String,
    help: String,
}

impl From<io::Error> for StringError {
    fn from(error: io::Error) -> Self {
        Self {
            message: error.to_string(),
            help: "check the schema syntax".to_string(),
        }
    }
}

fn unterminated_string() -> StringError {
    StringError {
        message: "unterminated string: missing closing quote".to_string(),
        help: "close the string with a matching quote".to_string(),
    }
}

fn invalid_utf8(error: impl fmt::Display) -> StringError {
    StringError {
        message: format!("invalid UTF-8 in string: {error}"),
        help: "strings must be valid UTF-8".to_string(),
    }
}

// Changed: Added pool and overflows as separate arguments
fn parse_lit<'a>(reader: &mut Source, pool: &'a StringPool) -> Result<&'a str, StringError> {
    let mut ilubsm = [0u8; 1024];
    let mut len: usize = 0;
    let mut hold: Option<Vec<u8>> = None;

    loop {
        let (consumed, found_quote) = {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                return Err(unterminated_string());
            }

            let mut count = 0;
            let mut found = false;
            for &byte in buffer {
                count += 1;
                if byte == b'\'' {
                    found = true;
                    break;
                }
                push_byte(&mut hold, &mut ilubsm, &mut len, byte);
            }
            (count, found)
        };

        reader.consume(consumed);

        if found_quote {
            let next_b = reader.fill_buf()?;
            if !next_b.is_empty() && next_b[0] == b'\'' {
                push_byte(&mut hold, &mut ilubsm, &mut len, b'\'');
                reader.consume(1);
                continue;
            }
            break;
        }
    }

    finalize_string(pool, hold, &ilubsm, len)
}

// Changed: Added pool and overflows as separate arguments
fn parse_unesc<'a>(reader: &mut Source, pool: &'a StringPool) -> Result<&'a str, StringError> {
    let mut ilubsm = [0u8; 1024];
    let mut len: usize = 0;
    let mut hold: Option<Vec<u8>> = None;
    let mut escaped = false;

    loop {
        let b = reader.fill_buf()?;
        if b.is_empty() {
            return Err(unterminated_string());
        }

        let mut consumed = 0;
        let mut done = false;

        for &byte in b {
            consumed += 1;
            if escaped {
                let esc = match byte {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    b'\\' => b'\\',
                    b'"' => b'"',
                    _ => {
                        push_byte(&mut hold, &mut ilubsm, &mut len, b'\\');
                        byte
                    }
                };
                push_byte(&mut hold, &mut ilubsm, &mut len, esc);
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                done = true;
                break;
            } else {
                push_byte(&mut hold, &mut ilubsm, &mut len, byte);
            }
        }

        reader.consume(consumed);
        if done {
            break;
        }
    }

    finalize_string(pool, hold, &ilubsm, len)
}

// Changed: Takes limbs instead of full Stash
fn finalize_string<'a>(
    pool: &'a StringPool,
    hold: Option<Vec<u8>>,
    buf: &[u8],
    len: usize,
) -> Result<&'a str, StringError> {
    if let Some(v) = hold {
        // After promotion all bytes live in the vector and the local length is 0
        if v.len() > u32::MAX as usize {
            return Err(StringError {
                message: "string size exceeds maximum u32 limit".to_string(),
                help: "shorten the string".to_string(),
            });
        }
        let s = String::from_utf8(v).map_err(invalid_utf8)?;
        let result: &'a str = pool.add_spill(s);
        Ok(result)
    } else {
        let s_from_buf = std::str::from_utf8(&buf[..len]).map_err(invalid_utf8)?;
        let result: &'a str = pool.push(s_from_buf);
        Ok(result)
    }
}

fn push_byte(hold: &mut Option<Vec<u8>>, buf: &mut [u8; 1024], len: &mut usize, byte: u8) {
    if let Some(v) = hold {
        v.push(byte);
    } else if *len < 1024 {
        buf[*len] = byte;
        *len += 1;
    } else {
        // Local buffer full: promote to an owned byte vector and reset the local
        // length, so the bytes are neither dropped nor emitted twice. Raw bytes are
        // kept as-is and validated as UTF-8 once, in finalize_string.
        let mut v = Vec::with_capacity(2048);
        v.extend_from_slice(&buf[..*len]);
        v.push(byte);
        *len = 0;
        *hold = Some(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::StringPool;

    #[test]
    fn type_ids_exhaust() {
        let pool = StringPool::new(64);
        let parser = Parser::from_source(Source::from_string(String::new()), &pool);

        for _ in 0..=u8::MAX {
            assert!(parser.next_type_id().is_some());
        }

        assert!(parser.next_type_id().is_none());
    }
}

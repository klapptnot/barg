use crate::types::StringPool;
use memmap2::Mmap;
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
    Mmap(Mmap),
    Owned(String),
    Borrowed,
}

/// Whole-input source with line/column tracking.
///
/// Files are memory-mapped; stdin is read into a `String`. The `text` view is
/// tied to the backing storage, which the `Source` owns.
pub struct Source {
    _backing: Backing,
    text: &'static str,
    pos: usize,
    line: usize,
    column: usize,
}

impl Source {
    pub fn from_mmap(mmap: Mmap) -> Result<Self, io::Error> {
        let text = std::str::from_utf8(mmap.as_ref())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "schema is not valid UTF-8"))?;
        // SAFETY: `mmap` is moved into `_backing` and lives as long as `self`.
        let text: &'static str = unsafe { std::mem::transmute(text) };

        Ok(Self {
            _backing: Backing::Mmap(mmap),
            text,
            pos: 0,
            line: 1,
            column: 1,
        })
    }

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

    fn consume(&mut self, n: usize) {
        let end = (self.pos + n).min(self.text.len());

        for &byte in &self.text.as_bytes()[self.pos..end] {
            if byte == b'\n' {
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

    pub fn stage_clear(&self) {
        *self.token.borrow_mut() = None;
    }

    pub fn take_delim(&self) -> Option<char> {
        let delim = (*self.delim.borrow_mut()).take();
        if delim.is_some() {
            self.reader.borrow_mut().consume(1);
        }

        delim
    }

    pub fn peek_delim(&self) -> Option<char> {
        *self.delim.borrow()
    }

    pub fn stage_token(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        let tok = self.next_token_with(max_size, true)?;
        *self.token.borrow_mut() = Some(tok);

        Ok(tok)
    }

    pub fn get_char(&self) -> Result<char, Box<dyn Error>> {
        let mut reader = self.reader.borrow_mut();
        let (buffer, _, position) = skip_whitespace(&mut reader)?;

        self.last_position.set(position);

        let byte = buffer[0];
        reader.consume(1);

        Ok(byte as char)
    }

    /// Peek at the next non-whitespace character without consuming it.
    pub fn peek_char(&self) -> Result<char, Box<dyn Error>> {
        let mut reader = self.reader.borrow_mut();
        let (buffer, _, _) = skip_whitespace(&mut reader)?;

        Ok(buffer[0] as char)
    }

    pub fn next_token(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        self.next_token_with(max_size, false)
    }

    /// Like [`Parser::next_token`], for names that become shell/Python variables
    /// (`=> NAME`). Rejects a leading digit, which no emitter can express.
    pub fn next_ident(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        let tok = self.next_token(max_size)?;
        self.check_ident(tok)
    }

    pub fn check_ident(&self, tok: &'a str) -> Result<&'a str, Box<dyn std::error::Error>> {
        if tok.starts_with(|c: char| c.is_ascii_digit()) {
            return self.fail_with_help(
                format!("invalid variable name `{tok}`"),
                "variable names cannot start with a digit",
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
            let (buffer, skipped, _) = skip_whitespace(&mut reader)?;
            if skipped > 0 && buf_len > 0 {
                word = self.pool.push(str::from_utf8(&buf[..len])?);
                byte = Some(' ');
                break;
            }

            for &b in buffer {
                if b == b'#' {
                    byte = Some(' ');
                    break;
                }

                if !b.is_ascii_alphanumeric() && b != b'_' && !(allow_hyphen && b == b'-') {
                    byte = Some(b as char);
                    break;
                }

                // consume, but error anyway, won't take a partial word
                // from a longer word, so just expect to handle it
                if len >= max_size {
                    let position = reader.position();
                    drop(reader);
                    return Err(self.error_at_help(
                        position,
                        format!("word exceeds {max_size} bytes"),
                        Some("shorten the token or split it".to_string()),
                    ));
                }

                len += 1;
            }

            let new = len - buf_len;

            if byte.is_some() {
                buf[buf_len..len].copy_from_slice(&buffer[..new]);
                word = str::from_utf8(&buf[..len])?;
                reader.consume(new);
                break;
            }

            buf[buf_len..len].copy_from_slice(&buffer[..new]);
            buf_len = len;
            reader.consume(new);
        }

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

    pub fn expect_whitespace(&self) -> Result<(), Box<dyn Error>> {
        if self.token.borrow().is_none() {
            return Ok(());
        }

        let (position, found, skipped) = {
            let mut reader = self.reader.borrow_mut();
            let (buffer, skipped, position) = skip_whitespace(&mut reader)?;
            (position, buffer[0] as char, skipped)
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

        match quote {
            '\'' => parse_lit(&mut self.reader.borrow_mut(), self.pool),
            '"' => parse_unesc(&mut self.reader.borrow_mut(), self.pool),
            _ => Err(self.error_at_help(
                position,
                format!("expected a quoted string, found '{quote}'"),
                Some("wrap the value in single or double quotes".to_string()),
            )),
        }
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

    /// Return an error at the current position.
    pub fn fail<T>(&self, message: impl Into<String>) -> Result<T, Box<dyn Error>> {
        Err(self.error(message))
    }

    /// Return an error at the current position with a hint.
    pub fn fail_with_help<T>(
        &self,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Result<T, Box<dyn Error>> {
        Err(self.error_at_help(self.reader.borrow().position(), message, Some(help.into())))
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

fn comment_end(buffer: &[u8]) -> usize {
    buffer
        .iter()
        .position(|&b| b == b'\n')
        .map(|i| i + 1)
        .unwrap_or(buffer.len())
}

// Changed: Added pool and overflows as separate arguments
fn parse_lit<'a>(reader: &mut Source, pool: &'a StringPool) -> Result<&'a str, Box<dyn Error>> {
    let mut ilubsm = [0u8; 1024];
    let mut len: usize = 0;
    let mut hold: Option<String> = None;

    loop {
        let (consumed, found_quote) = {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                return Err("unterminated string: missing closing quote".into());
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
fn parse_unesc<'a>(reader: &mut Source, pool: &'a StringPool) -> Result<&'a str, Box<dyn Error>> {
    let mut ilubsm = [0u8; 1024];
    let mut len: usize = 0;
    let mut hold: Option<String> = None;
    let mut escaped = false;

    loop {
        let b = reader.fill_buf()?;
        if b.is_empty() {
            return Err("unterminated string: missing closing quote".into());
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
    hold: Option<String>,
    buf: &[u8],
    len: usize,
) -> Result<&'a str, Box<dyn std::error::Error>> {
    let s_from_buf = std::str::from_utf8(&buf[..len])?;

    if let Some(mut s) = hold {
        if s.len() + s_from_buf.len() > u32::MAX as usize {
            return Err("String size exceeds maximum u32 limit".into());
        }
        s.push_str(s_from_buf);
        let result: &'a str = pool.add_spill(s);
        Ok(result)
    } else {
        let result: &'a str = pool.push(s_from_buf);
        Ok(result)
    }
}

fn push_byte(hold: &mut Option<String>, buf: &mut [u8; 1024], len: &mut usize, byte: u8) {
    if let Some(s) = hold {
        s.push(byte as char);
    } else if *len < 1024 {
        buf[*len] = byte;
        *len += 1;
    } else {
        // Local buffer full: promote to owned String
        let mut s = String::with_capacity(2048);
        s.push_str(std::str::from_utf8(buf).unwrap_or(""));
        s.push(byte as char);
        *hold = Some(s);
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

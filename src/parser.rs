use crate::types::StringPool;
use std::cell::RefCell;
use std::error::Error;
use std::io::{self, BufRead, BufReader, Read};

pub static PARSER_EXPECT: &str = "This parser:: variant should not return Option::None";

// enum ParserError<'a> {
//     EofReached,
//     ExpectGot(usize),
//     ExpectFound(&'a str),
// }
//

pub struct Parser<'a> {
    reader: RefCell<BufReader<Box<dyn Read>>>,
    pool: &'a StringPool,
    token: RefCell<Option<&'a str>>,
    delim: RefCell<Option<char>>,
}

impl<'a> Parser<'a> {
    pub fn new(reader: BufReader<Box<dyn Read>>, pool: &'a StringPool) -> Self {
        Self {
            reader: RefCell::new(reader),
            pool,
            token: RefCell::new(None),
            delim: RefCell::new(None),
        }
    }

    pub fn stage_clear(&self) {
        *self.token.borrow_mut() = None;
    }

    pub fn stage_peek(&self) -> Option<&'a str> {
        *self.token.borrow()
    }

    pub fn take_delim(&self) -> Option<char> {
        let delim = (*self.delim.borrow_mut()).take();
        if delim.is_some() {
            self.reader.borrow_mut().consume(1);
        }

        delim
    }

    pub fn peek_delim(&self) -> Option<char> {
        *self.delim.borrow_mut()
    }

    pub fn stage_token(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        let tok = self.next_token_with(max_size, true)?;
        *self.token.borrow_mut() = Some(tok);

        Ok(tok)
    }

    pub fn get_char(&self) -> Result<char, Box<dyn Error>> {
        let mut reader = self.reader.borrow_mut();
        let (buffer, _) = skip_whitespace(&mut reader)?;

        let byte = buffer[0];
        reader.consume(1);

        Ok(byte as char)
    }

    pub fn next_token(&self, max_size: usize) -> Result<&'a str, Box<dyn std::error::Error>> {
        self.next_token_with(max_size, false)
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
            let (buffer, skipped) = skip_whitespace(&mut reader)?;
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
                    return Err(format!("Word exceeds {max_size} bytes").into());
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
            Err(format!("Expected '{}', found '{}'", target, char).into())
        }
    }

    pub fn expect_whitespace(&self) -> Result<(), Box<dyn Error>> {
        if self.token.borrow().is_none() {
            return Ok(());
        }
        let mut reader = self.reader.borrow_mut();
        let (buffer, skipped) = skip_whitespace(&mut reader)?;

        if skipped > 0 {
            Ok(())
        } else {
            Err(format!("Expected whitespace, found '{}'", buffer[0] as char).into())
        }
    }

    pub fn expect_string(&self) -> Result<&'a str, Box<dyn Error>> {
        let quote = self.get_char()?;
        let mut reader = self.reader.borrow_mut();

        match quote {
            '\'' => parse_lit(&mut reader, self.pool),
            '"' => parse_unesc(&mut reader, self.pool),
            _ => Err(format!("Expected quote for string value, found {}", quote).into()),
        }
    }

    pub fn expect_bool(&self) -> Result<bool, Box<dyn Error>> {
        let buf = &mut [0u8; 8];
        let w = self.next_token_ephemeral(buf, 5, false)?;

        match w {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err("Expected boolean".into()),
        }
    }
}

fn skip_whitespace(reader: &mut BufReader<Box<dyn Read>>) -> io::Result<(&[u8], usize)> {
    let mut skipped = 0;
    let mut in_comment = false;

    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Unexpected EOF",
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

        return Ok((reader.fill_buf()?, skipped));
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
fn parse_lit<'a>(
    reader: &mut BufReader<Box<dyn Read>>,
    pool: &'a StringPool,
) -> Result<&'a str, Box<dyn Error>> {
    let mut ilubsm = [0u8; 1024];
    let mut len: usize = 0;
    let mut hold: Option<String> = None;

    loop {
        let (consumed, found_quote) = {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                return Err("Unterminated string".into());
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
fn parse_unesc<'a>(
    reader: &mut BufReader<Box<dyn Read>>,
    pool: &'a StringPool,
) -> Result<&'a str, Box<dyn Error>> {
    let mut ilubsm = [0u8; 1024];
    let mut len: usize = 0;
    let mut hold: Option<String> = None;
    let mut escaped = false;

    loop {
        let b = reader.fill_buf()?;
        if b.is_empty() {
            return Err("Unterminated string".into());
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

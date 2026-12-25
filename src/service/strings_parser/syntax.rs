//! Grammar of `.strings` files, matched against Foundation's old-style plist parser.

use super::{StringsEntry, parse_err};
use crate::error::XcStringsError;

/// Foundation decodes octal escapes above `\177` as NeXTSTEP, not Latin-1.
/// `\376` and `\377` have no mapping and are rejected there too.
const NEXTSTEP_HIGH: &str = "\u{a0}ÀÁÂÃÄÅÇÈÉÊËÌÍÎÏÐÑÒÓÔÕÖÙÚÛÜÝÞµ×÷©¡¢£⁄¥ƒ§¤’“«‹›ﬁﬂ®–†‡·¦¶•‚„”»…‰¬¿¹ˋ´ˆ˜¯˘˙¨²˚¸³˝˛ˇ—±¼½¾àáâãäåçèéêëìÆíªîïðñŁØŒºòóôõöæùúûıüýłøœßþÿ";

/// Parse `.strings` file content into entries.
pub fn parse_strings(content: &str) -> Result<Vec<StringsEntry>, XcStringsError> {
    let mut cursor = Cursor {
        rest: content,
        line: 1,
    };
    let mut entries = Vec::new();
    let mut comment = None;
    loop {
        cursor.skip_trivia(&mut comment)?;
        let Some(next) = cursor.peek() else {
            return Ok(entries);
        };
        if is_separator(next) {
            cursor.bump();
            continue;
        }
        let Some(key) = cursor.string()? else {
            return Err(parse_err(
                cursor.line,
                format!("unexpected character '{next}'"),
            ));
        };
        let mut inner_comment = None;
        let value = cursor.value_after_key(&key, &mut inner_comment)?;
        entries.push(StringsEntry {
            key,
            value,
            comment: comment.take().or(inner_comment),
        });
    }
}

/// Characters that may stand between entries without changing any text.
/// Foundation stops reading at some of them; continuing keeps the later entries.
fn is_separator(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            ';' | ',' | '{' | '}' | '(' | ')' | '\u{feff}' | '\u{200b}'
        )
}

fn is_unquoted(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-' | '$' | '/' | ':')
}

struct Cursor<'a> {
    rest: &'a str,
    line: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.rest = &self.rest[ch.len_utf8()..];
        // CRLF counts once, on its '\n'.
        if ch == '\n' || (ch == '\r' && self.peek() != Some('\n')) {
            self.line += 1;
        }
        Some(ch)
    }

    fn eat(&mut self, token: &str) -> bool {
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// Skip whitespace and comments; the last comment replaces `comment`.
    fn skip_trivia(&mut self, comment: &mut Option<String>) -> Result<(), XcStringsError> {
        loop {
            if self.eat("/*") {
                let text = self.block_comment()?;
                *comment = (!text.is_empty()).then_some(text);
            } else if self.eat("//") {
                let text = self.line_comment();
                *comment = (!text.starts_with("MARK:")).then_some(text);
            } else if self.peek().is_some_and(char::is_whitespace) {
                self.bump();
            } else {
                return Ok(());
            }
        }
    }

    fn block_comment(&mut self) -> Result<String, XcStringsError> {
        let mut text = String::new();
        while !self.eat("*/") {
            text.push(self.bump().ok_or_else(|| self.unexpected_end())?);
        }
        Ok(text.trim().to_owned())
    }

    fn line_comment(&mut self) -> String {
        let mut text = String::new();
        while let Some(ch) = self.bump() {
            if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                break;
            }
            text.push(ch);
        }
        text.trim().to_owned()
    }

    /// Read `= value ;`, or `;` alone, which gives the key as its own value.
    fn value_after_key(
        &mut self,
        key: &str,
        comment: &mut Option<String>,
    ) -> Result<String, XcStringsError> {
        self.skip_trivia(comment)?;
        if self.eat(";") {
            return Ok(key.to_owned());
        }
        if !self.eat("=") {
            return Err(match self.peek() {
                Some(ch) => parse_err(self.line, format!("expected '=' after key, found '{ch}'")),
                None => self.unexpected_end(),
            });
        }
        self.skip_trivia(comment)?;
        let Some(value) = self.string()? else {
            return Err(parse_err(self.line, "expected a string after '='"));
        };
        self.skip_trivia(comment)?;
        if !self.eat(";") {
            return Err(parse_err(self.line, "missing ';' after value"));
        }
        Ok(value)
    }

    fn string(&mut self) -> Result<Option<String>, XcStringsError> {
        match self.peek() {
            Some(quote @ ('"' | '\'')) => {
                self.bump();
                self.quoted(quote).map(Some)
            }
            Some(ch) if is_unquoted(ch) => {
                let end = self
                    .rest
                    .find(|ch| !is_unquoted(ch))
                    .unwrap_or(self.rest.len());
                let (text, rest) = self.rest.split_at(end);
                self.rest = rest;
                Ok(Some(text.to_owned()))
            }
            _ => Ok(None),
        }
    }

    fn quoted(&mut self, quote: char) -> Result<String, XcStringsError> {
        let mut text = String::new();
        loop {
            match self.bump().ok_or_else(|| self.unexpected_end())? {
                '\\' => text.push(self.escape()?),
                ch if ch == quote => return Ok(text),
                ch => text.push(ch),
            }
        }
    }

    fn escape(&mut self) -> Result<char, XcStringsError> {
        if matches!(self.peek(), Some('0'..='7')) {
            return self.octal_escape();
        }
        let ch = self.bump().ok_or_else(|| self.unexpected_end())?;
        Ok(match ch {
            'a' => '\u{7}',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\u{b}',
            'U' => return self.unicode_escape(),
            // Foundation drops the backslash of every other escape.
            other => other,
        })
    }

    fn octal_escape(&mut self) -> Result<char, XcStringsError> {
        // Like Foundation, keep only the low byte of values above \377.
        let (code, _) = self.digits(3, 8);
        let byte = (code & 0xFF) as u8;
        if byte.is_ascii() {
            return Ok(char::from(byte));
        }
        NEXTSTEP_HIGH
            .chars()
            .nth(usize::from(byte - 0x80))
            .ok_or_else(|| parse_err(self.line, format!("undefined octal escape: \\{byte:o}")))
    }

    fn unicode_escape(&mut self) -> Result<char, XcStringsError> {
        let code = self.utf16_unit()?;
        if (0xD800..0xDC00).contains(&code) {
            let low = if self.eat("\\U") {
                Some(self.utf16_unit()?)
            } else {
                None
            };
            return low
                .filter(|low| (0xDC00..0xE000).contains(low))
                .and_then(|low| char::from_u32(0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00)))
                .ok_or_else(|| {
                    parse_err(
                        self.line,
                        format!("high surrogate U+{code:04X} without low surrogate"),
                    )
                });
        }
        char::from_u32(code)
            .ok_or_else(|| parse_err(self.line, format!("invalid unicode: U+{code:04X}")))
    }

    fn utf16_unit(&mut self) -> Result<u32, XcStringsError> {
        match self.digits(4, 16) {
            (_, 0) => Err(parse_err(self.line, "\\U escape needs a hex digit")),
            (code, _) => Ok(code),
        }
    }

    /// Read up to `max` digits; returns their value and how many there were.
    fn digits(&mut self, max: usize, radix: u32) -> (u32, usize) {
        let mut value = 0;
        let mut count = 0;
        while count < max
            && let Some(digit) = self.peek().and_then(|ch| ch.to_digit(radix))
        {
            value = value * radix + digit;
            count += 1;
            self.bump();
        }
        (value, count)
    }

    fn unexpected_end(&self) -> XcStringsError {
        parse_err(self.line, "unexpected end of input")
    }
}

#[cfg(test)]
#[path = "syntax_tests.rs"]
mod tests;

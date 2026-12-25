//! Plist reading shared by all levels of a `.stringsdict` file.

use quick_xml::Reader;
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::Event;

use crate::error::XcStringsError;

/// `<string/>` must read like `<string></string>`: a skipped empty element would
/// hand its key the value of the next one.
pub(super) fn reader(content: &str) -> Reader<&[u8]> {
    let mut reader = Reader::from_str(content);
    reader.config_mut().expand_empty_elements = true;
    reader
}

/// Events we care about when iterating dict contents.
pub(super) enum SignificantEvent {
    Key(String),
    EndTag,
    Eof,
}

pub(super) fn read_next_significant_event(
    reader: &mut Reader<&[u8]>,
) -> Result<SignificantEvent, XcStringsError> {
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) if e.name().as_ref() == "key" => {
                let text = read_text_content(reader)?;
                return Ok(SignificantEvent::Key(text));
            }
            Ok(Event::End(_)) => return Ok(SignificantEvent::EndTag),
            Ok(Event::Eof) => return Ok(SignificantEvent::Eof),
            Err(e) => return Err(XcStringsError::StringsdictParse(e.to_string())),
            _ => {}
        }
    }
}

/// Read text content until the closing tag.
pub(super) fn read_text_content(reader: &mut Reader<&[u8]>) -> Result<String, XcStringsError> {
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Text(ref e)) => {
                text.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(ref e)) => {
                let name = e.as_ref();
                if let Some(resolved) = resolve_xml_entity(name) {
                    text.push_str(resolved);
                } else if let Ok(Some(ch)) = e.resolve_char_ref() {
                    text.push(ch);
                } else {
                    return Err(XcStringsError::StringsdictParse(format!(
                        "unknown XML entity: &{name};"
                    )));
                }
            }
            Ok(Event::CData(ref e)) => {
                text.push_str(e.as_ref());
            }
            Ok(Event::End(_)) => return Ok(text),
            Ok(Event::Eof) => {
                return Err(XcStringsError::StringsdictParse(
                    "unexpected EOF in text content".into(),
                ));
            }
            Err(e) => return Err(XcStringsError::StringsdictParse(e.to_string())),
            _ => {}
        }
    }
}

/// Enter the value that follows a key. A value of another type is skipped whole
/// and gives `false`, so that it cannot take the place of a later value.
pub(super) fn enter_value(
    reader: &mut Reader<&[u8]>,
    tag_name: &str,
) -> Result<bool, XcStringsError> {
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) if e.name().as_ref() == tag_name => return Ok(true),
            Ok(Event::Start(ref e)) if e.name().as_ref() != "key" => {
                return match reader.read_to_end(e.name()) {
                    Ok(_) => Ok(false),
                    Err(e) => Err(XcStringsError::StringsdictParse(e.to_string())),
                };
            }
            Ok(Event::Start(_) | Event::End(_)) => {
                return Err(XcStringsError::StringsdictParse(
                    "key without a value".into(),
                ));
            }
            Ok(Event::Eof) => {
                return Err(XcStringsError::StringsdictParse(format!(
                    "unexpected EOF waiting for <{tag_name}>"
                )));
            }
            Err(e) => return Err(XcStringsError::StringsdictParse(e.to_string())),
            _ => {}
        }
    }
}

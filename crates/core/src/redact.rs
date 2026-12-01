//! Parse failures rendered without the data they failed on.
//!
//! serde's standard messages quote the offending value (`invalid type: string "...", expected
//! u32`), which for stored or imported data can be a card field, a lorebook entry or a secret.
//! Error chains reach log fields, so a cause that wraps a parse failure keeps the kind of
//! failure, what was expected and where, and drops the value.

use serde_json::error::Category;

/// The serde message forms that quote the input, as the label kept in their place.
const QUOTING_FORMS: [(&str, &str); 4] = [
    ("invalid type: ", "invalid type"),
    ("invalid value: ", "invalid value"),
    ("unknown variant ", "unknown variant"),
    ("unknown field ", "unknown field"),
];

const EXPECTED: &str = ", expected ";

/// `message`, a serde deserialization message, with the quoted input removed.
///
/// serde's quoting forms (`invalid type`, `invalid value`, `unknown variant`, `unknown field`)
/// keep their label and the `, expected ...` part, which serde builds from the target type, not
/// from the input; the last `, expected ` is the boundary, because the quoted value may itself
/// contain one. Every other message is returned unchanged: serde's remaining messages name
/// fields of the target type or counts, and a parser's syntax messages name what it expected.
/// The ceiling is a third-party deserializer's custom message, which passes through as written.
pub fn serde_message(message: &str) -> String {
    let Some((_, label)) = QUOTING_FORMS
        .iter()
        .find(|(prefix, _)| message.starts_with(prefix))
    else {
        return message.to_owned();
    };
    match message.rfind(EXPECTED) {
        Some(at) => format!("{label}{}", &message[at..]),
        None => (*label).to_owned(),
    }
}

/// A [`serde_json::Error`] as a cause that does not quote the data it failed on.
///
/// Data errors keep their kind, the expected type and the position; syntax and end-of-input
/// errors name only what the parser expected, so they are kept whole. Neither `Display` nor
/// `Debug` shows the original message.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct JsonError {
    message: String,
}

impl From<serde_json::Error> for JsonError {
    fn from(error: serde_json::Error) -> Self {
        let message = match error.classify() {
            Category::Data => serde_message(&error.to_string()),
            Category::Io | Category::Syntax | Category::Eof => error.to_string(),
        };
        Self { message }
    }
}

#[cfg(test)]
mod tests {
    use super::{JsonError, serde_message};

    const SECRET: &str = "a lorebook entry, expected nothing";

    #[test]
    fn a_wrongly_typed_value_keeps_the_expected_type_and_position_but_not_the_value() {
        let error = serde_json::from_str::<Vec<u32>>(&format!("[1, {:?}]", SECRET)).unwrap_err();

        let shown = JsonError::from(error);

        assert_eq!(
            shown.to_string(),
            "invalid type, expected u32 at line 1 column 40"
        );
        assert!(!format!("{shown:?}").contains("lorebook"), "{shown:?}");
    }

    #[test]
    fn an_unknown_variant_drops_the_name_it_was_given() {
        #[derive(Debug, serde::Deserialize)]
        enum Mode {
            Plain,
        }
        let error = serde_json::from_str::<Mode>(&format!("{SECRET:?}")).unwrap_err();

        let shown = JsonError::from(error).to_string();

        assert_eq!(
            shown,
            "unknown variant, expected `Plain` at line 1 column 36"
        );
    }

    #[test]
    fn a_syntax_error_is_kept_whole() {
        let error = serde_json::from_str::<Vec<u32>>("[1,").unwrap_err();

        assert_eq!(
            JsonError::from(error).to_string(),
            "EOF while parsing a value at line 1 column 3"
        );
    }

    #[test]
    fn a_message_that_quotes_nothing_is_unchanged() {
        assert_eq!(
            serde_message("missing field `name`"),
            "missing field `name`"
        );
        assert_eq!(
            serde_message("invalid length 2, expected 3 elements"),
            "invalid length 2, expected 3 elements"
        );
    }

    #[test]
    fn a_toml_type_error_drops_the_value() {
        assert_eq!(
            serde_message(&format!("invalid type: string {SECRET:?}, expected u32")),
            "invalid type, expected u32"
        );
    }
}

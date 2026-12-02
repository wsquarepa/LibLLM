//! The text a file's bytes are attached as.

use super::error::FileError;

/// The text of `bytes`, read from the file `name`. Magic bytes decide first: a PDF is attached
/// as its extracted text, and any other detected type that is not text is refused. Anything
/// else is attached when it is valid UTF-8, whatever its extension.
///
/// Fails with [`FileError::Unsupported`] for a binary, invalid UTF-8 or a PDF that cannot be
/// parsed, and with [`FileError::PdfNoText`] for a PDF whose extracted text is blank.
pub(super) fn classify(name: &str, bytes: &[u8]) -> Result<String, FileError> {
    let unsupported = || FileError::Unsupported {
        name: name.to_owned(),
    };
    if let Some(kind) = infer::get(bytes) {
        let mime = kind.mime_type();
        if mime == "application/pdf" {
            return pdf_text(name, bytes);
        }
        if !mime.starts_with("text/") {
            return Err(unsupported());
        }
    }
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| unsupported())
}

fn pdf_text(name: &str, bytes: &[u8]) -> Result<String, FileError> {
    let text = pdf_extract::extract_text_from_mem(bytes).map_err(|error| {
        // The refusal's wording is fixed, so the parser's reason is kept in the log.
        tracing::info!(name, error = %error, result = "malformed", "files.pdf.extract");
        FileError::Unsupported {
            name: name.to_owned(),
        }
    })?;
    if text.trim().is_empty() {
        return Err(FileError::PdfNoText {
            name: name.to_owned(),
        });
    }
    Ok(text)
}

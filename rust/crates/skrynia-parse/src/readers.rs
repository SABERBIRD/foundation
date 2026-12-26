//! `docs.READERS`: which reader opens which kind of file, with its name and version.

use crate::text::Read;

/// `(reader name, version)` for a sniffed kind, or `None` when no reader opens it.
pub fn reader_for(kind: &str) -> Option<(&'static str, u32)> {
    Some(match kind {
        "text" => ("text", 1),
        "html" => ("html", 1),
        "rtf" => ("rtf", 1),
        "docx" => ("docx", 1),
        "xlsx" => ("xlsx", 1),
        "pptx" => ("pptx", 1),
        "odt" | "ods" | "odp" => ("odf", 1),
        "pdf" => crate::pdf::READER,
        "eml" => ("eml", 1),
        _ => return None,
    })
}

/// Read a file of a kind [`reader_for`] knows. The error is the message a flag shows.
pub fn read(kind: &str, data: Vec<u8>) -> Result<Read, String> {
    let xml = |r: Result<Read, crate::office::XmlError>| r.map_err(|e| e.to_string());
    match kind {
        "text" => Ok(crate::text::read_text(&data)),
        "html" => Ok(crate::text::read_html(&data)),
        "rtf" => Ok(crate::text::read_rtf(&data)),
        "docx" => xml(crate::office::read_docx(data)),
        "xlsx" => xml(crate::office::read_xlsx(data)),
        "pptx" => xml(crate::office::read_pptx(data)),
        "odt" | "ods" | "odp" => xml(crate::office::read_odf(data)),
        "pdf" => crate::pdf::read_pdf(&data),
        "eml" => crate::eml::read_eml(&data),
        other => Err(format!("no reader for {other}")),
    }
}

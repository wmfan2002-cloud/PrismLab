use super::*;
use std::io::{self, Read, Write};

pub(super) fn run() -> std::process::ExitCode {
    // The only setup before document input. Never emit panic payloads, file
    // paths, PDF strings or library errors from the helper to Lab diagnostics.
    std::panic::set_hook(Box::new(|_| {}));
    if prismlab_runtime::process::limit_pdf_helper_current_process(Default::default()).is_err() {
        let _ = send(&HelperOutput {
            protocol: 1,
            result: Err(PdfEvidenceError::LimitsUnavailable),
        });
        return std::process::ExitCode::FAILURE;
    }
    if send(&serde_json::json!({"protocol":1,"ready":true})).is_err() {
        return std::process::ExitCode::FAILURE;
    }
    let result = std::panic::catch_unwind(|| {
        let mut bytes = Vec::new();
        io::stdin()
            .lock()
            .take(MAX_INPUT_FRAME as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| PdfEvidenceError::HelperProtocol)?;
        if bytes.len() > MAX_INPUT_FRAME {
            return Err(PdfEvidenceError::SourceTooLarge);
        }
        let input: HelperInput =
            serde_json::from_slice(&bytes).map_err(|_| PdfEvidenceError::HelperProtocol)?;
        parse(input)
    })
    .unwrap_or(Err(PdfEvidenceError::ExtractionFailed));
    if send(&HelperOutput {
        protocol: 1,
        result,
    })
    .is_err()
    {
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn send(value: &impl Serialize) -> io::Result<()> {
    let mut encoded = serde_json::to_vec(value).map_err(|_| io::ErrorKind::InvalidData)?;
    if encoded.len() > MAX_PDF_RESULT_BYTES {
        encoded = serde_json::to_vec(&HelperOutput {
            protocol: 1,
            result: Err(PdfEvidenceError::OutputLimit),
        })
        .map_err(|_| io::ErrorKind::InvalidData)?;
    }
    encoded.push(b'\n');
    let mut out = io::stdout().lock();
    out.write_all(&encoded)?;
    out.flush()
}

fn parse(input: HelperInput) -> Result<ParsedPdf> {
    if input.protocol != 1
        || input.pages.is_empty()
        || input.pages.len() > MAX_PDF_REQUEST_PAGES
        || input.pages.contains(&0)
    {
        return Err(PdfEvidenceError::InvalidPage);
    }
    let bytes = STANDARD
        .decode(&input.pdf_base64)
        .map_err(|_| PdfEvidenceError::HelperProtocol)?;
    if bytes.len() > MAX_PDF_SOURCE_BYTES {
        return Err(PdfEvidenceError::SourceTooLarge);
    }
    let document = lopdf::Document::load_mem_with_options(
        &bytes,
        lopdf::LoadOptions {
            strict: true,
            ..Default::default()
        },
    )
    .map_err(|error| match error {
        lopdf::Error::InvalidPassword
        | lopdf::Error::Decryption(_)
        | lopdf::Error::UnsupportedSecurityHandler(_) => PdfEvidenceError::Encrypted,
        _ => PdfEvidenceError::InvalidPdf,
    })?;
    if document.is_encrypted() || document.was_encrypted() {
        return Err(PdfEvidenceError::Encrypted);
    }
    let page_count = document.get_pages().len();
    if page_count > MAX_PDF_PAGES as usize {
        return Err(PdfEvidenceError::PageLimit);
    }
    if input.pages.iter().any(|page| *page as usize > page_count) {
        return Err(PdfEvidenceError::InvalidPage);
    }
    let mut pages = Vec::new();
    for page in input.pages {
        let mut text = BoundedText::default();
        let mut output = pdf_extract::PlainTextOutput::new(&mut text as &mut dyn io::Write);
        let extracted = pdf_extract::output_doc_page(&document, &mut output, page);
        if text.exceeded {
            return Err(PdfEvidenceError::OutputLimit);
        }
        extracted.map_err(|_| PdfEvidenceError::ExtractionFailed)?;
        pages.push(ParsedPage {
            page,
            text: String::from_utf8(text.bytes).map_err(|_| PdfEvidenceError::ExtractionFailed)?,
        });
    }
    Ok(ParsedPdf {
        total_pages: page_count as u32,
        pages,
    })
}

#[derive(Default)]
struct BoundedText {
    bytes: Vec<u8>,
    exceeded: bool,
}
impl Write for BoundedText {
    fn write(&mut self, value: &[u8]) -> io::Result<usize> {
        if value.len() > MAX_PDF_PAGE_TEXT_BYTES.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        self.bytes.extend_from_slice(value);
        Ok(value.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

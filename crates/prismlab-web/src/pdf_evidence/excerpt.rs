use super::*;
use prismlab_application::{
    EvidenceLocation, MaterialIntegrityOrigin, PdfExcerptCursor, PdfTextStatus,
};

const SCALARS: usize = 4000;
const JSON_BYTES: usize = 20 * 1024;

fn cursor(page: &VerifiedPage, text_digest: &ContentDigest, next_byte: usize) -> PdfExcerptCursor {
    PdfExcerptCursor {
        owner: page.owner.clone(),
        material: page.material.clone(),
        content_digest: page.digest.clone(),
        page: page.page,
        extractor_id: PDF_EXTRACTOR_ID.into(),
        configuration_id: PDF_CONFIGURATION_ID.into(),
        text_digest: text_digest.clone(),
        next_byte: next_byte.to_string(),
    }
}

pub(super) fn make_excerpt(page: VerifiedPage, request: PdfExcerptRequest) -> Result<PdfExcerpt> {
    if request.page != page.page || page.page == 0 || page.page > page.total_pages {
        return Err(PdfEvidenceError::InvalidPage);
    }
    if page.text.len() > MAX_PDF_PAGE_TEXT_BYTES {
        return Err(PdfEvidenceError::OutputLimit);
    }
    let text_digest = digest(page.text.as_bytes());
    let start = if let Some(value) = request.cursor {
        let next = value
            .next_byte
            .parse::<usize>()
            .ok()
            .filter(|n| n.to_string() == value.next_byte)
            .ok_or(PdfEvidenceError::InvalidCursor)?;
        if value != cursor(&page, &text_digest, next)
            || next >= page.text.len()
            || !page.text.is_char_boundary(next)
        {
            return Err(PdfEvidenceError::InvalidCursor);
        }
        next
    } else {
        0
    };
    let mut end = page.text[start..]
        .char_indices()
        .nth(SCALARS)
        .map_or(page.text.len(), |(n, _)| start + n);
    loop {
        let result = PdfExcerpt {
            reference: MaterialEvidenceRef {
                owner: page.owner.clone(),
                material: page.material.clone(),
                content_digest: page.digest.clone(),
                integrity_origin: MaterialIntegrityOrigin::CapturedFile,
                location: EvidenceLocation::PdfPageText {
                    page: page.page,
                    extractor_id: PDF_EXTRACTOR_ID.into(),
                    configuration_id: PDF_CONFIGURATION_ID.into(),
                    text_digest: text_digest.clone(),
                    start_byte: start.to_string(),
                    end_byte: end.to_string(),
                    bbox: None,
                },
            },
            text: page.text[start..end].to_owned(),
            page: page.page,
            total_pages: page.total_pages,
            next_cursor: (end < page.text.len()).then(|| cursor(&page, &text_digest, end)),
            status: if page.text.is_empty() {
                PdfTextStatus::NoExtractableText
            } else {
                PdfTextStatus::Text
            },
        };
        if serde_json::to_vec(&result)
            .map_err(|_| PdfEvidenceError::OutputLimit)?
            .len()
            <= JSON_BYTES
        {
            return Ok(result);
        }
        let keep = result.text.chars().count() / 2;
        end = start
            + result
                .text
                .char_indices()
                .nth(keep)
                .map(|(n, _)| n)
                .ok_or(PdfEvidenceError::OutputLimit)?;
        if end <= start {
            return Err(PdfEvidenceError::OutputLimit);
        }
    }
}

pub(super) fn reference_page(reference: &MaterialEvidenceRef) -> Result<u32> {
    match &reference.location {
        EvidenceLocation::PdfPageText {
            page,
            extractor_id,
            configuration_id,
            bbox,
            ..
        } if *page > 0
            && extractor_id == PDF_EXTRACTOR_ID
            && configuration_id == PDF_CONFIGURATION_ID
            && reference.integrity_origin == MaterialIntegrityOrigin::CapturedFile
            && bbox.as_ref().is_none_or(|value| value.validate().is_ok()) =>
        {
            Ok(*page)
        }
        _ => Err(PdfEvidenceError::InvalidReference),
    }
}

pub(super) fn resolve(page: VerifiedPage, reference: MaterialEvidenceRef) -> Result<String> {
    let EvidenceLocation::PdfPageText {
        text_digest,
        start_byte,
        end_byte,
        ..
    } = &reference.location
    else {
        return Err(PdfEvidenceError::InvalidReference);
    };
    if reference_page(&reference)? != page.page
        || reference.owner != page.owner
        || reference.material != page.material
        || reference.content_digest != page.digest
        || *text_digest != digest(page.text.as_bytes())
    {
        return Err(PdfEvidenceError::InvalidReference);
    }
    let number = |value: &String| {
        value
            .parse::<usize>()
            .ok()
            .filter(|n| n.to_string() == *value)
            .ok_or(PdfEvidenceError::InvalidReference)
    };
    let start = number(start_byte)?;
    let end = number(end_byte)?;
    let span = page
        .text
        .get(start..end)
        .ok_or(PdfEvidenceError::InvalidReference)?;
    if span.chars().count() > SCALARS || span.len() > JSON_BYTES {
        return Err(PdfEvidenceError::InvalidReference);
    }
    Ok(span.to_owned())
}

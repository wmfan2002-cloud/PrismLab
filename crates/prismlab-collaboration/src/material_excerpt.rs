//! Bounded exact UTF-8 excerpts. This owns no controller lock and grants no
//! permission: callers obtain an authorized immutable reading plan, run this
//! outside the actor, then recheck control/ownership before publishing a result.

use std::{
    fmt,
    io::{Read, Seek, SeekFrom},
};

use prismlab_application::{
    EvidenceLocation, MaterialEvidenceOwner, MaterialEvidenceRef, MaterialIntegrityOrigin,
    MaterialRef, TextExcerpt, TextExcerptCursor, TextExcerptRequest, TextLineRange,
};

use crate::{MaterialBytes, material_integrity};

pub const MAX_EXCERPT_SOURCE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_EXCERPT_SCALARS: usize = 4_000;
pub const MAX_EXCERPT_LINES: u32 = 200;
/// The production transport must check its final envelope, not just the text.
pub const MAX_EXCERPT_WIRE_BYTES: usize = 64 * 1024;
/// Reserve space for JSON-string escaping and transport metadata. This is an
/// inner-result limit; the real producer still checks its final envelope.
pub const MAX_EXCERPT_JSON_BYTES: usize = 20 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialExcerptError {
    InvalidReference,
    InvalidRange,
    InvalidCursor,
    DigestUnavailable,
    SourceChanged,
    SourceTooLarge,
    ResponseTooLarge,
    NotText,
    Unreadable,
}

impl MaterialExcerptError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidReference => "invalid_evidence_reference",
            Self::InvalidRange => "invalid_line_range",
            Self::InvalidCursor => "invalid_excerpt_cursor",
            Self::DigestUnavailable => "capture_digest_unavailable",
            Self::SourceChanged => "material_digest_mismatch",
            Self::SourceTooLarge => "excerpt_source_too_large",
            Self::ResponseTooLarge => "excerpt_response_too_large",
            Self::NotText => "material_not_utf8_text",
            Self::Unreadable => "material_content_unavailable",
        }
    }
}

impl fmt::Display for MaterialExcerptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for MaterialExcerptError {}

type Result<T> = std::result::Result<T, MaterialExcerptError>;

/// Read the whole bounded source strictly before accepting any part of it as
/// text. Legacy file snapshots are not upgraded by computing their current hash.
pub fn material_text_excerpt(
    owner: MaterialEvidenceOwner,
    mut material: MaterialBytes,
    request: TextExcerptRequest,
) -> Result<TextExcerpt> {
    let (source, origin, expected) = verified_source(&owner, &mut material)?;
    let text = source.as_str();
    let reference = MaterialRef {
        material_id: material.view.material_id,
        version: material.view.version,
    };
    let (requested_start, requested_end, total_lines) = line_range(text, &request.range)?;
    let start = if let Some(cursor) = &request.cursor {
        if cursor.owner != owner
            || cursor.material != reference
            || cursor.content_digest != expected
            || cursor.range != request.range
        {
            return Err(MaterialExcerptError::InvalidCursor);
        }
        let next = cursor
            .next_byte
            .parse::<usize>()
            .ok()
            .filter(|n| n.to_string() == cursor.next_byte)
            .ok_or(MaterialExcerptError::InvalidCursor)?;
        if next < requested_start
            || next >= requested_end
            || !text.is_char_boundary(next)
            || (next > 0 && text.as_bytes()[next - 1] == b'\r' && text.as_bytes()[next] == b'\n')
        {
            return Err(MaterialExcerptError::InvalidCursor);
        }
        next
    } else {
        requested_start
    };
    let start_line = text.as_bytes()[..start]
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count() as u32
        + 1;
    let (mut end, mut end_line) = bounded_end(text, start, requested_end, start_line);
    loop {
        let next_cursor = (end < requested_end).then(|| TextExcerptCursor {
            owner: owner.clone(),
            material: reference.clone(),
            content_digest: expected.clone(),
            range: request.range.clone(),
            next_byte: end.to_string(),
        });
        let result = TextExcerpt {
            reference: MaterialEvidenceRef {
                owner: owner.clone(),
                material: reference.clone(),
                content_digest: expected.clone(),
                integrity_origin: origin,
                location: EvidenceLocation::TextSpan {
                    start_byte: start.to_string(),
                    end_byte: end.to_string(),
                },
            },
            text: text[start..end].to_owned(),
            start_line,
            end_line,
            total_lines,
            next_cursor,
        };
        let encoded =
            serde_json::to_vec(&result).map_err(|_| MaterialExcerptError::ResponseTooLarge)?;
        if encoded.len() <= MAX_EXCERPT_JSON_BYTES {
            return Ok(result);
        }
        let keep = result.text.chars().count() / 2;
        let mut shorter = start
            + result
                .text
                .char_indices()
                .nth(keep)
                .map(|(offset, _)| offset)
                .ok_or(MaterialExcerptError::ResponseTooLarge)?;
        if shorter > start
            && text.as_bytes()[shorter - 1] == b'\r'
            && text.as_bytes()[shorter] == b'\n'
        {
            shorter -= 1;
        }
        if shorter <= start || shorter >= end {
            return Err(MaterialExcerptError::ResponseTooLarge);
        }
        end = shorter;
        let piece = &text[start..end];
        end_line = start_line + piece.bytes().filter(|&byte| byte == b'\n').count() as u32
            - u32::from(piece.ends_with('\n'));
    }
}

/// Resolve a stored or client-proposed reference against the original captured
/// bytes. Byte positions never come from a rendered browser selection alone.
pub fn verify_material_text_reference(
    owner: MaterialEvidenceOwner,
    mut material: MaterialBytes,
    reference: &MaterialEvidenceRef,
) -> Result<String> {
    let (text, origin, digest) = verified_source(&owner, &mut material)?;
    if reference.owner != owner
        || reference.material.material_id != material.view.material_id
        || reference.material.version != material.view.version
        || reference.content_digest != digest
        || reference.integrity_origin != origin
    {
        return Err(MaterialExcerptError::InvalidReference);
    }
    let EvidenceLocation::TextSpan {
        start_byte,
        end_byte,
    } = &reference.location
    else {
        return Err(MaterialExcerptError::InvalidReference);
    };
    let number = |value: &str| {
        value
            .parse::<usize>()
            .ok()
            .filter(|n| n.to_string() == value)
            .ok_or(MaterialExcerptError::InvalidReference)
    };
    let start = number(start_byte)?;
    let end = number(end_byte)?;
    if start >= end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
        || [start, end].into_iter().any(|n| {
            n > 0
                && n < text.len()
                && text.as_bytes()[n - 1] == b'\r'
                && text.as_bytes()[n] == b'\n'
        })
    {
        return Err(MaterialExcerptError::InvalidReference);
    }
    let piece = &text[start..end];
    if piece.chars().count() > MAX_EXCERPT_SCALARS
        || piece.split_inclusive('\n').count() > MAX_EXCERPT_LINES as usize
        || serde_json::to_vec(&json_text_reference(reference, piece))
            .map_err(|_| MaterialExcerptError::ResponseTooLarge)?
            .len()
            > MAX_EXCERPT_JSON_BYTES
    {
        return Err(MaterialExcerptError::ResponseTooLarge);
    }
    Ok(piece.into())
}
fn json_text_reference(reference: &MaterialEvidenceRef, text: &str) -> serde_json::Value {
    serde_json::json!({"reference":reference,"text":text})
}

fn verified_source(
    owner: &MaterialEvidenceOwner,
    material: &mut MaterialBytes,
) -> Result<(
    String,
    MaterialIntegrityOrigin,
    prismlab_application::ContentDigest,
)> {
    for id in [
        &owner.project_id,
        &owner.conversation_id,
        &material.view.material_id,
    ] {
        crate::valid_id(id).map_err(|_| MaterialExcerptError::InvalidReference)?;
    }
    let version = material
        .view
        .version
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && *n < i64::MAX as u64)
        .ok_or(MaterialExcerptError::InvalidReference)?;
    if version.to_string() != material.view.version {
        return Err(MaterialExcerptError::InvalidReference);
    }
    let origin = match material.view.kind.as_str() {
        "markdown" => MaterialIntegrityOrigin::AuthoritativeInlineRecord,
        "workspace_file" if material.view.content.preview == "text" => {
            MaterialIntegrityOrigin::CapturedFile
        }
        _ => return Err(MaterialExcerptError::NotText),
    };
    let expected = material
        .expected_digest
        .take()
        .ok_or(MaterialExcerptError::DigestUnavailable)?;
    let data = match origin {
        MaterialIntegrityOrigin::AuthoritativeInlineRecord => {
            let data = material
                .text
                .take()
                .ok_or(MaterialExcerptError::Unreadable)?;
            if data.len() > MAX_EXCERPT_SOURCE_BYTES {
                return Err(MaterialExcerptError::SourceTooLarge);
            }
            if material.view.content.text.as_deref().map(str::as_bytes) != Some(data.as_slice()) {
                return Err(MaterialExcerptError::SourceChanged);
            }
            data
        }
        MaterialIntegrityOrigin::CapturedFile => {
            let mut file = material
                .file
                .take()
                .ok_or(MaterialExcerptError::Unreadable)?;
            let length = file
                .metadata()
                .map_err(|_| MaterialExcerptError::Unreadable)?
                .len();
            if length > MAX_EXCERPT_SOURCE_BYTES as u64 {
                return Err(MaterialExcerptError::SourceTooLarge);
            }
            file.seek(SeekFrom::Start(0))
                .map_err(|_| MaterialExcerptError::Unreadable)?;
            read_bounded(file, length)?
        }
    };
    if data.len().to_string() != material.view.content.byte_length
        || material_integrity::digest(&data) != expected
    {
        return Err(MaterialExcerptError::SourceChanged);
    }
    let text = String::from_utf8(data).map_err(|_| MaterialExcerptError::NotText)?;
    if text.contains('\0') {
        return Err(MaterialExcerptError::NotText);
    }
    Ok((text, origin, expected))
}

fn read_bounded(source: impl Read, length_hint: u64) -> Result<Vec<u8>> {
    if length_hint > MAX_EXCERPT_SOURCE_BYTES as u64 {
        return Err(MaterialExcerptError::SourceTooLarge);
    }
    let mut data = Vec::with_capacity(length_hint as usize);
    source
        .take(MAX_EXCERPT_SOURCE_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| MaterialExcerptError::Unreadable)?;
    if data.len() > MAX_EXCERPT_SOURCE_BYTES {
        return Err(MaterialExcerptError::SourceTooLarge);
    }
    Ok(data)
}

/// No per-line Vec/index: even a 16 MiB all-newline source uses O(1) range state.
fn line_range(text: &str, range: &TextLineRange) -> Result<(usize, usize, u32)> {
    if range.start_line == 0 || range.end_line.is_some_and(|end| end < range.start_line) {
        return Err(MaterialExcerptError::InvalidRange);
    }
    let mut offset = 0;
    let mut total = 0;
    let mut start = None;
    let mut end = None;
    for line in text.split_inclusive('\n') {
        total += 1;
        if total == range.start_line {
            start = Some(offset);
        }
        offset += line.len();
        if range.end_line == Some(total) {
            end = Some(offset);
        }
    }
    let start = start.ok_or(MaterialExcerptError::InvalidRange)?;
    let end = if range.end_line.is_some() {
        end.ok_or(MaterialExcerptError::InvalidRange)?
    } else {
        offset
    };
    Ok((start, end, total))
}

fn bounded_end(text: &str, start: usize, requested_end: usize, start_line: u32) -> (usize, u32) {
    let mut chars = text[start..requested_end].char_indices().peekable();
    let mut scalar_count = 0;
    let mut line = start_line;
    let mut last_line = start_line;
    let mut end = start;
    while let Some((index, ch)) = chars.next() {
        let crlf = ch == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n');
        let cost = if crlf { 2 } else { 1 };
        if scalar_count + cost > MAX_EXCERPT_SCALARS {
            break;
        }
        scalar_count += cost;
        last_line = line;
        end = start + index + ch.len_utf8();
        if crlf && let Some((next, lf)) = chars.next() {
            end = start + next + lf.len_utf8();
        }
        if ch == '\n' || crlf {
            line += 1;
            if line - start_line == MAX_EXCERPT_LINES {
                break;
            }
        }
    }
    (end, last_line)
}

#[cfg(test)]
#[path = "material_excerpt/tests.rs"]
mod tests;

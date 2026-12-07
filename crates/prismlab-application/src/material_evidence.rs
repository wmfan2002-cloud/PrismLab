//! Exact content identities. A well-formed digest is not authorization or proof
//! by itself: trusted capture/reading boundaries must bind it to actual bytes.

use serde::{Deserialize, Deserializer, Serialize};

/// Canonical, lowercase SHA-256 hex, validated when reading persisted data too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct ContentDigest(String);

impl ContentDigest {
    /// Encode a SHA-256 result computed by a trusted hashing implementation.
    pub fn from_sha256(bytes: [u8; 32]) -> Self {
        Self(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ContentDigest {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("invalid SHA-256 content digest");
        }
        Ok(Self(value))
    }
}

impl<'de> Deserialize<'de> for ContentDigest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// Materials are conversation-owned; a material id alone is not a global name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialEvidenceOwner {
    pub project_id: String,
    pub conversation_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialIntegrityOrigin {
    CapturedFile,
    AuthoritativeInlineRecord,
}

/// Normalized page-space bounding box (`0.0..=1.0`), validated on construction
/// and deserialization so every finite value has deterministic total equality.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct PdfEvidenceBbox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn canonical_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

impl PartialEq for PdfEvidenceBbox {
    fn eq(&self, other: &Self) -> bool {
        canonical_f64_bits(self.x) == canonical_f64_bits(other.x)
            && canonical_f64_bits(self.y) == canonical_f64_bits(other.y)
            && canonical_f64_bits(self.width) == canonical_f64_bits(other.width)
            && canonical_f64_bits(self.height) == canonical_f64_bits(other.height)
    }
}

impl Eq for PdfEvidenceBbox {}

impl PdfEvidenceBbox {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Result<Self, &'static str> {
        let normalize = |value: f64| if value == 0.0 { 0.0 } else { value };
        let value = Self {
            x: normalize(x),
            y: normalize(y),
            width: normalize(width),
            height: normalize(height),
        };
        value.validate()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return Err("invalid PDF bbox: coordinates must be finite");
        }
        let right = self.x + self.width;
        let bottom = self.y + self.height;
        if self.x < 0.0
            || self.x > 1.0
            || self.y < 0.0
            || self.y > 1.0
            || self.width <= 0.0
            || self.height <= 0.0
            || right <= self.x
            || right > 1.0
            || bottom <= self.y
            || bottom > 1.0
        {
            return Err("invalid PDF bbox: normalized coordinates out of bounds");
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for PdfEvidenceBbox {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawPdfEvidenceBbox {
            x: f64,
            y: f64,
            width: f64,
            height: f64,
        }
        let raw = RawPdfEvidenceBbox::deserialize(deserializer)?;
        Self::new(raw.x, raw.y, raw.width, raw.height).map_err(serde::de::Error::custom)
    }
}

/// Byte offsets address the exact source UTF-8, not rendered Markdown or UTF-16.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvidenceLocation {
    TextSpan {
        start_byte: String,
        end_byte: String,
    },
    /// UTF-8 bytes in the derived text of one physical PDF page, not offsets
    /// into the source PDF file. Source identity remains on the enclosing ref.
    PdfPageText {
        page: u32,
        extractor_id: String,
        configuration_id: String,
        text_digest: ContentDigest,
        start_byte: String,
        end_byte: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bbox: Option<PdfEvidenceBbox>,
    },
}

/// This separate reference does not change `MaterialRef` or imply adoption.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialEvidenceRef {
    pub owner: MaterialEvidenceOwner,
    pub material: crate::MaterialRef,
    pub content_digest: ContentDigest,
    pub integrity_origin: MaterialIntegrityOrigin,
    pub location: EvidenceLocation,
}

/// Inclusive 1-based source lines; an omitted end means the last source line.
/// A line includes its original terminator. A trailing LF adds no phantom line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextLineRange {
    pub start_line: u32,
    #[serde(default)]
    pub end_line: Option<u32>,
}

/// An untrusted continuation position, not an authorization capability. Clients
/// return it unchanged; the reader validates identity, range and byte boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextExcerptCursor {
    pub owner: MaterialEvidenceOwner,
    pub material: crate::MaterialRef,
    pub content_digest: ContentDigest,
    pub range: TextLineRange,
    pub next_byte: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextExcerptRequest {
    pub range: TextLineRange,
    #[serde(default)]
    pub cursor: Option<TextExcerptCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextExcerpt {
    pub reference: MaterialEvidenceRef,
    pub text: String,
    pub start_line: u32,
    pub end_line: u32,
    pub total_lines: u32,
    pub next_cursor: Option<TextExcerptCursor>,
}

/// A single 1-based physical page. Returning a cursor continues that exact
/// page's derived text; it never silently advances or clamps to another page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfExcerptRequest {
    pub page: u32,
    #[serde(default)]
    pub cursor: Option<PdfExcerptCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfExcerptCursor {
    pub owner: MaterialEvidenceOwner,
    pub material: crate::MaterialRef,
    pub content_digest: ContentDigest,
    pub page: u32,
    pub extractor_id: String,
    pub configuration_id: String,
    pub text_digest: ContentDigest,
    pub next_byte: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfTextStatus {
    Text,
    /// The parser returned no text. This alone does not establish whether the
    /// page is blank, scanned, or contains text represented as drawing paths.
    NoExtractableText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfExcerpt {
    pub reference: MaterialEvidenceRef,
    pub text: String,
    pub page: u32,
    pub total_pages: u32,
    pub next_cursor: Option<PdfExcerptCursor>,
    pub status: PdfTextStatus,
}

#[cfg(test)]
#[path = "tests/material_evidence.rs"]
mod tests;

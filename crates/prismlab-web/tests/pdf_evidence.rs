//! Actual production helper and local generated PDF samples. No Agent or model.
use lopdf::{Document, Object, Stream, dictionary};
use prismlab_application::{
    ContentDigest, MaterialAuthor, MaterialContentView, MaterialEvidenceOwner, MaterialView,
    PdfExcerptRequest, PdfTextStatus,
};
use prismlab_collaboration::MaterialBytes;
use prismlab_web::pdf_evidence::{
    MAX_PDF_PAGE_TEXT_BYTES, MAX_PDF_SOURCE_BYTES, PdfCancellation, PdfEvidenceError, PdfHelper,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

fn digest(bytes: &[u8]) -> ContentDigest {
    let value = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0; 32];
    out.copy_from_slice(value.as_ref());
    ContentDigest::from_sha256(out)
}
fn owner() -> MaterialEvidenceOwner {
    MaterialEvidenceOwner {
        project_id: "pdf-qa".into(),
        conversation_id: "main".into(),
    }
}
fn helper() -> PdfHelper {
    PdfHelper::from_executable(PathBuf::from(env!("CARGO_BIN_EXE_prismlab-web")))
}
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn document(content: &[Vec<u8>], unicode: bool) -> Document {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut font = dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"};
    if unicode {
        let cmap=b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /PrismLabUnicode def /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 3 beginbfchar <01> <4E2D> <02> <6587> <03> <D83EDDEA> endbfchar endcmap CMapName currentdict /CMap defineresource pop end end".to_vec();
        let cmap_id = doc.add_object(Stream::new(dictionary! {}, cmap));
        font.set("ToUnicode", cmap_id);
    }
    let font_id = doc.add_object(font);
    let resources = doc.add_object(dictionary! {"Font"=>dictionary!{"F1"=>font_id}});
    let mut pages = Vec::new();
    for bytes in content {
        let content_id = doc.add_object(Stream::new(dictionary! {}, bytes.clone()));
        let page=doc.add_object(dictionary!{"Type"=>"Page","Parent"=>pages_id,"Contents"=>content_id,"Resources"=>resources,"MediaBox"=>vec![0.into(),0.into(),600.into(),800.into()]});
        pages.push(page.into());
    }
    doc.objects.insert(
        pages_id,
        dictionary! {"Type"=>"Pages","Kids"=>pages,"Count"=>content.len() as i64}.into(),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages_id});
    doc.trailer.set("Root", catalog);
    doc.trailer.set(
        "ID",
        vec![
            Object::string_literal("synthetic-fixed-id"),
            Object::string_literal("synthetic-fixed-id"),
        ],
    );
    doc
}
fn ascii_page(text: &str) -> Vec<u8> {
    format!("BT /F1 12 Tf 50 700 Td ({text}) Tj ET").into_bytes()
}
fn bytes(mut doc: Document) -> Vec<u8> {
    let mut result = Vec::new();
    doc.save_to(&mut result).unwrap();
    result
}

struct Fixture {
    root: PathBuf,
    path: PathBuf,
    bytes: Vec<u8>,
}
impl Fixture {
    fn new(bytes: Vec<u8>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!(
                "pdf-evidence-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&root).unwrap();
        let path = root.join("captured.pdf");
        fs::write(&path, &bytes).unwrap();
        Self { root, path, bytes }
    }
    fn material(&self) -> MaterialBytes {
        MaterialBytes {
            view: MaterialView {
                material_id: "paper".into(),
                version: "1".into(),
                latest_version: "1".into(),
                title: "Synthetic PDF".into(),
                category: "source".into(),
                tags: vec![],
                kind: "workspace_file".into(),
                change_note: String::new(),
                author: MaterialAuthor {
                    role: "user".into(),
                    instance_id: None,
                },
                origin: None,
                inputs: vec![],
                created_at_ms: "0".into(),
                shared_source: None,
                content: MaterialContentView {
                    media_type: "application/pdf".into(),
                    byte_length: self.bytes.len().to_string(),
                    file_name: Some("paper.pdf".into()),
                    source_path: None,
                    external_url: None,
                    preview: "pdf".into(),
                    text: None,
                },
            },
            file: Some(fs::File::open(&self.path).unwrap()),
            text: None,
            expected_digest: Some(digest(&self.bytes)),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn request(page: u32) -> PdfExcerptRequest {
    PdfExcerptRequest { page, cursor: None }
}

#[tokio::test]
async fn pdf_evidence_real_helper_extracts_exact_physical_pages_unicode_and_empty_pages() {
    let _serial = SERIAL.lock().await;
    let fixture = Fixture::new(bytes(document(
        &[ascii_page("first-page"), ascii_page("second-page"), vec![]],
        false,
    )));
    let value = helper()
        .excerpt(
            owner(),
            fixture.material(),
            request(2),
            PdfCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(value.text.trim(), "second-page");
    assert_eq!(value.page, 2);
    assert_eq!(value.total_pages, 3);
    let resolved = helper()
        .resolve_reference(
            owner(),
            fixture.material(),
            value.reference.clone(),
            PdfCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(resolved, value.text);
    let empty = helper()
        .excerpt(
            owner(),
            fixture.material(),
            request(3),
            PdfCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(empty.status, PdfTextStatus::NoExtractableText);
    assert!(empty.text.is_empty());
    for page in [0, 4] {
        assert_eq!(
            helper()
                .excerpt(
                    owner(),
                    fixture.material(),
                    request(page),
                    PdfCancellation::default()
                )
                .await
                .unwrap_err(),
            PdfEvidenceError::InvalidPage
        );
    }
    let unicode = Fixture::new(bytes(document(
        &[b"BT /F1 12 Tf 50 700 Td <010203> Tj ET".to_vec()],
        true,
    )));
    let value = helper()
        .excerpt(
            owner(),
            unicode.material(),
            request(1),
            PdfCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(value.text.trim(), "中文🧪");
}

#[tokio::test]
async fn pdf_evidence_capture_and_reference_checks_reject_legacy_and_changed_content() {
    let _serial = SERIAL.lock().await;
    let fixture = Fixture::new(bytes(document(&[ascii_page("captured")], false)));
    let mut material = fixture.material();
    material.expected_digest = None;
    assert_eq!(
        helper()
            .excerpt(owner(), material, request(1), PdfCancellation::default())
            .await
            .unwrap_err(),
        PdfEvidenceError::DigestUnavailable
    );
    let mut material = fixture.material();
    material.expected_digest = Some(digest(b"different"));
    assert_eq!(
        helper()
            .excerpt(owner(), material, request(1), PdfCancellation::default())
            .await
            .unwrap_err(),
        PdfEvidenceError::SourceChanged
    );
    let mut material = fixture.material();
    material.view.content.byte_length = (MAX_PDF_SOURCE_BYTES + 1).to_string();
    assert_eq!(
        helper()
            .excerpt(owner(), material, request(1), PdfCancellation::default())
            .await
            .unwrap_err(),
        PdfEvidenceError::SourceTooLarge
    );
    let mut material = fixture.material();
    material.view.content.preview = "text".into();
    assert_eq!(
        helper()
            .excerpt(owner(), material, request(1), PdfCancellation::default())
            .await
            .unwrap_err(),
        PdfEvidenceError::NotPdf
    );
    let cancelled = PdfCancellation::default();
    cancelled.cancel();
    assert_eq!(
        helper()
            .excerpt(owner(), fixture.material(), request(1), cancelled)
            .await
            .unwrap_err(),
        PdfEvidenceError::Cancelled
    );
}

#[tokio::test]
async fn pdf_evidence_real_helper_classifies_encrypted_invalid_and_failed_pages() {
    let _serial = SERIAL.lock().await;
    let bad = Fixture::new(b"not a PDF".to_vec());
    assert_eq!(
        helper()
            .excerpt(
                owner(),
                bad.material(),
                request(1),
                PdfCancellation::default()
            )
            .await
            .unwrap_err(),
        PdfEvidenceError::InvalidPdf
    );
    let mut encrypted = document(&[ascii_page("protected")], false);
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 {
        document: &encrypted,
        owner_password: "synthetic-owner",
        user_password: "synthetic-reader",
        key_length: 128,
        permissions: lopdf::Permissions::all(),
    })
    .unwrap();
    encrypted.encrypt(&state).unwrap();
    let encrypted = Fixture::new(bytes(encrypted));
    assert_eq!(
        helper()
            .excerpt(
                owner(),
                encrypted.material(),
                request(1),
                PdfCancellation::default()
            )
            .await
            .unwrap_err(),
        PdfEvidenceError::Encrypted
    );
    // A valid first page does not hide an invalid second page as early EOF.
    let malformed = Fixture::new(bytes(document(
        &[ascii_page("valid-first"), b"BT /F1 12 Tf 99 Tj ET".to_vec()],
        false,
    )));
    assert_eq!(
        helper()
            .excerpt(
                owner(),
                malformed.material(),
                request(2),
                PdfCancellation::default()
            )
            .await
            .unwrap_err(),
        PdfEvidenceError::ExtractionFailed
    );
}

#[tokio::test]
async fn pdf_evidence_real_helper_enforces_page_and_output_limits() {
    let _serial = SERIAL.lock().await;
    let too_many = Fixture::new(bytes(document(&vec![vec![]; 1001], false)));
    assert_eq!(
        helper()
            .excerpt(
                owner(),
                too_many.material(),
                request(1),
                PdfCancellation::default()
            )
            .await
            .unwrap_err(),
        PdfEvidenceError::PageLimit
    );
    let too_long = Fixture::new(bytes(document(
        &[ascii_page(&"x".repeat(MAX_PDF_PAGE_TEXT_BYTES + 1))],
        false,
    )));
    assert_eq!(
        helper()
            .excerpt(
                owner(),
                too_long.material(),
                request(1),
                PdfCancellation::default()
            )
            .await
            .unwrap_err(),
        PdfEvidenceError::OutputLimit
    );
}

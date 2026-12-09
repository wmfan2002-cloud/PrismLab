//! Exact PDF page evidence, prepared outside project locks by a bounded helper.
//! A prepared excerpt says nothing about transport delivery or model adoption.
use std::{
    fmt,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use prismlab_application::{
    ContentDigest, MaterialEvidenceOwner, MaterialEvidenceRef, PdfExcerpt, PdfExcerptRequest,
};
use prismlab_collaboration::MaterialBytes;
use prismlab_runtime::process::{ManagedProcess, ProcessLimits, ProcessSpec, TransportEvent};
#[cfg(target_os = "macos")]
use prismlab_runtime::process::{PdfHelperLimits, ProcessResourceReading, ProcessResourceState};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

#[path = "pdf_evidence/excerpt.rs"]
mod excerpt;
#[path = "pdf_evidence/helper.rs"]
mod helper;

pub const PDF_EXTRACTOR_ID: &str = "pdf-extract@0.12.1+lopdf@0.42.0";
pub const PDF_CONFIGURATION_ID: &str = "prismlab-pdf-v1-strict";
pub const PDF_HELPER_ARGUMENT: &str = "--pdf-text-helper-v1";
pub const MAX_PDF_SOURCE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PDF_PAGES: u32 = 1000;
pub const MAX_PDF_REQUEST_PAGES: usize = 8;
pub const MAX_PDF_PAGE_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_PDF_RESULT_BYTES: usize = 1024 * 1024;
const MAX_INPUT_FRAME: usize = 24 * 1024 * 1024;
const WALL_LIMIT: Duration = Duration::from_secs(15);
const CLEANUP_LIMIT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(10);
#[cfg(target_os = "macos")]
const MACOS_MEMORY_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfEvidenceError {
    InvalidReference,
    InvalidPage,
    InvalidCursor,
    DigestUnavailable,
    SourceChanged,
    SourceTooLarge,
    NotPdf,
    Unreadable,
    Encrypted,
    InvalidPdf,
    ExtractionFailed,
    PageLimit,
    OutputLimit,
    MemoryLimit,
    LimitsUnavailable,
    TimedOut,
    Cancelled,
    Busy,
    HelperUnavailable,
    HelperProtocol,
    HelperExited,
    CleanupFailed,
}

impl PdfEvidenceError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidReference => "invalid_evidence_reference",
            Self::InvalidPage => "invalid_pdf_page",
            Self::InvalidCursor => "invalid_pdf_cursor",
            Self::DigestUnavailable => "capture_digest_unavailable",
            Self::SourceChanged => "material_digest_mismatch",
            Self::SourceTooLarge => "pdf_source_too_large",
            Self::NotPdf => "material_not_pdf",
            Self::Unreadable => "material_content_unavailable",
            Self::Encrypted => "pdf_encrypted",
            Self::InvalidPdf => "pdf_invalid",
            Self::ExtractionFailed => "pdf_extraction_failed",
            Self::PageLimit => "pdf_page_limit",
            Self::OutputLimit => "pdf_output_limit",
            Self::MemoryLimit => "pdf_memory_limit",
            Self::LimitsUnavailable => "pdf_limits_unavailable",
            Self::TimedOut => "pdf_timeout",
            Self::Cancelled => "pdf_cancelled",
            Self::Busy => "pdf_busy",
            Self::HelperUnavailable => "pdf_helper_unavailable",
            Self::HelperProtocol => "pdf_helper_protocol",
            Self::HelperExited => "pdf_helper_exited",
            Self::CleanupFailed => "pdf_cleanup_failed",
        }
    }
}
impl fmt::Display for PdfEvidenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for PdfEvidenceError {}
type Result<T> = std::result::Result<T, PdfEvidenceError>;

/// Cancellation is local to one preparation. Dropping its awaiting future also
/// cancels it; the permit remains with the worker until its helper is reaped.
#[derive(Debug, Clone, Default)]
pub struct PdfCancellation(Arc<AtomicBool>);
impl PdfCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
struct CancelOnDrop(Option<PdfCancellation>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(cancel) = &self.0 {
            cancel.cancel();
        }
    }
}

#[derive(Debug, Clone)]
pub struct PdfHelper {
    program: PathBuf,
}

impl PdfHelper {
    /// The production service uses its own binary's early helper entry point.
    pub fn current() -> Result<Self> {
        std::env::current_exe()
            .map(Self::from_executable)
            .map_err(|_| PdfEvidenceError::HelperUnavailable)
    }

    /// An explicit, trusted executable capability, useful for embedding and
    /// integration tests. This path is never accepted from document requests.
    pub fn from_executable(program: PathBuf) -> Self {
        Self { program }
    }

    pub async fn excerpt(
        &self,
        owner: MaterialEvidenceOwner,
        material: MaterialBytes,
        request: PdfExcerptRequest,
        cancel: PdfCancellation,
    ) -> Result<PdfExcerpt> {
        if request.page == 0 {
            return Err(PdfEvidenceError::InvalidPage);
        }
        let source = Source::new(owner, material)?;
        let page = self.page(source, request.page, cancel).await?;
        excerpt::make_excerpt(page, request)
    }

    pub async fn resolve_reference(
        &self,
        owner: MaterialEvidenceOwner,
        material: MaterialBytes,
        reference: MaterialEvidenceRef,
        cancel: PdfCancellation,
    ) -> Result<String> {
        let requested_page = excerpt::reference_page(&reference)?;
        let source = Source::new(owner, material)?;
        if source.owner != reference.owner
            || source.material != reference.material
            || source.digest != reference.content_digest
        {
            return Err(PdfEvidenceError::InvalidReference);
        }
        let page = self.page(source, requested_page, cancel).await?;
        excerpt::resolve(page, reference)
    }

    async fn page(
        &self,
        source: Source,
        page: u32,
        cancel: PdfCancellation,
    ) -> Result<VerifiedPage> {
        static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
        self.page_in_pool(
            source,
            page,
            cancel,
            SLOTS.get_or_init(|| Arc::new(Semaphore::new(2))).clone(),
        )
        .await
    }

    async fn page_in_pool(
        &self,
        source: Source,
        page: u32,
        cancel: PdfCancellation,
        pool: Arc<Semaphore>,
    ) -> Result<VerifiedPage> {
        let permit = pool
            .try_acquire_owned()
            .map_err(|_| PdfEvidenceError::Busy)?;
        let mut guard = CancelOnDrop(Some(cancel.clone()));
        let program = self.program.clone();
        let result = tokio::task::spawn_blocking(move || {
            if cancel.is_cancelled() {
                return Err(PdfEvidenceError::Cancelled);
            }
            let bytes = source.read()?;
            let parsed = run_process(&program, bytes, vec![page], &cancel, WALL_LIMIT);
            if matches!(parsed, Err(PdfEvidenceError::CleanupFailed)) {
                // An unconfirmed helper still owns its resource slot. Do not
                // admit more parsers on a slot whose process may remain alive.
                permit.forget();
                return Err(PdfEvidenceError::CleanupFailed);
            }
            let parsed = parsed?;
            drop(permit);
            if parsed.pages.len() != 1
                || parsed.pages[0].page != page
                || parsed.total_pages < page
                || parsed.total_pages > MAX_PDF_PAGES
            {
                return Err(PdfEvidenceError::HelperProtocol);
            }
            let text = parsed
                .pages
                .into_iter()
                .next()
                .ok_or(PdfEvidenceError::HelperProtocol)?
                .text;
            Ok(VerifiedPage {
                owner: source.owner,
                material: source.material,
                digest: source.digest,
                page,
                total_pages: parsed.total_pages,
                text,
            })
        })
        .await
        .map_err(|_| PdfEvidenceError::HelperExited)?;
        guard.0.take();
        result
    }
}

/// High-level production entry; callers must recheck their project/attempt
/// ownership and control before publishing the returned prepared fact.
pub async fn material_pdf_excerpt(
    owner: MaterialEvidenceOwner,
    material: MaterialBytes,
    request: PdfExcerptRequest,
    cancel: PdfCancellation,
) -> Result<PdfExcerpt> {
    PdfHelper::current()?
        .excerpt(owner, material, request, cancel)
        .await
}

pub async fn resolve_pdf_reference(
    owner: MaterialEvidenceOwner,
    material: MaterialBytes,
    reference: MaterialEvidenceRef,
    cancel: PdfCancellation,
) -> Result<String> {
    PdfHelper::current()?
        .resolve_reference(owner, material, reference, cancel)
        .await
}

struct Source {
    owner: MaterialEvidenceOwner,
    material: prismlab_application::MaterialRef,
    digest: ContentDigest,
    file: std::fs::File,
    length: u64,
}
impl Source {
    fn new(owner: MaterialEvidenceOwner, material: MaterialBytes) -> Result<Self> {
        for id in [
            &owner.project_id,
            &owner.conversation_id,
            &material.view.material_id,
        ] {
            if id.len() > 512 || prismlab_domain::TaskId::new(id.as_str()).is_err() {
                return Err(PdfEvidenceError::InvalidReference);
            }
        }
        let version = material
            .view
            .version
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0 && *n < i64::MAX as u64)
            .ok_or(PdfEvidenceError::InvalidReference)?;
        if version.to_string() != material.view.version {
            return Err(PdfEvidenceError::InvalidReference);
        }
        if material.view.kind != "workspace_file" || material.view.content.preview != "pdf" {
            return Err(PdfEvidenceError::NotPdf);
        }
        let digest = material
            .expected_digest
            .ok_or(PdfEvidenceError::DigestUnavailable)?;
        let length = material
            .view
            .content
            .byte_length
            .parse::<u64>()
            .map_err(|_| PdfEvidenceError::InvalidReference)?;
        if length > MAX_PDF_SOURCE_BYTES as u64 {
            return Err(PdfEvidenceError::SourceTooLarge);
        }
        Ok(Self {
            owner,
            material: prismlab_application::MaterialRef {
                material_id: material.view.material_id,
                version: material.view.version,
            },
            digest,
            file: material.file.ok_or(PdfEvidenceError::Unreadable)?,
            length,
        })
    }
    fn read(&self) -> Result<Vec<u8>> {
        let mut file = &self.file;
        if file
            .metadata()
            .map_err(|_| PdfEvidenceError::Unreadable)?
            .len()
            != self.length
        {
            return Err(PdfEvidenceError::SourceChanged);
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|_| PdfEvidenceError::Unreadable)?;
        let mut bytes = Vec::new();
        file.take(MAX_PDF_SOURCE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| PdfEvidenceError::Unreadable)?;
        if bytes.len() > MAX_PDF_SOURCE_BYTES {
            return Err(PdfEvidenceError::SourceTooLarge);
        }
        if bytes.len() as u64 != self.length || digest(&bytes) != self.digest {
            return Err(PdfEvidenceError::SourceChanged);
        }
        Ok(bytes)
    }
}
struct VerifiedPage {
    owner: MaterialEvidenceOwner,
    material: prismlab_application::MaterialRef,
    digest: ContentDigest,
    page: u32,
    total_pages: u32,
    text: String,
}
fn digest(bytes: &[u8]) -> ContentDigest {
    let hash = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut value = [0_u8; 32];
    value.copy_from_slice(hash.as_ref());
    ContentDigest::from_sha256(value)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HelperInput {
    protocol: u8,
    pages: Vec<u32>,
    pdf_base64: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParsedPage {
    page: u32,
    text: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParsedPdf {
    total_pages: u32,
    pages: Vec<ParsedPage>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HelperOutput {
    protocol: u8,
    result: std::result::Result<ParsedPdf, PdfEvidenceError>,
}

fn run_process(
    program: &Path,
    bytes: Vec<u8>,
    pages: Vec<u32>,
    cancel: &PdfCancellation,
    wall: Duration,
) -> Result<ParsedPdf> {
    let cwd = program
        .parent()
        .ok_or(PdfEvidenceError::HelperUnavailable)?;
    let spec = ProcessSpec::new(program, cwd)
        .arg(PDF_HELPER_ARGUMENT)
        .clear_environment();
    // Windows loader/system APIs may require this; no user/Agent paths or
    // authentication variables are inherited by the helper.
    #[cfg(windows)]
    let spec = {
        let mut spec = spec;
        for name in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                spec = spec.env(name, value);
            }
        }
        spec
    };
    let mut process = ManagedProcess::spawn(
        spec,
        ProcessLimits {
            max_frame_bytes: MAX_INPUT_FRAME,
            write_queue_capacity: 1,
            event_queue_capacity: 1,
        },
    )
    .map_err(|_| PdfEvidenceError::HelperUnavailable)?;
    let result = receive_result(&mut process, bytes, pages, cancel, wall);
    finish_helper(&mut process)?;
    result
}

fn finish_helper(process: &mut ManagedProcess) -> Result<()> {
    let deadline = Instant::now() + CLEANUP_LIMIT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(PdfEvidenceError::CleanupFailed);
        }
        let report = process.shutdown(remaining);
        if report.termination_error.is_some() || report.wait_error.is_some() {
            return Err(PdfEvidenceError::CleanupFailed);
        }
        if report.leader_exit.is_some()
            && report.stdout_closed
            && report.stderr_closed
            && report.writer_closed
        {
            return Ok(());
        }
        if report.timed_out {
            return Err(PdfEvidenceError::CleanupFailed);
        }
    }
}

fn receive_result(
    process: &mut ManagedProcess,
    bytes: Vec<u8>,
    pages: Vec<u32>,
    cancel: &PdfCancellation,
    wall: Duration,
) -> Result<ParsedPdf> {
    let started = Instant::now();
    let mut ready = false;
    let mut result = None;
    let mut output_bytes = 0usize;
    let mut stdout_closed = false;
    #[cfg(target_os = "macos")]
    let owned_process = process.owned_process();
    #[cfg(target_os = "macos")]
    let mut last_memory_sample = None;
    loop {
        if cancel.is_cancelled() {
            return Err(PdfEvidenceError::Cancelled);
        }
        if started.elapsed() >= wall {
            return Err(PdfEvidenceError::TimedOut);
        }
        #[cfg(target_os = "macos")]
        if ready
            && last_memory_sample.is_none_or(|sampled_at: Instant| {
                sampled_at.elapsed() >= MACOS_MEMORY_SAMPLE_INTERVAL
            })
            && !process.try_wait().is_ok_and(|exit| exit.is_some())
        {
            let reading = owned_process.sample();
            last_memory_sample = Some(Instant::now());
            match check_macos_memory_limit(&reading, PdfHelperLimits::default().memory_bytes) {
                Ok(()) => {}
                Err(PdfEvidenceError::LimitsUnavailable)
                    if process.try_wait().is_ok_and(|exit| exit.is_some()) => {}
                Err(error) => return Err(error),
            }
        }
        match process.recv_timeout(POLL) {
            Ok(TransportEvent::Stdout(value)) => {
                output_bytes = output_bytes.saturating_add(
                    serde_json::to_vec(&value)
                        .map_err(|_| PdfEvidenceError::HelperProtocol)?
                        .len(),
                );
                if output_bytes > MAX_PDF_RESULT_BYTES {
                    return Err(PdfEvidenceError::OutputLimit);
                }
                if !ready && value == serde_json::json!({"protocol":1,"ready":true}) {
                    ready = true;
                    let input = HelperInput {
                        protocol: 1,
                        pages: pages.clone(),
                        pdf_base64: STANDARD.encode(&bytes),
                    };
                    process
                        .send_json(
                            &serde_json::to_value(input)
                                .map_err(|_| PdfEvidenceError::HelperProtocol)?,
                        )
                        .map_err(|_| PdfEvidenceError::HelperProtocol)?;
                    process.close_stdin();
                } else {
                    let response: HelperOutput = serde_json::from_value(value)
                        .map_err(|_| PdfEvidenceError::HelperProtocol)?;
                    if response.protocol != 1
                        || result.is_some()
                        || (!ready
                            && !matches!(
                                &response.result,
                                Err(PdfEvidenceError::LimitsUnavailable)
                            ))
                    {
                        return Err(PdfEvidenceError::HelperProtocol);
                    }
                    result = Some(response.result);
                }
            }
            Ok(TransportEvent::Stderr(chunk)) => {
                output_bytes = output_bytes.saturating_add(chunk.len());
                if output_bytes > MAX_PDF_RESULT_BYTES {
                    return Err(PdfEvidenceError::OutputLimit);
                }
            }
            Ok(TransportEvent::FrameError(_) | TransportEvent::ReadError { .. }) => {
                return Err(PdfEvidenceError::HelperProtocol);
            }
            Ok(TransportEvent::StreamClosed(prismlab_runtime::process::Stream::Stdout)) => {
                stdout_closed = true
            }
            Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {}
        }
        if let Some(exit) = process
            .try_wait()
            .map_err(|_| PdfEvidenceError::HelperExited)?
        {
            // Queued stdout can arrive after exit. Require its closure too so
            // a duplicate/trailing frame cannot be mistaken for clean success.
            if !stdout_closed {
                continue;
            }
            if let Some(result) = result.take() {
                if !exit.success && result.is_ok() {
                    return Err(PdfEvidenceError::HelperExited);
                }
                return result;
            }
            return Err(PdfEvidenceError::HelperExited);
        }
    }
}

#[cfg(target_os = "macos")]
fn check_macos_memory_limit(reading: &ProcessResourceReading, limit_bytes: usize) -> Result<()> {
    if reading.state == ProcessResourceState::Ended {
        return Ok(());
    }
    let Some(memory_bytes) = reading.memory_bytes else {
        return Err(PdfEvidenceError::LimitsUnavailable);
    };
    if memory_bytes > limit_bytes as u64 {
        return Err(PdfEvidenceError::MemoryLimit);
    }
    Ok(())
}

/// Used only by the binary's early main branch; no service/config state exists.
pub fn run_pdf_helper() -> std::process::ExitCode {
    helper::run()
}

#[cfg(test)]
#[path = "tests/pdf_excerpt.rs"]
mod tests;

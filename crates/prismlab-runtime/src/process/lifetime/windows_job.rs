//! The only `unsafe` code in PrismLab: Win32 calls that create one Job Object,
//! make it kill its processes when its last handle closes, apply fixed-helper
//! resource limits when requested, move the current
//! process into it and pin that handle open until the process ends. Callers
//! receive no handle, so PrismLab code cannot close, duplicate or pass it to a
//! child. Error values are raw HRESULTs classified by the safe parent module.

use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};

use windows::{
    Win32::{
        Foundation::{
            HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAG_PROTECT_FROM_CLOSE, SetHandleInformation,
        },
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
                JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_JOB_TIME,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
                JOB_OBJECT_LIMIT_PROCESS_TIME, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectExtendedLimitInformation, SetInformationJobObject,
            },
            Threading::GetCurrentProcess,
        },
    },
    core::PCWSTR,
};

use super::Stage;

const LIMIT_INFORMATION_BYTES: u32 = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;

pub(super) fn join_kill_on_close_job() -> Result<(), (Stage, i32)> {
    join_job(None)
}

pub(super) fn join_pdf_helper_job(
    limits: super::super::PdfHelperLimits,
) -> Result<(), (Stage, i32)> {
    join_job(Some(limits))
}

fn join_job(resource: Option<super::super::PdfHelperLimits>) -> Result<(), (Stage, i32)> {
    let failed = |stage| move |error: windows::core::Error| (stage, error.code().0);
    // SAFETY: Null attributes request default security with a non-inheritable
    // handle; a null name creates an unnamed Job that cannot be opened by name.
    // The binding checks the returned handle and converts failure to Err.
    let raw = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(failed(Stage::Create))?;
    // SAFETY: `raw` is a valid handle that was just created and is owned only
    // here, so OwnedHandle closes it exactly once on every early return below.
    // Closing an unassigned Job terminates nothing.
    let job = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let handle = HANDLE(job.as_raw_handle());

    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if let Some(resource) = resource {
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_JOB_MEMORY
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_PROCESS_TIME
            | JOB_OBJECT_LIMIT_JOB_TIME;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.BasicLimitInformation.PerJobUserTimeLimit =
            i64::from(resource.cpu_seconds) * 10_000_000;
        limits.BasicLimitInformation.PerProcessUserTimeLimit =
            i64::from(resource.cpu_seconds) * 10_000_000;
        limits.ProcessMemoryLimit = resource.memory_bytes;
        limits.JobMemoryLimit = resource.memory_bytes;
    }
    // SAFETY: `handle` is the live Job above. The pointer refers to a fully
    // initialized local struct of exactly the class's size, which outlives the
    // call and is only read. No breakaway flag is set, so descendants cannot
    // leave the Job.
    unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            LIMIT_INFORMATION_BYTES,
        )
    }
    .map_err(failed(Stage::Configure))?;

    // SAFETY: `handle` is the live Job above. GetCurrentProcess returns a
    // pseudo-handle that is always valid for this process and is never closed.
    unsafe { AssignProcessToJobObject(handle, GetCurrentProcess()) }
        .map_err(failed(Stage::Assign))?;

    // From here closing the handle would terminate this process and its tree,
    // so ownership is given to the OS: it closes the handle at process exit,
    // whatever the cause.
    let handle = HANDLE(job.into_raw_handle());
    // SAFETY: `handle` is valid and now intentionally never closed. Clearing
    // inheritance and setting protect-from-close only changes this handle's
    // flags; the kernel still closes it during process rundown. This is
    // best-effort hardening: the binding is already in effect if it fails.
    let _ = unsafe {
        SetHandleInformation(
            handle,
            (HANDLE_FLAG_INHERIT | HANDLE_FLAG_PROTECT_FROM_CLOSE).0,
            HANDLE_FLAG_PROTECT_FROM_CLOSE,
        )
    };
    Ok(())
}

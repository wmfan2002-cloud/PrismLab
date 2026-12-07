use super::*;

const ALL: [DescendantBindingError; 4] = [
    DescendantBindingError::Unsupported,
    DescendantBindingError::CreateJob(io::ErrorKind::OutOfMemory),
    DescendantBindingError::ConfigureJob(io::ErrorKind::InvalidInput),
    DescendantBindingError::AssignProcess(io::ErrorKind::PermissionDenied),
];

#[test]
fn diagnostic_codes_are_stable_distinct_and_free_of_os_text() {
    let codes = ALL.map(DescendantBindingError::code);
    assert_eq!(
        codes,
        [
            "descendant_binding_unsupported",
            "job_create_failed",
            "job_configure_failed",
            "job_assign_failed"
        ]
    );
    for error in ALL {
        let text = error.to_string();
        assert!(!text.is_empty());
        assert!(!text.contains("os error"), "{text}");
        assert!(!text.contains(error.code()), "{text}");
    }
}

#[test]
fn status_distinguishes_never_requested_bound_and_unavailable() {
    assert_eq!(status_of(None), DescendantBindingStatus::NotRequested);
    assert_eq!(status_of(Some(Ok(()))), DescendantBindingStatus::Bound);
    for error in ALL {
        assert_eq!(
            status_of(Some(Err(error))),
            DescendantBindingStatus::Unavailable(error)
        );
    }
    // Unit tests never bind their own harness process.
    assert_eq!(
        descendant_binding_status(),
        DescendantBindingStatus::NotRequested
    );
}

#[test]
fn the_first_outcome_is_kept_and_never_retried() {
    let bound = OnceLock::new();
    assert_eq!(bind_once(&bound, || Ok(())), Ok(()));
    assert_eq!(
        bind_once(&bound, || unreachable!("a second Job must not be created")),
        Ok(())
    );

    let failed = OnceLock::new();
    let error = DescendantBindingError::AssignProcess(io::ErrorKind::PermissionDenied);
    assert_eq!(bind_once(&failed, || Err(error)), Err(error));
    assert_eq!(
        bind_once(&failed, || unreachable!(
            "a failed binding is reported, not retried"
        )),
        Err(error)
    );
    assert_eq!(
        status_of(failed.get().copied()),
        DescendantBindingStatus::Unavailable(error)
    );
}

#[cfg(windows)]
#[test]
fn win32_hresults_map_to_their_error_kind_and_failed_stage() {
    const fn from_win32(code: u32) -> i32 {
        (0x8007_0000 | code) as i32
    }
    let denied = from_win32(5); // ERROR_ACCESS_DENIED: enclosing Job forbids nesting
    assert_eq!(os_error_kind(denied), io::ErrorKind::PermissionDenied);
    assert_eq!(
        classify(Stage::Assign, denied),
        DescendantBindingError::AssignProcess(io::ErrorKind::PermissionDenied)
    );
    assert_eq!(
        classify(Stage::Create, from_win32(8)), // ERROR_NOT_ENOUGH_MEMORY
        DescendantBindingError::CreateJob(io::ErrorKind::OutOfMemory)
    );
    assert_eq!(
        classify(Stage::Configure, from_win32(87)), // ERROR_INVALID_PARAMETER
        DescendantBindingError::ConfigureJob(io::ErrorKind::InvalidInput)
    );
    // Other facilities are categorized as the raw value, never as a Win32 code.
    let unexpected = 0x8000_FFFF_u32 as i32; // E_UNEXPECTED
    assert_eq!(
        os_error_kind(unexpected),
        io::Error::from_raw_os_error(unexpected).kind()
    );
    assert_ne!(os_error_kind(unexpected), io::ErrorKind::PermissionDenied);
}

#[cfg(not(windows))]
#[test]
fn other_platforms_report_the_binding_as_unsupported() {
    assert_eq!(attempt(), Err(DescendantBindingError::Unsupported));
}

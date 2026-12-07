use super::*;

macro_rules! identity_contract {
    ($test_name:ident, $identity:ty) => {
        #[test]
        fn $test_name() {
            let id = <$identity>::new("instance:α-1").unwrap();
            assert_eq!(id.as_str(), "instance:α-1");
            assert_eq!(id.to_string(), "instance:α-1");
            assert_eq!("instance:α-1".parse::<$identity>().unwrap(), id);
            for (input, expected) in [
                ("", IdentityError::Empty),
                (" ", IdentityError::Whitespace),
                ("a b", IdentityError::Whitespace),
                ("a\u{2003}b", IdentityError::Whitespace),
                ("secret\n", IdentityError::ControlCharacter),
                ("secret\0", IdentityError::ControlCharacter),
            ] {
                let error = <$identity>::new(input).unwrap_err();
                assert_eq!(error, expected);
                assert!(!error.to_string().contains("secret"));
            }
        }
    };
}

identity_contract!(project_identity, ProjectId);
identity_contract!(task_identity, TaskId);
identity_contract!(run_identity, RunId);
identity_contract!(instance_identity, InstanceId);
identity_contract!(session_identity, SessionId);
identity_contract!(native_session_identity, NativeSessionId);
identity_contract!(authorization_identity, AuthorizationId);
identity_contract!(submission_identity, SubmissionId);
identity_contract!(review_identity, ReviewId);

#[test]
fn revision_numbers_are_positive_and_never_wrap() {
    assert_eq!(RevisionNumber::new(0), Err(RevisionError::Zero));
    assert_eq!(RevisionNumber::first().get(), 1);
    assert_eq!(RevisionNumber::first().next().unwrap().get(), 2);
    assert_eq!(
        RevisionNumber::new(u32::MAX).unwrap().next(),
        Err(RevisionError::Exhausted)
    );
    assert_eq!(
        RevisionError::Zero.to_string(),
        "revision number must be positive"
    );
    assert_eq!(
        RevisionError::Exhausted.to_string(),
        "revision number range is exhausted"
    );
}

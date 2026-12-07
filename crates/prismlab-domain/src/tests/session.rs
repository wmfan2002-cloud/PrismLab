use super::*;

#[test]
fn resume_checks_each_identity_component_without_disclosing_values() {
    let project = ProjectId::new("project").unwrap();
    let instance = InstanceId::new("instance").unwrap();
    let session = SessionId::new("session").unwrap();
    let native = NativeSessionId::new("native").unwrap();
    let registration = SessionRegistration::record_created(
        project.clone(),
        instance.clone(),
        session.clone(),
        native.clone(),
    );
    assert_eq!(registration.project_id(), &project);
    assert_eq!(registration.instance_id(), &instance);
    assert_eq!(registration.session_id(), &session);
    assert_eq!(registration.native_session_id(), &native);
    assert_eq!(
        registration.validate_resume(&project, &instance, &session, &native),
        Ok(())
    );
    for (actual, expected) in [
        (
            registration.validate_resume(
                &ProjectId::new("private-value").unwrap(),
                &instance,
                &session,
                &native,
            ),
            SessionMismatch::Project,
        ),
        (
            registration.validate_resume(
                &project,
                &InstanceId::new("private-value").unwrap(),
                &session,
                &native,
            ),
            SessionMismatch::Instance,
        ),
        (
            registration.validate_resume(
                &project,
                &instance,
                &SessionId::new("private-value").unwrap(),
                &native,
            ),
            SessionMismatch::LabSession,
        ),
        (
            registration.validate_resume(
                &project,
                &instance,
                &session,
                &NativeSessionId::new("private-value").unwrap(),
            ),
            SessionMismatch::NativeSession,
        ),
    ] {
        assert_eq!(actual, Err(expected));
        assert!(!expected.to_string().contains("private-value"));
    }
}

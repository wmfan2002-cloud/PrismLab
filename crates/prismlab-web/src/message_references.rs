//! Two-phase source resolution for a user message. The actor owns planning and
//! final CAS, while bounded reads and PDF parsing happen outside its lock.

use prismlab_application::{EvidenceLocation, MaterialEvidenceRef, ToolResourceKind};
use prismlab_collaboration::{
    CollaborationError, MaterialReadPlan, MessageReferences, ProjectController,
    ResolvedMessageReferences, ResourceProposal,
};

use axum::http::StatusCode;

use crate::{error::ApiError, projects::Projects, server::AppState};

const MEMBER_NOT_IN_TEAM: ApiError = ApiError {
    status: StatusCode::FORBIDDEN,
    code: "member_not_in_team",
    message: "点名的成员已不在当前团队，请移除该点名后重新选择。",
};
const MEMBER_RENAMED: ApiError = ApiError {
    status: StatusCode::CONFLICT,
    code: "member_renamed",
    message: "点名的成员已改名，请移除该点名后重新选择。",
};

/// The member checks of `send_with_references`, made first so that a name
/// that no longer resolves gets a code of its own, never one a resource
/// proposal or a source could also have caused.
fn check_members(
    owner: &ProjectController,
    references: &MessageReferences,
) -> Result<(), ApiError> {
    if references.member_refs.is_empty() {
        return Ok(());
    }
    let state = owner.state()?;
    for named in &references.member_refs {
        let Some(instance) = state
            .instances
            .get(&named.instance_id)
            .filter(|_| owner.in_team(&state, &named.instance_id))
        else {
            return Err(MEMBER_NOT_IN_TEAM);
        };
        if instance.label != named.label {
            return Err(MEMBER_RENAMED);
        }
    }
    Ok(())
}

pub(crate) async fn resolve_plan(
    controller: &AppState,
    plan: MaterialReadPlan,
    reference: MaterialEvidenceRef,
) -> Result<String, ApiError> {
    match reference.location {
        EvidenceLocation::TextSpan { .. } => {
            controller
                .prepare_evidence(move || Ok(plan.verify_text_reference(&reference)?))
                .await
        }
        EvidenceLocation::PdfPageText { .. } => {
            let (owner, bytes) = plan.into_parts();
            Ok(controller
                .pdf_helper()?
                .resolve_reference(
                    owner,
                    bytes,
                    reference,
                    crate::pdf_evidence::PdfCancellation::default(),
                )
                .await?)
        }
    }
}

fn check_native_proposals(
    owner: &ProjectController,
    references: &MessageReferences,
) -> Result<(), ApiError> {
    for proposal in &references.resource_refs {
        let ResourceProposal::NativeObservation {
            kind,
            name,
            project_id,
            conversation_id,
            task_id,
            run_id,
            attempt_id,
            runtime,
        } = proposal
        else {
            continue;
        };
        if *project_id != owner.registration.project_id
            || *conversation_id != owner.conversation_registration.conversation_id
        {
            return Err(CollaborationError::Forbidden.into());
        }
        let evidence = owner
            .conversation
            .run_tool_evidence(task_id, run_id)?
            .ok_or(CollaborationError::NotFound)?;
        let attempt = evidence
            .attempts
            .iter()
            .find(|item| item.attempt_id == *attempt_id && item.runtime.as_str() == runtime)
            .ok_or(CollaborationError::NotFound)?;
        let known = match kind {
            ToolResourceKind::Mcp => attempt.evidence.mcp.as_ref().is_some_and(|report| report.servers.iter().any(|item| item.name == *name)),
            ToolResourceKind::Skill => attempt.evidence.skills.as_ref().is_some_and(|report| matches!(&report.report, prismlab_host::NativeSkillsReport::Reported { entries, .. } if entries.iter().any(|item| item.name == *name))),
        };
        if !known {
            return Err(CollaborationError::NotFound.into());
        }
    }
    Ok(())
}

async fn check_library_proposals(
    manager: &Projects,
    controller: &AppState,
    references: &MessageReferences,
) -> Result<(), ApiError> {
    let requested = references
        .resource_refs
        .iter()
        .filter_map(|reference| match reference {
            ResourceProposal::Library {
                resource_id,
                version,
                name,
                kind,
            } => Some((resource_id.clone(), version.clone(), name.clone(), *kind)),
            _ => None,
        })
        .collect::<Vec<_>>();
    if requested.is_empty() {
        return Ok(());
    }
    let resources = manager.agents.resources().ok_or_else(ApiError::busy)?;
    controller
        .prepare_evidence(move || {
            let library = resources.resources().map_err(|_| ApiError::storage())?;
            for (id, version, name, kind) in requested {
                let item = library
                    .iter()
                    .find(|item| item.resource_id == id && item.version.to_string() == version)
                    .ok_or(CollaborationError::ConfigurationChanged)?;
                let matches = match (&item.definition, kind) {
                    (
                        prismlab_host::agent_config::resources::ResourceDefinitionView::Mcp {
                            name: saved,
                            ..
                        },
                        ToolResourceKind::Mcp,
                    )
                    | (
                        prismlab_host::agent_config::resources::ResourceDefinitionView::Skill {
                            name: saved,
                            ..
                        },
                        ToolResourceKind::Skill,
                    ) => *saved == name,
                    _ => false,
                };
                if !matches {
                    return Err(CollaborationError::ConfigurationChanged.into());
                }
            }
            Ok(())
        })
        .await
}

pub(crate) async fn send(
    manager: &Projects,
    project: &str,
    command: String,
    expected: u64,
    text: String,
    references: MessageReferences,
) -> Result<(), ApiError> {
    send_timed(manager, project, command, expected, text, references, None).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_current(
    manager: &Projects,
    project: &str,
    command: String,
    expected: u64,
    text: String,
    references: MessageReferences,
    target: prismlab_collaboration::CurrentTurnBinding,
) -> Result<(), ApiError> {
    send_timed(
        manager,
        project,
        command,
        expected,
        text,
        references,
        Some(target),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn send_timed(
    manager: &Projects,
    project: &str,
    command: String,
    expected: u64,
    text: String,
    references: MessageReferences,
    target: Option<prismlab_collaboration::CurrentTurnBinding>,
) -> Result<(), ApiError> {
    references.validate()?;
    if text.len() > 16 * 1024 {
        return Err(ApiError::invalid());
    }
    let controller = manager.project(project)?;
    let (planned, file_reads, replay) = {
        let command = command.clone();
        let text = text.clone();
        let references = references.clone();
        let target = target.clone();
        controller
            .inspect(move |owner| {
                let replay = if let Some(target) = &target {
                    owner.conversation.current_send_replay(
                        &command,
                        expected,
                        &text,
                        &references,
                        target,
                    )?
                } else {
                    owner.conversation.reference_send_replay(
                        &command,
                        expected,
                        &text,
                        &references,
                    )?
                };
                if replay {
                    return Ok((vec![], vec![], true));
                }
                let state = owner.state()?;
                if state.version != expected {
                    return Err(CollaborationError::VersionConflict.into());
                }
                if !state.authorization.native_config || !state.authorization.model_calls {
                    return Err(CollaborationError::AuthorizationRequired.into());
                }
                if state.coordinator.is_none() {
                    return Err(CollaborationError::InvalidTransition.into());
                }
                check_members(owner, &references)?;
                check_native_proposals(owner, &references)?;
                let plans = references
                    .evidence_refs
                    .iter()
                    .map(|reference| {
                        if reference.owner.project_id != owner.registration.project_id
                            || reference.owner.conversation_id
                                != owner.conversation_registration.conversation_id
                        {
                            return Err(CollaborationError::Forbidden);
                        }
                        owner.material_evidence_plan(
                            &reference.material.material_id,
                            &reference.material.version,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let file_reads = references
                    .file_refs
                    .iter()
                    .map(|reference| {
                        Ok((
                            owner.registration.workspace.clone(),
                            owner.private_state().to_owned(),
                            owner
                                .workspace_file_read_path(&reference.path)
                                .map_err(crate::workspace_files::read_error)?,
                        ))
                    })
                    .collect::<Result<Vec<_>, ApiError>>()?;
                Ok((plans, file_reads, false))
            })
            .await?
    };
    if replay {
        return Ok(());
    }
    for (workspace, private_state, path) in file_reads {
        controller
            .prepare_evidence(move || {
                prismlab_collaboration::resolve_workspace_file(&workspace, &private_state, &path)
                    .map_err(crate::workspace_files::read_error)?;
                Ok(())
            })
            .await?;
    }
    check_library_proposals(manager, &controller, &references).await?;
    let identities = planned
        .iter()
        .map(MaterialReadPlan::identity)
        .collect::<Vec<_>>();
    let mut excerpts = Vec::with_capacity(planned.len());
    for (plan, reference) in planned.into_iter().zip(references.evidence_refs.iter()) {
        excerpts.push(resolve_plan(&controller, plan, reference.clone()).await?);
    }
    controller
        .inspect(move |owner| {
            for identity in identities {
                owner.confirm_material_read(&identity)?;
            }
            check_native_proposals(owner, &references)?;
            check_members(owner, &references)?;
            let resolved = ResolvedMessageReferences {
                references,
                excerpts,
            };
            if let Some(target) = target {
                owner.send_current_message(&command, expected, &text, resolved, target)?;
            } else {
                owner.send_with_references(&command, expected, &text, resolved)?;
            }
            Ok(())
        })
        .await
}

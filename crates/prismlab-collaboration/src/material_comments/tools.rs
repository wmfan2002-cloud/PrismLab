use prismlab_application::{MaterialEvidenceRef, MaterialRef, PdfExcerpt, TextExcerpt};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    E, MaterialCommentAnchor, MaterialCommentCreate, MaterialCommentReply, MaterialCommentSetStatus,
};
use crate::{MessageAuthor, ProjectController, WorkerAssignment, valid_id};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageRead {
    material_id: String,
    version: String,
    after: Option<String>,
    limit: Option<usize>,
}
impl PageRead {
    fn validate(&self) -> Result<(), E> {
        prismlab_application::validate_material_refs(&[MaterialRef {
            material_id: self.material_id.clone(),
            version: self.version.clone(),
        }])
        .map_err(crate::app_error)?;
        if let Some(after) = &self.after {
            valid_id(after)?;
        }
        if !(1..=50).contains(&self.limit.unwrap_or(20)) {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadRead {
    thread_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentCreate {
    anchor: MaterialCommentAnchor,
    text: String,
    #[serde(default)]
    evidence_id: Option<String>,
}
impl CommentCreate {
    fn validate(&self) -> Result<(), E> {
        MaterialCommentCreate {
            anchor: self.anchor.clone(),
            text: self.text.clone(),
        }
        .validate()?;
        match (&self.anchor, &self.evidence_id) {
            (MaterialCommentAnchor::Excerpt { .. }, Some(evidence)) => valid_id(evidence),
            (MaterialCommentAnchor::MaterialVersion { .. }, None) => Ok(()),
            _ => Err(E::InvalidInput),
        }
    }
}

impl ProjectController {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn material_comments_tool(
        &mut self,
        command: &str,
        turn: &str,
        name: &str,
        args: Value,
        role: MessageAuthor,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<Value, E> {
        let actor = self.comment_tool_actor(role, instance, turn, worker)?;
        match name {
            "lab_material_comments" => {
                let request: PageRead =
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                request.validate()?;
                Ok(json!(self.comment_page(
                    &request.material_id,
                    &request.version,
                    request.after.as_deref(),
                    request.limit.unwrap_or(20),
                    worker
                )?))
            }
            "lab_material_comment" => {
                let request: ThreadRead =
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                Ok(json!(self.tool_comment_read(&request.thread_id, worker)?))
            }
            "lab_comment_material" => {
                let request: CommentCreate =
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                request.validate()?;
                let excerpt = match &request.anchor {
                    MaterialCommentAnchor::Excerpt { reference } => {
                        Some(self.comment_evidence_text(
                            request.evidence_id.as_deref().ok_or(E::InvalidInput)?,
                            reference,
                            role,
                            instance,
                            worker,
                        )?)
                    }
                    MaterialCommentAnchor::MaterialVersion { .. } => None,
                };
                Ok(json!(self.tool_comment_create(
                    command,
                    MaterialCommentCreate {
                        anchor: request.anchor,
                        text: request.text
                    },
                    actor,
                    worker,
                    excerpt
                )?))
            }
            "lab_reply_material_comment" => Ok(json!(
                self.reply_comment_as(
                    command,
                    serde_json::from_value::<MaterialCommentReply>(args)
                        .map_err(|_| E::InvalidInput)?,
                    actor,
                    worker
                )?
            )),
            "lab_set_material_comment_status" if role == MessageAuthor::Coordinator => Ok(json!(
                self.set_comment_status_as(
                    command,
                    serde_json::from_value::<MaterialCommentSetStatus>(args)
                        .map_err(|_| E::InvalidInput)?,
                    actor
                )?
            )),
            _ => Err(E::Forbidden),
        }
    }

    /// Reuse one exact completed excerpt call. Neither a client-supplied
    /// excerpt nor another file read can replace its saved preparation fact.
    fn comment_evidence_text(
        &self,
        evidence_id: &str,
        reference: &MaterialEvidenceRef,
        role: MessageAuthor,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<String, E> {
        let (fact, request, payload) = self.conversation.comment_prepared_evidence(evidence_id)?;
        if fact.evidence_id != evidence_id
            || fact.reference != *reference
            || fact.reference.owner != fact.owner
            || fact.owner.project_id != self.registration.project_id
            || fact.owner.conversation_id != self.conversation_registration.conversation_id
            || fact.instance_id != instance
            || fact.role != role
            || fact.task_id.as_deref() != worker.map(|worker| worker.task_id.as_str())
            || fact.run_id.as_deref() != worker.map(|worker| worker.run_id.as_str())
            || worker.is_none() && fact.revision.is_some()
        {
            return Err(E::Forbidden);
        }
        let turn = self.conversation.turn(&fact.turn_id)?;
        if turn.session_id != fact.session_id
            || turn.attempt_id != fact.attempt_id
            || turn.instance_id != fact.instance_id
            || turn.role != fact.role
            || turn.task_id != fact.task_id
            || turn.run_id != fact.run_id
            || turn.revision != fact.revision
            || turn.summary_only
        {
            return Err(E::CorruptStore);
        }
        let values = request
            .as_array()
            .filter(|values| values.len() == 4)
            .ok_or(E::CorruptStore)?;
        if values[0].as_str() != Some(fact.session_id.as_str())
            || values[1].as_str() != Some(fact.turn_id.as_str())
            || values[3]["material_id"].as_str() != Some(reference.material.material_id.as_str())
            || values[3]["version"].as_str() != Some(reference.material.version.as_str())
            || payload["status"] != "result_prepared"
            || payload["evidence_id"].as_str() != Some(evidence_id)
        {
            return Err(E::CorruptStore);
        }
        let excerpt = payload.get("excerpt").cloned().ok_or(E::CorruptStore)?;
        let (prepared_reference, text) = match values[2].as_str() {
            Some("lab_material_excerpt") => {
                let excerpt: TextExcerpt =
                    serde_json::from_value(excerpt).map_err(|_| E::CorruptStore)?;
                (excerpt.reference, excerpt.text)
            }
            Some("lab_material_pdf_excerpt") => {
                let excerpt: PdfExcerpt =
                    serde_json::from_value(excerpt).map_err(|_| E::CorruptStore)?;
                (excerpt.reference, excerpt.text)
            }
            _ => return Err(E::CorruptStore),
        };
        if prepared_reference != fact.reference {
            return Err(E::CorruptStore);
        }
        Ok(text)
    }
}

pub(crate) fn material_comment_permission_summary(kind: &str, payload: &Value) -> Option<String> {
    let label = match kind {
        "mcp__prismlab__lab_material_comments" => {
            serde_json::from_value::<PageRead>(payload.clone())
                .ok()?
                .validate()
                .ok()?;
            "读取准确材料版本的讨论线程与送达事实"
        }
        "mcp__prismlab__lab_material_comment" => {
            valid_id(
                &serde_json::from_value::<ThreadRead>(payload.clone())
                    .ok()?
                    .thread_id,
            )
            .ok()?;
            "读取准确材料片段、讨论历史与处理路线"
        }
        "mcp__prismlab__lab_comment_material" => {
            serde_json::from_value::<CommentCreate>(payload.clone())
                .ok()?
                .validate()
                .ok()?;
            "在准确资料版本或已核对片段上创建评论"
        }
        "mcp__prismlab__lab_reply_material_comment" => {
            serde_json::from_value::<MaterialCommentReply>(payload.clone())
                .ok()?
                .validate()
                .ok()?;
            "追加准确讨论线程的答复或解决建议"
        }
        "mcp__prismlab__lab_set_material_comment_status" => {
            serde_json::from_value::<MaterialCommentSetStatus>(payload.clone())
                .ok()?
                .validate()
                .ok()?;
            "显式解决或重新打开准确讨论线程，保存理由"
        }
        _ => return None,
    };
    Some(format!(
        "{label}（{kind}）\n{}",
        serde_json::to_string_pretty(payload).ok()?
    ))
}

pub(crate) fn material_comment_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    if !matches!(role, MessageAuthor::Coordinator | MessageAuthor::Executor) {
        return vec![];
    }
    let material = json!({"type":"object","properties":{"material_id":{"type":"string"},"version":{"type":"string"}},"required":["material_id","version"],"additionalProperties":false});
    let owner = json!({"type":"object","properties":{"project_id":{"type":"string"},"conversation_id":{"type":"string"}},"required":["project_id","conversation_id"],"additionalProperties":false});
    let location = json!({"oneOf":[
        {"type":"object","properties":{"kind":{"const":"text_span"},"start_byte":{"type":"string"},"end_byte":{"type":"string"}},"required":["kind","start_byte","end_byte"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"pdf_page_text"},"page":{"type":"integer","minimum":1},"extractor_id":{"type":"string"},"configuration_id":{"type":"string"},"text_digest":{"type":"string"},"start_byte":{"type":"string"},"end_byte":{"type":"string"}},"required":["kind","page","extractor_id","configuration_id","text_digest","start_byte","end_byte"],"additionalProperties":false}
    ]});
    let reference = json!({"type":"object","properties":{"owner":owner,"material":material,"content_digest":{"type":"string"},"integrity_origin":{"enum":["captured_file","authoritative_inline_record"]},"location":location},"required":["owner","material","content_digest","integrity_origin","location"],"additionalProperties":false});
    let anchor = json!({"oneOf":[
        {"type":"object","properties":{"kind":{"const":"excerpt"},"reference":reference},"required":["kind","reference"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"material_version"},"material":material},"required":["kind","material"],"additionalProperties":false}
    ]});
    let mut tools = vec![
        json!({"name":"lab_material_comments","description":"Read this exact saved Material version's comment threads, full histories and actual delivery facts. after continues next_after. Executors see only their own output, adopted inputs, or threads explicitly routed to their exact live Run.","inputSchema":{"type":"object","properties":{"material_id":{"type":"string"},"version":{"type":"string"},"after":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":50}},"required":["material_id","version"],"additionalProperties":false}}),
        json!({"name":"lab_material_comment","description":"Read one exact thread_id from a material_comment_notice, including its fixed Material version/excerpt, append-only decisions and delivery facts. The source Run may be historical; opening a thread starts no work.","inputSchema":{"type":"object","properties":{"thread_id":{"type":"string"}},"required":["thread_id"],"additionalProperties":false}}),
        json!({"name":"lab_comment_material","description":"Create an open discussion anchored to an exact saved version. For excerpt anchors pass the exact reference and evidence_id returned by your completed lab_material_excerpt or lab_material_pdf_excerpt call; the host reuses its saved text. material_version anchors cover the whole saved version, including images/static diagrams, with evidence_id omitted/null. Text max 16000 UTF-8 bytes. Comments preserve provenance and original queues without revising Task requirements or reopening ended Runs.","inputSchema":{"type":"object","properties":{"anchor":anchor,"text":{"type":"string"},"evidence_id":{"type":["string","null"]}},"required":["anchor","text"],"additionalProperties":false}}),
        json!({"name":"lab_reply_material_comment","description":"Append a reply to the exact expected thread version. suggest_resolve records a suggestion; it never changes status. Replies to resolved threads retain resolved status. Read after a version conflict before making a new call. Text max 16000 UTF-8 bytes; complete thread max 256 KiB, with open threads limited to 224 KiB of ordinary additions so 32 KiB remains for explicit resolution. Open another thread when reply capacity is full, retaining this history.","inputSchema":{"type":"object","properties":{"thread_id":{"type":"string"},"expected_version":{"type":"string"},"text":{"type":"string"},"suggest_resolve":{"type":"boolean"}},"required":["thread_id","expected_version","text","suggest_resolve"],"additionalProperties":false}}),
    ];
    if role == MessageAuthor::Coordinator {
        tools.push(json!({"name":"lab_set_material_comment_status","description":"Explicitly resolve or reopen one exact thread with a recorded note (max 4096 UTF-8 bytes), using expected_version CAS. Only the authorized current coordinator or user changes status. A prose summary does not resolve a thread; this decision does not revise, pause, or restart its source Task/Run.","inputSchema":{"type":"object","properties":{"thread_id":{"type":"string"},"expected_version":{"type":"string"},"status":{"enum":["open","resolved"]},"note":{"type":"string"}},"required":["thread_id","expected_version","status","note"],"additionalProperties":false}}));
    }
    tools
}

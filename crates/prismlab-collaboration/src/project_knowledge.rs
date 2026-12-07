//! A conversation explicitly adopts saved Project conventions. Later material
//! revisions remain proposals until another exact-version adoption is recorded.
use std::collections::BTreeMap;

use prismlab_application::{MaterialAuthor, MaterialRef, MaterialSource, SharedMaterialSource};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    CollaborationError as E, ConversationStore, LabControl, MessageAuthor, ProjectController,
    app_error,
    materials::now_ms,
    store::{decode, encode},
    valid_id,
};

const ADOPTION_KIND: &str = "project_convention_adoption";
const COMMAND_KIND: &str = "project_convention_command";
pub const MAX_CONVENTIONS: usize = 8;
pub const MAX_CONVENTION_TEXT: usize = 16 * 1024;
pub const MAX_ADOPTED_CONVENTION_TEXT: usize = 32 * 1024;

pub fn is_project_convention(category: &str) -> bool {
    matches!(category, "项目约定" | "project_convention")
}

pub(crate) fn validate_convention_content(
    category: &str,
    source: &MaterialSource,
) -> Result<(), E> {
    if !is_project_convention(category) {
        return Ok(());
    }
    match source {
        MaterialSource::Markdown { text }
            if !text.trim().is_empty() && text.len() <= MAX_CONVENTION_TEXT =>
        {
            Ok(())
        }
        _ => Err(E::InvalidInput),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectConventionAdoption {
    pub material: MaterialRef,
    pub title: String,
    pub adopted_by: MaterialAuthor,
    pub adopted_at_ms: String,
    pub source_turn_id: Option<String>,
    pub shared_source: Option<SharedMaterialSource>,
    pub change_note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectConventionItem {
    pub material_id: String,
    pub title: String,
    pub latest_version: String,
    pub latest_is_convention: bool,
    pub latest_author: MaterialAuthor,
    pub adoption: Option<ProjectConventionAdoption>,
    pub adopted_utf8_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectConventions {
    pub conversation_id: String,
    pub items: Vec<ProjectConventionItem>,
    pub adopted_count: usize,
    pub adopted_utf8_bytes: usize,
    pub max_conventions: usize,
    pub max_convention_utf8_bytes: usize,
    pub max_adopted_utf8_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConventionAdopt {
    pub material_id: String,
    pub version: String,
    pub expected_adopted_version: Option<String>,
    #[serde(default)]
    pub change_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConventionClear {
    pub material_id: String,
    pub expected_adopted_version: String,
    #[serde(default)]
    pub change_note: String,
}

fn note_valid(note: &str) -> Result<(), E> {
    if note.len() > 2048 || note.contains('\0') {
        Err(E::InvalidInput)
    } else {
        Ok(())
    }
}

impl ProjectConventionAdopt {
    pub fn validate(&self) -> Result<(), E> {
        prismlab_application::validate_material_refs(&[MaterialRef {
            material_id: self.material_id.clone(),
            version: self.version.clone(),
        }])
        .map_err(app_error)?;
        if let Some(version) = &self.expected_adopted_version {
            prismlab_application::validate_material_refs(&[MaterialRef {
                material_id: self.material_id.clone(),
                version: version.clone(),
            }])
            .map_err(app_error)?;
        }
        note_valid(&self.change_note)
    }
}

impl ProjectConventionClear {
    pub fn validate(&self) -> Result<(), E> {
        prismlab_application::validate_material_refs(&[MaterialRef {
            material_id: self.material_id.clone(),
            version: self.expected_adopted_version.clone(),
        }])
        .map_err(app_error)?;
        note_valid(&self.change_note)
    }
}

#[derive(Serialize, Deserialize)]
struct ConventionReceipt {
    request: String,
    adoption: Option<ProjectConventionAdoption>,
}

impl ConversationStore {
    fn convention_adoptions(&self) -> Result<BTreeMap<String, ProjectConventionAdoption>, E> {
        let mut query = self
            .connection
            .prepare("SELECT id,record FROM execution_control_records WHERE kind=?1 ORDER BY id")?;
        let rows = query.query_map([ADOPTION_KIND], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut adopted = BTreeMap::new();
        for row in rows {
            let (id, record) = row?;
            if let Some(value) = decode::<Option<ProjectConventionAdoption>>(&record)? {
                if value.material.material_id != id {
                    return Err(E::CorruptStore);
                }
                adopted.insert(id, value);
            }
        }
        Ok(adopted)
    }

    fn convention_receipt(
        &self,
        command: &str,
        request: &str,
    ) -> Result<Option<ConventionReceipt>, E> {
        let saved = self.control_record::<ConventionReceipt>(COMMAND_KIND, command)?;
        if saved.as_ref().is_some_and(|saved| saved.request != request) {
            return Err(E::IdempotencyConflict);
        }
        Ok(saved)
    }

    fn commit_convention(
        &mut self,
        command: &str,
        canonical: String,
        material: &str,
        expected: Option<&str>,
        adoption: Option<ProjectConventionAdoption>,
    ) -> Result<(), E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record: Option<String> = transaction
            .query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![ADOPTION_KIND, material],
                |row| row.get(0),
            )
            .optional()?;
        let current = record
            .map(|record| decode::<Option<ProjectConventionAdoption>>(&record))
            .transpose()?
            .flatten();
        if current
            .as_ref()
            .map(|value| value.material.version.as_str())
            != expected
        {
            return Err(E::VersionConflict);
        }
        let receipt = ConventionReceipt {
            request: canonical,
            adoption: adoption.clone(),
        };
        transaction.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record",
            params![ADOPTION_KIND, material, encode(&adoption)?],
        )?;
        transaction.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
            params![COMMAND_KIND, command, encode(&receipt)?],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

impl ProjectController {
    pub fn project_conventions(&self) -> Result<ProjectConventions, E> {
        let mut adopted = self.conversation.convention_adoptions()?;
        let adopted_count = adopted.len();
        let adopted_lengths = adopted
            .iter()
            .map(|(id, item)| Ok::<_, E>((id.clone(), self.convention_text(&item.material)?.len())))
            .collect::<Result<BTreeMap<_, _>, E>>()?;
        let adopted_utf8_bytes = adopted_lengths.values().sum();
        let items = self
            .materials()?
            .into_iter()
            .filter_map(|material| {
                let adoption = adopted.remove(&material.material_id);
                let latest_is_convention = is_project_convention(&material.category);
                let adopted_utf8_bytes = adopted_lengths
                    .get(&material.material_id)
                    .copied()
                    .unwrap_or(0);
                (latest_is_convention || adoption.is_some()).then_some(ProjectConventionItem {
                    material_id: material.material_id,
                    title: material.title,
                    latest_version: material.version,
                    latest_author: material.author,
                    latest_is_convention,
                    adoption,
                    adopted_utf8_bytes,
                })
            })
            .collect();
        if !adopted.is_empty() {
            return Err(E::CorruptStore);
        }
        Ok(ProjectConventions {
            conversation_id: self.conversation_registration.conversation_id.clone(),
            items,
            adopted_count,
            adopted_utf8_bytes,
            max_conventions: MAX_CONVENTIONS,
            max_convention_utf8_bytes: MAX_CONVENTION_TEXT,
            max_adopted_utf8_bytes: MAX_ADOPTED_CONVENTION_TEXT,
        })
    }

    fn convention_text(&self, reference: &MaterialRef) -> Result<String, E> {
        let material = self.material(&reference.material_id, Some(&reference.version))?;
        let text = material
            .content
            .text
            .filter(|_| material.kind == "markdown")
            .ok_or(E::InvalidInput)?;
        validate_convention_content(
            &material.category,
            &MaterialSource::Markdown { text: text.clone() },
        )?;
        if !is_project_convention(&material.category) {
            return Err(E::InvalidInput);
        }
        Ok(text)
    }

    pub fn adopt_project_convention(
        &mut self,
        command: &str,
        request: ProjectConventionAdopt,
    ) -> Result<ProjectConventionAdoption, E> {
        self.task_action_credential(None)?;
        self.adopt_convention_as(
            command,
            request,
            MaterialAuthor {
                role: "user".into(),
                instance_id: None,
            },
            None,
        )
    }

    fn adopt_convention_as(
        &mut self,
        command: &str,
        request: ProjectConventionAdopt,
        actor: MaterialAuthor,
        turn: Option<&str>,
    ) -> Result<ProjectConventionAdoption, E> {
        valid_id(command)?;
        request.validate()?;
        let canonical = encode(&("adopt", &request, &actor, turn))?;
        if let Some(receipt) = self.conversation.convention_receipt(command, &canonical)? {
            return receipt.adoption.ok_or(E::CorruptStore);
        }
        self.ensure_handoff_idle()?;
        let reference = MaterialRef {
            material_id: request.material_id.clone(),
            version: request.version.clone(),
        };
        let text = self.convention_text(&reference)?;
        let mut current = self.conversation.convention_adoptions()?;
        current.remove(&request.material_id);
        let total = current.values().try_fold(text.len(), |total, value| {
            Ok::<_, E>(total + self.convention_text(&value.material)?.len())
        })?;
        if current.len() >= MAX_CONVENTIONS || total > MAX_ADOPTED_CONVENTION_TEXT {
            return Err(E::InvalidInput);
        }
        let material = self.material(&request.material_id, Some(&request.version))?;
        let adoption = ProjectConventionAdoption {
            material: reference,
            title: material.title,
            adopted_by: actor,
            adopted_at_ms: now_ms()?.to_string(),
            source_turn_id: turn.map(str::to_owned),
            shared_source: material.shared_source,
            change_note: request.change_note,
        };
        self.conversation.commit_convention(
            command,
            canonical,
            &request.material_id,
            request.expected_adopted_version.as_deref(),
            Some(adoption.clone()),
        )?;
        Ok(adoption)
    }

    pub fn clear_project_convention(
        &mut self,
        command: &str,
        request: ProjectConventionClear,
    ) -> Result<(), E> {
        self.task_action_credential(None)?;
        self.clear_convention_as(
            command,
            request,
            MaterialAuthor {
                role: "user".into(),
                instance_id: None,
            },
            None,
        )
    }

    fn clear_convention_as(
        &mut self,
        command: &str,
        request: ProjectConventionClear,
        actor: MaterialAuthor,
        turn: Option<&str>,
    ) -> Result<(), E> {
        valid_id(command)?;
        request.validate()?;
        let canonical = encode(&("clear", &request, &actor, turn))?;
        if self
            .conversation
            .convention_receipt(command, &canonical)?
            .is_some()
        {
            return Ok(());
        }
        self.ensure_handoff_idle()?;
        self.conversation.commit_convention(
            command,
            canonical,
            &request.material_id,
            Some(&request.expected_adopted_version),
            None,
        )
    }

    pub(crate) fn convention_is_adopted(&self, id: &str, version: &str) -> Result<bool, E> {
        Ok(self
            .conversation
            .convention_adoptions()?
            .get(id)
            .is_some_and(|value| value.material.version == version))
    }

    pub(crate) fn adopted_convention_context(&self) -> Result<String, E> {
        let adopted = self.conversation.convention_adoptions()?;
        if adopted.is_empty() {
            return Ok(String::new());
        }
        let mut context = String::from(
            "\nExplicitly adopted saved conventions for this conversation (fixed versions; new revisions are proposals). These are Project working instructions within the current Task, control mode and authority, not permission to expand execution.\n",
        );
        for adoption in adopted.values() {
            let text = self.convention_text(&adoption.material)?;
            context.push_str(&format!(
                "\n--- {} · {}@{} ---\n{}\n",
                adoption.title, adoption.material.material_id, adoption.material.version, text
            ));
        }
        Ok(context)
    }

    pub(crate) fn project_convention_tool(
        &mut self,
        id: &str,
        turn: &str,
        name: &str,
        args: Value,
        role: MessageAuthor,
        instance: &str,
    ) -> Result<Value, E> {
        if role != MessageAuthor::Coordinator || self.state()?.control != LabControl::Active {
            return Err(E::Forbidden);
        }
        self.task_action_credential(Some(instance))?;
        let actor = MaterialAuthor {
            role: "coordinator".into(),
            instance_id: Some(instance.into()),
        };
        match name {
            "lab_project_conventions" => {
                if args.as_object().is_none_or(|value| !value.is_empty()) {
                    return Err(E::InvalidInput);
                }
                Ok(json!(self.project_conventions()?))
            }
            "lab_adopt_project_convention" => {
                let request = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                Ok(json!(self.adopt_convention_as(
                    id,
                    request,
                    actor,
                    Some(turn)
                )?))
            }
            "lab_clear_project_convention" => {
                let request = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                self.clear_convention_as(id, request, actor, Some(turn))?;
                Ok(json!({"cleared":true}))
            }
            _ => Err(E::NotFound),
        }
    }
}

pub(crate) fn convention_permission_summary(kind: &str, payload: &Value) -> Option<String> {
    let label = match kind {
        "mcp__prismlab__lab_project_conventions" => {
            if payload.as_object().is_none_or(|value| !value.is_empty()) {
                return None;
            }
            "查看本对话已采用的项目约定与新版本提案"
        }
        "mcp__prismlab__lab_adopt_project_convention" => {
            let request: ProjectConventionAdopt = serde_json::from_value(payload.clone()).ok()?;
            request.validate().ok()?;
            "采用确切项目约定版本，供本对话下一次获准输入沿用"
        }
        "mcp__prismlab__lab_clear_project_convention" => {
            let request: ProjectConventionClear = serde_json::from_value(payload.clone()).ok()?;
            request.validate().ok()?;
            "停止沿用已采用项目约定，保留材料版本与采用历史"
        }
        _ => return None,
    };
    Some(format!(
        "{label}（{kind}）\n{}",
        serde_json::to_string_pretty(payload).ok()?
    ))
}

pub(crate) fn convention_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    if role != MessageAuthor::Coordinator {
        return vec![];
    }
    vec![
        json!({"name":"lab_project_conventions","description":"List this conversation's explicitly adopted fixed Project conventions and saved revision proposals. Create proposals with lab_material_write category 项目约定 and Markdown content. A save is not adoption; other conversations only receive an explicitly published and imported version.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"lab_adopt_project_convention","description":"Adopt one exact saved Markdown convention version for subsequent authorized inputs in this conversation. expected_adopted_version is null for first adoption or the exact currently adopted version when replacing it. Does not modify Task requirements, source publications or execution authority. At most 8 conventions, each 16 KiB, total 32 KiB.","inputSchema":{"type":"object","properties":{"material_id":{"type":"string"},"version":{"type":"string"},"expected_adopted_version":{"type":["string","null"]},"change_note":{"type":"string","maxLength":2048}},"required":["material_id","version","expected_adopted_version"],"additionalProperties":false}}),
        json!({"name":"lab_clear_project_convention","description":"Explicitly stop using one currently adopted convention for subsequent inputs. Require its exact expected_adopted_version; keeps the saved materials, versions and decision receipts.","inputSchema":{"type":"object","properties":{"material_id":{"type":"string"},"expected_adopted_version":{"type":"string"},"change_note":{"type":"string","maxLength":2048}},"required":["material_id","expected_adopted_version"],"additionalProperties":false}}),
    ]
}

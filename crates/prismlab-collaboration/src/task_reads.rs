//! Task-scoped reads of returned facts and redacted native activity.

use prismlab_application::{Command, FactKind, MessageKind as OutboxKind, Recipient};
use prismlab_domain::TaskId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

const READ_BYTES: usize = 8 * 1024;
const PAGE_BYTES: usize = 60 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ReadCursor {
    Activities {
        task_id: String,
        run_id: String,
        turn_id: Option<String>,
        after: u64,
    },
    Detail {
        task_id: String,
        run_id: String,
        activity_id: String,
        detail_id: String,
        rev: u64,
        offset: usize,
    },
    Feedback {
        task_id: String,
        message_id: String,
        offset: usize,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    view: String,
    task_id: Option<String>,
    run_id: Option<String>,
    turn_id: Option<String>,
    message_id: Option<String>,
    activity_id: Option<String>,
    detail_id: Option<String>,
    cursor: Option<ReadCursor>,
    limit: Option<u8>,
}

fn prefix(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn piece(text: &str, offset: usize) -> Result<(&str, usize), E> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return Err(E::InvalidInput);
    }
    let value = prefix(&text[offset..], READ_BYTES);
    Ok((value, offset + value.len()))
}

impl ProjectController {
    pub(crate) fn task_read_tool(
        &self,
        args: Value,
        role: MessageAuthor,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<Value, E> {
        let read: Read = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
        let task = read
            .task_id
            .as_deref()
            .or_else(|| worker.map(|worker| worker.task_id.as_str()))
            .ok_or(E::InvalidInput)?;
        let view = self
            .application
            .task(&TaskId::new(task).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?;
        if role == MessageAuthor::Coordinator {
            if view
                .task
                .coordinator()
                .is_none_or(|owner| owner.as_str() != instance)
            {
                return Err(E::Forbidden);
            }
        } else if worker
            .is_none_or(|worker| worker.task_id != task || worker.instance_id != instance)
        {
            return Err(E::Forbidden);
        }
        if read.view == "feedback" {
            if role != MessageAuthor::Coordinator
                || read.run_id.is_some()
                || read.turn_id.is_some()
                || read.activity_id.is_some()
                || read.detail_id.is_some()
                || read.limit.is_some()
            {
                return Err(E::InvalidInput);
            }
            return self.read_task_feedback(task, instance, &read);
        }
        if read.view != "activity" || read.message_id.is_some() {
            return Err(E::InvalidInput);
        }
        let turn = read
            .turn_id
            .as_deref()
            .map(|id| self.conversation.turn(id))
            .transpose()?;
        let run = read
            .run_id
            .as_deref()
            .or_else(|| turn.as_ref().and_then(|turn| turn.run_id.as_deref()))
            .or_else(|| worker.map(|worker| worker.run_id.as_str()))
            .or_else(|| view.task.runs().last().map(|run| run.id.as_str()))
            .ok_or(E::NotFound)?;
        if !view
            .task
            .runs()
            .iter()
            .any(|record| record.id.as_str() == run)
            || turn.as_ref().is_some_and(|turn| {
                turn.task_id.as_deref() != Some(task) || turn.run_id.as_deref() != Some(run)
            })
        {
            return Err(E::Forbidden);
        }
        if role != MessageAuthor::Coordinator && worker.is_none_or(|worker| worker.run_id != run) {
            return Err(E::Forbidden);
        }
        if let Some(activity) = &read.activity_id {
            if read.limit.is_some() {
                return Err(E::InvalidInput);
            }
            let record = self.conversation.activity(activity)?;
            if record.task_id.as_deref() != Some(task)
                || record.run_id.as_deref() != Some(run)
                || read
                    .turn_id
                    .as_ref()
                    .is_some_and(|turn| turn != &record.turn_id)
            {
                return Err(E::Forbidden);
            }
            let Some(detail) = &read.detail_id else {
                if read.cursor.is_some() {
                    return Err(E::InvalidInput);
                }
                return Ok(
                    json!({"view":"activity","task_id":task,"run_id":run,"activity":activity_view(&record)}),
                );
            };
            if !record
                .details
                .iter()
                .any(|reference| &reference.id == detail)
            {
                return Err(E::NotFound);
            }
            let offset = match &read.cursor {
                None => 0,
                Some(ReadCursor::Detail {
                    task_id,
                    run_id,
                    activity_id,
                    detail_id,
                    rev,
                    offset,
                }) if task_id == task
                    && run_id == run
                    && activity_id == activity
                    && detail_id == detail
                    && *rev == record.rev =>
                {
                    *offset
                }
                _ => return Err(E::InvalidInput),
            };
            let detail_text = self.conversation.activity_detail(activity, detail)?;
            let (text, end) = piece(&detail_text.text, offset)?;
            let next = (end < detail_text.text.len()).then(|| ReadCursor::Detail {
                task_id: task.into(),
                run_id: run.into(),
                activity_id: activity.clone(),
                detail_id: detail.clone(),
                rev: record.rev,
                offset: end,
            });
            return Ok(
                json!({"view":"activity","task_id":task,"run_id":run,"turn_id":record.turn_id,"activity_id":activity,"detail_id":detail,"kind":detail_text.kind,"file_path":detail_text.file_path,"text":text,"offset":offset,"total_bytes":detail_text.text.len(),"source_truncated":detail_text.truncated,"next_cursor":next}),
            );
        }
        if read.detail_id.is_some() {
            return Err(E::InvalidInput);
        }
        let limit = read.limit.unwrap_or(20);
        if !(1..=50).contains(&limit) {
            return Err(E::InvalidInput);
        }
        let after = match &read.cursor {
            None => 0,
            Some(ReadCursor::Activities {
                task_id,
                run_id,
                turn_id,
                after,
            }) if task_id == task && run_id == run && turn_id == &read.turn_id => *after,
            _ => return Err(E::InvalidInput),
        };
        let records = self.conversation.task_activity_page(
            task,
            run,
            read.turn_id.as_deref(),
            after,
            usize::from(limit) + 1,
        )?;
        let mut items = vec![];
        let mut bytes = 0;
        let mut last = after;
        for record in records.iter().take(usize::from(limit)) {
            let item = activity_view(record);
            let size = serde_json::to_vec(&item)
                .map_err(|_| E::CorruptStore)?
                .len();
            if bytes + size > PAGE_BYTES {
                if items.is_empty() {
                    return Err(E::CorruptStore);
                }
                break;
            }
            bytes += size;
            last = record.order;
            items.push(item);
        }
        let next = (items.len() < records.len()).then(|| ReadCursor::Activities {
            task_id: task.into(),
            run_id: run.into(),
            turn_id: read.turn_id.clone(),
            after: last,
        });
        Ok(
            json!({"view":"activity","task_id":task,"run_id":run,"turn_id":read.turn_id,"activities":items,"next_cursor":next}),
        )
    }

    fn read_task_feedback(&self, task: &str, instance: &str, read: &Read) -> Result<Value, E> {
        let id = read.message_id.as_deref().ok_or(E::InvalidInput)?;
        let message = self.conversation.message(id)?;
        if message.task_id.as_deref() != Some(task)
            || message.author != MessageAuthor::Lab
            || message.kind != MessageKind::Status
            || message.recipient.as_deref() != Some(instance)
        {
            return Err(E::Forbidden);
        }
        let source = self
            .application
            .outbox(message.source_outbox.ok_or(E::InvalidInput)?)
            .map_err(app_error)?;
        let Command::RecordFact(mut fact) = source.message.command else {
            return Err(E::InvalidInput);
        };
        if source.message.kind != OutboxKind::Feedback
            || source.message.task != task
            || source.message.run != fact.run_id
            || message.run_id.as_deref() != Some(fact.run_id.as_str())
            || source.message.executor != fact.instance_id
            || message.instance_id.as_deref() != Some(fact.instance_id.as_str())
            || source.message.recipient != Recipient::Instance(instance.into())
        {
            return Err(E::Forbidden);
        }
        if matches!(&fact.kind, FactKind::Submitted(_)) {
            return Err(E::InvalidInput);
        }
        let offset = match &read.cursor {
            None => 0,
            Some(ReadCursor::Feedback {
                task_id,
                message_id,
                offset,
            }) if task_id == task && message_id == id => *offset,
            _ => return Err(E::InvalidInput),
        };
        let mut next = None;
        let mut total = None;
        if let FactKind::Observation { detail, .. } = &mut fact.kind {
            total = Some(detail.len());
            let (text, end) = piece(detail, offset)?;
            next = (end < detail.len()).then(|| ReadCursor::Feedback {
                task_id: task.into(),
                message_id: id.into(),
                offset: end,
            });
            *detail = text.to_owned();
        } else if offset != 0 {
            return Err(E::InvalidInput);
        }
        Ok(
            json!({"view":"feedback","task_id":task,"message_id":id,"delivery":message.delivery,"turn_id":message.turn_id,"fact":fact,"detail_offset":offset,"detail_total_bytes":total,"next_cursor":next}),
        )
    }
}

fn activity_view(record: &ActivityRecord) -> Value {
    let input = record.input.iter().take(8).map(|field|json!({
        "label":field.label,"value":field.value.as_deref().map(|value|prefix(value,1024)),"hidden":field.hidden,
        "truncated":field.value.as_ref().is_some_and(|value|value.len()>1024),
    })).collect::<Vec<_>>();
    let mut value = json!({
        "id":record.id,"order":record.order,"rev":record.rev,"turn_id":record.turn_id,"instance_id":record.instance_id,
        "revision":record.revision,"kind":record.kind,"tool_name":record.tool_name,"summary":record.summary,"status":record.status,
        "input":input,"input_count":record.input.len(),
        "output":record.output.as_ref().map(|output|json!({"text":output.preview(4096),"total_bytes":output.total_bytes,"omitted_bytes":output.omitted_bytes,"held_bytes":output.held_bytes,"preview_truncated":output.total_bytes>4096})),
        "exit_code":record.exit_code,"cwd":record.cwd,"duration":record.duration(),"files":record.files.iter().take(16).collect::<Vec<_>>(),
        "file_count":record.files.len(),"plan":record.plan.as_ref().map(|plan|plan.iter().take(16).collect::<Vec<_>>()),
        "details":record.details.iter().take(16).collect::<Vec<_>>(),"detail_count":record.details.len(),"flags":record.flags,
    });
    if let Some(parent) = &record.parent_activity_id {
        value["parent_activity_id"] = json!(parent);
    }
    value
}

pub(crate) fn task_status_permission_summary(payload: &Value) -> Option<String> {
    let fields = payload.as_object()?;
    let view = match fields.get("view") {
        None | Some(Value::Null) => "full",
        Some(value) => value.as_str()?,
    };
    let action = if matches!(view, "activity" | "feedback") {
        let read: Read = serde_json::from_value(payload.clone()).ok()?;
        for id in [
            &read.task_id,
            &read.run_id,
            &read.turn_id,
            &read.message_id,
            &read.activity_id,
            &read.detail_id,
        ]
        .into_iter()
        .flatten()
        {
            valid_id(id).ok()?;
        }
        if view == "feedback" {
            if read.task_id.is_none()
                || read.message_id.is_none()
                || read.run_id.is_some()
                || read.turn_id.is_some()
                || read.activity_id.is_some()
                || read.detail_id.is_some()
                || read.limit.is_some()
                || read
                    .cursor
                    .as_ref()
                    .is_some_and(|cursor| !matches!(cursor, ReadCursor::Feedback { .. }))
            {
                return None;
            }
            "读取任务回流事实"
        } else {
            if read.message_id.is_some()
                || read.detail_id.is_some() && read.activity_id.is_none()
                || read
                    .limit
                    .is_some_and(|limit| !(1..=50).contains(&limit) || read.activity_id.is_some())
                || read.cursor.as_ref().is_some_and(|cursor| match cursor {
                    ReadCursor::Feedback { .. } => true,
                    ReadCursor::Activities { .. } => read.activity_id.is_some(),
                    ReadCursor::Detail { .. } => read.detail_id.is_none(),
                })
            {
                return None;
            }
            "查看任务原生活动"
        }
    } else {
        if !matches!(view, "full" | "review")
            || fields.iter().any(|(key, value)| match key.as_str() {
                "task_id" | "instance_id" | "submission_id" => {
                    !value.is_null() && !value.as_str().is_some_and(|id| valid_id(id).is_ok())
                }
                "task_ids" => !value.as_array().is_some_and(|ids| {
                    (1..=crate::batch_tools::BATCH_ITEMS).contains(&ids.len())
                        && ids
                            .iter()
                            .all(|id| id.as_str().is_some_and(|id| valid_id(id).is_ok()))
                }),
                "view" => !value.is_null() && !matches!(value.as_str(), Some("full" | "review")),
                "stage" => {
                    !value.is_null()
                        && !value.as_str().is_some_and(|stage| {
                            stage == "open" || TaskStage::parse(stage).is_some()
                        })
                }
                "offset" => !value.is_null() && !value.is_u64(),
                _ => true,
            })
        {
            return None;
        }
        if fields.contains_key("task_ids")
            && ["task_id", "instance_id", "stage", "offset", "submission_id"]
                .iter()
                .any(|key| fields.contains_key(*key))
            || fields.contains_key("task_id")
                && ["stage", "offset"]
                    .iter()
                    .any(|key| fields.contains_key(*key))
            || fields.contains_key("submission_id") && !payload["task_id"].is_string()
        {
            return None;
        }
        if fields.is_empty() {
            "列出可见任务"
        } else {
            "查看任务状态"
        }
    };
    let details = [
        ("task_id", "任务"),
        ("task_ids", "任务"),
        ("run_id", "运行"),
        ("turn_id", "轮次"),
        ("view", "视图"),
        ("submission_id", "提交"),
        ("message_id", "回流消息"),
        ("activity_id", "活动"),
        ("detail_id", "详情"),
        ("instance_id", "预览实例"),
        ("stage", "阶段"),
        ("offset", "列表位置"),
        ("limit", "每页数量"),
        ("cursor", "续读位置"),
    ]
    .iter()
    .filter_map(|(key, label)| {
        fields
            .get(*key)
            .filter(|value| !value.is_null())
            .map(|value| format!("{label}：{value}"))
    })
    .collect::<Vec<_>>();
    Some(if details.is_empty() {
        action.into()
    } else {
        format!("{action}\n{}", details.join("\n"))
    })
}

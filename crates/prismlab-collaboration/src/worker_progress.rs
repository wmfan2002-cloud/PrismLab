use prismlab_application::{
    Command, FactKind, MessageKind as OutboxKind, Recipient, ReviewPolicy, TaskView,
};
use rusqlite::params;
use serde::Serialize;

use crate::{
    ChatMessage, CollaborationError as E, MessageDelivery, ProjectController, app_error,
    store::decode,
};

/// 正式提交的回流回执，取自对应 outbox 反馈的实际投递记录。
#[derive(Debug, Clone, Serialize)]
pub struct WorkerResultReturn {
    pub run_id: String,
    pub submission_id: String,
    pub revision: u32,
    pub recipient: Option<String>,
    pub delivery: MessageDelivery,
    pub message_id: String,
    pub turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<ReturnFollowUp>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ReturnFollowUp {
    Reminded { count: u8 },
    Unhandled,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerProgress {
    pub review_policy: ReviewPolicy,
    pub result_return: Option<WorkerResultReturn>,
}

impl ProjectController {
    /// 与 worker 卡片选择同一 Run／修订的提交；查询不会投递消息或唤醒 Agent。
    pub fn worker_progress(&self, view: &TaskView) -> Result<WorkerProgress, E> {
        let mut progress = WorkerProgress {
            review_policy: self
                .application
                .task_customization(view.task.id())
                .map_err(app_error)?
                .map(|value| value.review_policy)
                .unwrap_or(ReviewPolicy::CoordinatorOrUser),
            result_return: None,
        };
        let Some(run) = view.task.runs().last() else {
            return Ok(progress);
        };
        let revision = run.revision_for_progress();
        let Some(submission) = view
            .task
            .submissions()
            .iter()
            .rev()
            .find(|submission| submission.run_id == run.id && submission.revision == revision)
        else {
            return Ok(progress);
        };

        // task 索引缩小读取范围；展示用 submission 没有 source_outbox，不参与回执判断。
        let mut query = self.conversation.connection.prepare(
            "SELECT record FROM messages WHERE task=?1 AND json_extract(record,'$.run_id')=?2 \
             AND json_extract(record,'$.source_outbox') IS NOT NULL ORDER BY seq DESC",
        )?;
        let rows = query.query_map(params![view.task.id().as_str(), run.id.as_str()], |row| {
            row.get::<_, String>(0)
        })?;
        for row in rows {
            let message: ChatMessage = decode(&row?)?;
            let Some(source) = message.source_outbox else {
                continue;
            };
            let outbox = self.application.outbox(source).map_err(app_error)?;
            if outbox.message.kind != OutboxKind::Feedback {
                continue;
            }
            let Command::RecordFact(fact) = &outbox.message.command else {
                continue;
            };
            let FactKind::Submitted(value) = &fact.kind else {
                continue;
            };
            if value.id != submission.id.as_str() {
                continue;
            }
            let recipient = match &outbox.message.recipient {
                Recipient::Instance(id) => Some(id.clone()),
                Recipient::User => None,
            };
            if outbox.message.task != view.task.id().as_str()
                || outbox.message.run != run.id.as_str()
                || outbox.message.revision != submission.revision.get()
                || fact.run_id != run.id.as_str()
                || fact.revision != submission.revision.get()
                || message.task_id.as_deref() != Some(view.task.id().as_str())
                || message.run_id.as_deref() != Some(run.id.as_str())
                || message.instance_id.as_deref() != Some(outbox.message.executor.as_str())
                || message.recipient != recipient
            {
                return Err(E::CorruptStore);
            }
            progress.result_return = Some(WorkerResultReturn {
                run_id: run.id.as_str().into(),
                submission_id: submission.id.as_str().into(),
                revision: submission.revision.get(),
                recipient,
                delivery: message.delivery,
                follow_up: self.return_follow_up(&message.id)?,
                message_id: message.id,
                turn_id: message.turn_id,
            });
            break;
        }
        Ok(progress)
    }

    fn return_follow_up(&self, message: &str) -> Result<Option<ReturnFollowUp>, E> {
        if self
            .conversation
            .message_exists(&format!("return-unhandled-{message}"))?
        {
            return Ok(Some(ReturnFollowUp::Unhandled));
        }
        for count in (1..=crate::input_recovery::RETURN_FOLLOW_UPS).rev() {
            if self
                .conversation
                .message_exists(&format!("return-due-{message}-{count}"))?
            {
                return Ok(Some(ReturnFollowUp::Reminded { count }));
            }
        }
        Ok(None)
    }
}

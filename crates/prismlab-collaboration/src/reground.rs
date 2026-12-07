//! Re-ground the next admitted input from current Lab records, once per boundary.

use std::collections::BTreeSet;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{CollaborationError as E, *};

pub const REGROUND_STATE_CHARS: usize = 6_000;
pub const REGROUND_HISTORY_CHARS: usize = 12_000;
const HISTORY_ENTRY_CHARS: usize = 4_000;
const HISTORY_READ_BYTES: usize = 64 * 1024;
const OMISSION: &str =
    "\n[其余记录已省略；当前任务和计划通过 lab_task_status / lab_plan_status 回读。]";
const MIDDLE: &str = "\n[中间内容已省略]\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextRegroundReason {
    Compacted,
    Resumed,
    NewCoordinatorSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextRegroundPending {
    pub id: String,
    pub attempt_id: String,
    pub reason: ContextRegroundReason,
    pub observed_at_ms: u64,
    #[serde(default)]
    pub carried_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextRegroundDelivery {
    pub session_id: String,
    pub marker_id: String,
    pub reason: ContextRegroundReason,
    pub state_version: u64,
    #[serde(default)]
    pub delivered: bool,
}

pub(crate) fn admit(lab: &mut LabState, turn: &ChatTurn) -> Result<bool, E> {
    if turn.summary_only {
        return Ok(false);
    }
    let Some(marker) = lab.context_reground_pending.get_mut(&turn.session_id) else {
        return Ok(false);
    };
    marker.carried_by = Some(turn.id.clone());
    lab.context_reground_deliveries.insert(
        turn.id.clone(),
        ContextRegroundDelivery {
            session_id: turn.session_id.clone(),
            marker_id: marker.id.clone(),
            reason: marker.reason,
            state_version: lab.version.checked_add(1).ok_or(E::CorruptStore)?,
            delivered: false,
        },
    );
    Ok(true)
}

pub(crate) fn acknowledge(lab: &mut LabState, turn: &ChatTurn) -> bool {
    let Some(delivery) = lab.context_reground_deliveries.get_mut(&turn.id) else {
        return false;
    };
    if delivery.delivered || delivery.session_id != turn.session_id {
        return false;
    }
    delivery.delivered = true;
    if lab
        .context_reground_pending
        .get(&turn.session_id)
        .is_some_and(|pending| pending.id == delivery.marker_id)
    {
        lab.context_reground_pending.remove(&turn.session_id);
    }
    true
}

impl ProjectController {
    pub(crate) fn record_context_reground(
        &mut self,
        session: &str,
        reason: ContextRegroundReason,
    ) -> Result<ContextRegroundPending, E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        let attempt = active.context.attempt_id.clone();
        if let Some(marker) = self.state()?.context_reground_pending.get(session)
            && marker.attempt_id == attempt
            && marker.carried_by.is_none()
            && (marker.reason == reason || marker.reason == ContextRegroundReason::Compacted)
        {
            return Ok(marker.clone());
        }
        let marker = ContextRegroundPending {
            id: fresh_id("reground-")?,
            attempt_id: attempt,
            reason,
            observed_at_ms: crate::materials::now_ms()?,
            carried_by: None,
        };
        self.conversation
            .decide(&marker.id, None, &(session, &marker), |state| {
                state
                    .context_reground_pending
                    .insert(session.into(), marker.clone());
                Ok(())
            })?;
        Ok(marker)
    }

    pub(crate) fn observe_context_compacted(
        &mut self,
        session: &str,
        turn_key: Option<String>,
    ) -> Result<(), E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if !active.confirmed || active.closed || active.failed {
            return Ok(());
        }
        let record = self.application.session(session).map_err(app_error)?;
        if record.current_attempt().id != active.context.attempt_id {
            return Ok(());
        }
        let turn = turn_key.map(|id| self.conversation.turn(&id)).transpose()?;
        if turn.as_ref().is_some_and(|turn| {
            turn.session_id != session || turn.attempt_id != active.context.attempt_id
        }) {
            return Ok(());
        }
        let marker = self.record_context_reground(session, ContextRegroundReason::Compacted)?;
        if let Some(channel) = self.channels.get_mut(session) {
            channel.last_event = std::time::Instant::now();
            channel.progressed = channel.last_event;
        }
        if let Some(turn) = turn {
            self.buffer_activity(
                session,
                &turn,
                format!("act-compaction:{}", marker.id),
                |entry| entry.context_compacted(crate::activity_store::now_ms()),
            )?;
        }
        Ok(())
    }

    pub(crate) fn reground_prompt(&self, turn: &ChatTurn) -> Result<Option<String>, E> {
        let state = self.state()?;
        let handoff = state
            .handoffs
            .iter()
            .filter(|h| h.turn_id.as_deref() == Some(turn.id.as_str()))
            .map(|h| {
                format!(
                    "主控切换上下文 {}：\n{}\n{}",
                    h.command_id, h.summary, h.note
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let reground = state
            .context_reground_deliveries
            .get(&turn.id)
            .is_some_and(|delivery| delivery.session_id == turn.session_id);
        if turn.summary_only || !reground && handoff.is_empty() {
            return Ok(None);
        }
        let worker = self
            .channels
            .get(&turn.session_id)
            .and_then(|channel| channel.worker.as_ref());
        let mut context = self.recovery_digest(&turn.instance_id, worker)?;
        if !handoff.is_empty() {
            context.push_str("\n\n");
            context.extend(handoff.chars().take(24_000));
        }
        Ok(Some(context))
    }

    pub(crate) fn recovery_digest(
        &self,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<String, E> {
        let state = self.state()?;
        let facts = self.stage_facts()?;
        let coordinated = if worker.is_none() {
            self.coordinated_stages(&facts, instance)?
        } else {
            vec![]
        };
        let owned = coordinated
            .iter()
            .map(|task| task.view.task.id().as_str().to_owned())
            .collect::<BTreeSet<_>>();
        let task_visible = |task: Option<&str>| {
            worker.map_or_else(
                || task.is_some_and(|task| owned.contains(task)),
                |worker| task == Some(worker.task_id.as_str()),
            )
        };
        let mut context = TextBudget::new(REGROUND_STATE_CHARS);
        context.add(format!("Lab 当前状态（版本 {}，模式 {:?}，控制 {:?}）。以下记录补回工作上下文；行动仍按当前任务、控制模式与授权入口进行。", state.version, state.mode, state.control));
        for question in state.questions.values().filter(|question| {
            question.answer.is_none()
                && question.closed_reason.is_none()
                && (task_visible(question.task_id.as_deref())
                    || question.task_id.is_none() && question.instance_id == instance)
        }) {
            let waiting = if question.task_id.is_none() {
                "用户"
            } else {
                "主控（用户也可代答）"
            };
            context.add(format!(
                "未答问题 {}：{}；提出者 {}，等待{}。",
                question.id,
                middle(&question.question, 260),
                question.instance_id,
                waiting
            ));
        }
        for approval in state.approvals.values().filter(|approval| {
            approval_requires_user(approval)
                && (task_visible(approval.task_id.as_deref())
                    || approval.task_id.is_none()
                        && (approval.instance_id == instance
                            || approval.payload["coordinator"] == instance))
        }) {
            context.add(format!(
                "等待用户的审批 {}（{}，已记录决定 {:?}）：{}",
                approval.id,
                approval.kind,
                approval.decision,
                middle(&approval.summary, 220)
            ));
        }
        if let Some(worker) = worker {
            let view = self
                .application
                .task(&prismlab_domain::TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?;
            let stage = self.task_stage(&facts, &view)?;
            let run = view
                .task
                .runs()
                .iter()
                .find(|run| run.id.as_str() == worker.run_id)
                .ok_or(E::CorruptStore)?;
            context.add(format!("本任务：{}", json!({"task_id":worker.task_id,"run_id":worker.run_id,
                "current_revision":view.task.current_revision().number.get(),"adopted_revision":run.revision_for_progress().get(),
                "stage":stage,"goal":middle(view.task.current_revision().requirements.goal(),500),
                "review_candidate_id":view.task.current_review_candidate().map(|submission|submission.id.as_str())})));
        } else {
            for plan in self.application.plans().map_err(app_error)? {
                if !plan.tasks.is_empty()
                    && !plan.tasks.iter().any(|task| owned.contains(&task.task_id))
                {
                    continue;
                }
                let next = plan.definition.steps.iter().find(|step| {
                    let task = plan.tasks.iter().find(|task| task.step_id == step.step_id);
                    task.is_none_or(|task| {
                        coordinated
                            .iter()
                            .find(|candidate| candidate.view.task.id().as_str() == task.task_id)
                            .is_none_or(|candidate| candidate.stage.stage != TaskStage::Done)
                    })
                });
                if let Some(next) = next {
                    context.add(format!("当前计划：{}", json!({"plan_id":plan.plan_id,"version":plan.version,
                        "name":middle(&plan.definition.name,160),"state":plan.state,"next_step_id":next.step_id,
                        "next_step":middle(&next.requirements.goal,220),"task_id":plan.tasks.iter().find(|task|task.step_id==next.step_id).map(|task|&task.task_id)})));
                }
            }
            for task in coordinated
                .iter()
                .filter(|task| task.stage.stage != TaskStage::Done)
            {
                context.add(format!("当前任务：{}", json!({"task_id":task.view.task.id().as_str(),
                    "revision":task.view.task.current_revision().number.get(),"stage":task.stage,
                    "goal":middle(task.view.task.current_revision().requirements.goal(),160),
                    "live_runs":task.view.task.runs().iter().filter(|run|run.is_live()).map(|run|json!({"run_id":run.id.as_str(),"executor":run.instance_id.as_str(),"revision":run.revision_for_progress().get()})).collect::<Vec<_>>(),
                    "review_candidate_id":task.view.task.current_review_candidate().map(|submission|submission.id.as_str())})));
            }
            context.add(
                "先回读当前 Task／计划；有 live_runs 的工作继续使用原 Task、Run，不重复派发。"
                    .into(),
            );
        }
        let mut text = context.finish(OMISSION);
        {
            let mut answered = state
                .questions
                .values()
                .filter(|question| {
                    question.answer.is_some()
                        && (task_visible(question.task_id.as_deref())
                            || question.task_id.is_none() && question.instance_id == instance)
                })
                .collect::<Vec<_>>();
            answered.sort_by_key(|question| {
                std::cmp::Reverse(
                    question
                        .answers
                        .iter()
                        .filter(|answer| answer.effective)
                        .map(|answer| answer.answered_at_ms)
                        .max()
                        .unwrap_or(0),
                )
            });
            let mut answers = TextBudget::new(4_000);
            for question in answered.iter().take(16) {
                let mut redactor = crate::activity::Redactor::default();
                let answer = question.answer.as_deref().unwrap_or("");
                let question_text = question
                    .question
                    .lines()
                    .map(|line| redactor.line(line))
                    .collect::<Vec<_>>()
                    .join("\n");
                let answer_text = answer
                    .lines()
                    .map(|line| redactor.line(line))
                    .collect::<Vec<_>>()
                    .join("\n");
                answers.add(format!(
                    "已保存问答：{}",
                    json!({"question_id":question.id,"revision":question.revision,
                    "question":middle(&question_text,800),"answer":middle(&answer_text,1_000),
                    "answered_by":question.answered_by})
                ));
            }
            answers.omitted |= answered.len() > 16;
            let answers = answers.finish("\n[部分已保存问答已省略。]");
            let available = REGROUND_HISTORY_CHARS.saturating_sub(answers.chars().count() + 2);
            let excerpt = self.conversation.recovery_history(
                instance,
                worker.map(|worker| worker.task_id.as_str()),
                worker.map(|worker| worker.run_id.as_str()),
                available,
            )?;
            if !answers.is_empty() {
                text.push_str("\n\n本对话已保存的问答：\n");
                text.push_str(&answers);
            }
            if !excerpt.is_empty() {
                text.push_str("\n\n本对话已保存的历史摘录（按消息身份与原送达状态读取）：\n");
                text.push_str(&excerpt);
            }
        }
        Ok(text)
    }
}

struct HistoryEntry {
    sequence: u64,
    text: String,
}

impl ConversationStore {
    pub fn context_reground_delivery(
        &self,
        turn: &str,
    ) -> Result<Option<ContextRegroundDelivery>, E> {
        valid_id(turn)?;
        self.turn(turn)?;
        Ok(self.state()?.context_reground_deliveries.get(turn).cloned())
    }

    fn recovery_history(
        &self,
        instance: &str,
        task: Option<&str>,
        run: Option<&str>,
        limit: usize,
    ) -> Result<String, E> {
        let mut query = self.connection.prepare(
            "WITH recent AS (
                SELECT m.seq,m.id,json_extract(m.record,'$.author') AS author,m.delivery,
                       json_extract(m.record,'$.task_id') AS task,json_extract(m.record,'$.run_id') AS run,
                       CASE WHEN length(json_extract(m.record,'$.text'))>4000
                         THEN substr(json_extract(m.record,'$.text'),1,2000)||?4||substr(json_extract(m.record,'$.text'),-1800)
                         ELSE json_extract(m.record,'$.text') END AS text
                FROM messages m LEFT JOIN turns t ON t.id=json_extract(m.record,'$.turn_id')
                WHERE (?1 IS NULL AND (json_extract(m.record,'$.author')='user' AND m.delivery='processed'
                    OR json_extract(m.record,'$.author')='coordinator' AND json_extract(t.record,'$.state')='completed'))
                   OR (?1 IS NOT NULL AND m.task=?1
                    AND (json_extract(m.record,'$.run_id')=?2 OR json_extract(m.record,'$.run_id') IS NULL)
                    AND (json_extract(m.record,'$.author')='user' AND m.delivery='processed'
                     OR json_extract(m.record,'$.author')='executor' AND json_extract(t.record,'$.state')='completed')
                    AND (m.recipient=?3 OR m.recipient IS NULL))
                ORDER BY m.seq DESC LIMIT 65
             )
             SELECT seq,id,author,delivery,task,run,
                    text,
                    CASE WHEN seq=(SELECT max(seq) FROM recent WHERE author='user') THEN 0
                         WHEN seq=(SELECT max(seq) FROM recent WHERE author IN ('coordinator','executor')) THEN 0
                         WHEN author='user' THEN 1 ELSE 2 END AS priority
             FROM recent ORDER BY priority,seq DESC"
        )?;
        let mut rows = query.query(params![task, run, instance, MIDDLE])?;
        let mut entries = vec![];
        let mut read = 0usize;
        let mut remaining = limit.saturating_sub(40);
        let mut omitted = false;
        let mut redactor = crate::activity::Redactor::default();
        while let Some(row) = rows.next()? {
            if entries.len() >= 64 {
                omitted = true;
                break;
            }
            let raw: String = row.get(6)?;
            read = read.saturating_add(raw.len());
            if read > HISTORY_READ_BYTES {
                omitted = true;
                break;
            }
            let body = raw
                .lines()
                .map(|line| redactor.line(line))
                .collect::<Vec<_>>()
                .join("\n");
            let header = json!({"message_id":row.get::<_,String>(1)?,"author":row.get::<_,String>(2)?,
                "delivery":row.get::<_,String>(3)?,"task_id":row.get::<_,Option<String>>(4)?,"run_id":row.get::<_,Option<String>>(5)?}).to_string();
            let available = remaining.saturating_sub(header.chars().count() + 3);
            if available < 128 {
                omitted = true;
                break;
            }
            let text = format!(
                "{header}\n{}",
                middle(&body, available.min(HISTORY_ENTRY_CHARS))
            );
            let size = text.chars().count() + 2;
            if size > remaining {
                omitted = true;
                break;
            }
            omitted |=
                body.contains(MIDDLE) || body.chars().count() > available.min(HISTORY_ENTRY_CHARS);
            remaining -= size;
            entries.push(HistoryEntry {
                sequence: row.get(0)?,
                text,
            });
        }
        entries.sort_by_key(|entry| entry.sequence);
        let mut text = entries
            .into_iter()
            .map(|entry| entry.text)
            .collect::<Vec<_>>()
            .join("\n\n");
        if omitted && !text.is_empty() {
            text.push_str("\n[部分历史消息或中间内容已省略。]");
        }
        Ok(text)
    }
}

struct TextBudget {
    text: String,
    remaining: usize,
    omitted: bool,
}
impl TextBudget {
    fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            remaining: limit.saturating_sub(OMISSION.chars().count()),
            omitted: false,
        }
    }
    fn add(&mut self, text: String) {
        let size = text.chars().count() + 1;
        if size > self.remaining {
            self.omitted = true;
            return;
        }
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.text.push_str(&text);
        self.remaining -= size;
    }
    fn finish(mut self, omission: &str) -> String {
        if self.omitted {
            self.text.push_str(omission);
        }
        self.text
    }
}
fn middle(text: &str, limit: usize) -> String {
    let chars = text.chars().collect::<Vec<_>>();
    if chars.len() <= limit {
        return text.into();
    }
    let marker = MIDDLE.chars().count();
    if limit <= marker {
        return chars.into_iter().take(limit).collect();
    }
    let head = (limit - marker) * 2 / 3;
    let tail = limit - marker - head;
    format!(
        "{}{MIDDLE}{}",
        chars[..head].iter().collect::<String>(),
        chars[chars.len() - tail..].iter().collect::<String>()
    )
}

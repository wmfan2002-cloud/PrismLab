//! Pi 1.3.0 RPC dialog primitives, as used by rpiv-ask-user-question 2.13.5.
//! Keep the native request and its original options in memory only; the actor
//! persists the display data and an attempt-scoped response receipt.
use super::{SessionChannel, turn_error};
use crate::{ChannelError, ChannelEvent, ChannelQuestionAnswer, ChannelQuestionInput};
use serde_json::{Value, json};

const TEXT_MAX: usize = 16 * 1024;
const OPTION_MAX: usize = 32;

pub(super) struct PendingQuestion {
    turn: String,
    tool: String,
    input: Option<ChannelQuestionInput>,
    answered: bool,
}

#[cfg(test)]
#[path = "../tests/pi_question_stop.rs"]
mod tests;

pub(super) fn notification(frame: &Value) -> bool {
    matches!(
        frame["method"].as_str(),
        Some("notify" | "setStatus" | "setWidget" | "setTitle" | "set_editor_text")
    )
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| {
        text.len() <= TEXT_MAX
            && !text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    })
}

fn parse(frame: &Value) -> Option<(&str, &str, ChannelQuestionInput)> {
    let request = frame["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))?;
    let title = text(&frame["title"]).filter(|text| !text.trim().is_empty())?;
    // This verified questionnaire sends no native timeout. Timed dialogs
    // cannot promise a still-live answer without a native expiry event.
    if frame
        .get("timeout")
        .is_some_and(|timeout| !timeout.is_null() && timeout.as_u64() != Some(0))
    {
        return None;
    }
    let input = match frame["method"].as_str()? {
        "select" => {
            let values = frame["options"].as_array()?;
            if values.is_empty() || values.len() > OPTION_MAX {
                return None;
            }
            let options = values
                .iter()
                .map(|value| {
                    text(value)
                        .filter(|value| !value.trim().is_empty())
                        .map(str::to_owned)
                })
                .collect::<Option<Vec<_>>>()?;
            if options
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != options.len()
            {
                return None;
            }
            if title.len() + options.iter().map(String::len).sum::<usize>() > TEXT_MAX {
                return None;
            }
            ChannelQuestionInput::Select { options }
        }
        "input" => ChannelQuestionInput::Input {
            placeholder: match frame.get("placeholder") {
                None | Some(Value::Null) => None,
                Some(value) => Some(text(value)?.to_owned()),
            },
        },
        _ => return None,
    };
    if frame.as_object()?.keys().any(|key| {
        !matches!(
            key.as_str(),
            "type" | "id" | "method" | "title" | "options" | "placeholder" | "timeout"
        )
    }) {
        return None;
    }
    Some((request, title, input))
}

impl SessionChannel {
    pub(super) fn pi_question_request(&mut self, turn: &str, frame: &Value) {
        if !self.driver.pi().has_question_tool(turn) {
            return self.pi_reject_ui(frame);
        }
        let Some((request, question, input)) = parse(frame) else {
            return self.pi_question_unsupported(turn);
        };
        let Some(tool) = self.driver.pi().question_tool(turn) else {
            return self.pi_question_unsupported(turn);
        };
        let safe = |text: &str| turn_error::scrub_forms(text, &self.secret_forms) == text;
        if !safe(request)
            || !safe(question)
            || match &input {
                ChannelQuestionInput::Select { options } => options.iter().any(|text| !safe(text)),
                ChannelQuestionInput::Input { placeholder } => {
                    placeholder.as_ref().is_some_and(|text| !safe(text))
                }
                ChannelQuestionInput::Form { .. } => true,
            }
        {
            return self.pi_question_unsupported(turn);
        }
        let questions = &mut self.driver.pi().questions;
        if questions.contains_key(request)
            || questions.values().any(|q| q.input.is_some() && !q.answered)
        {
            return self.pi_question_unsupported(turn);
        }
        questions.insert(
            request.into(),
            PendingQuestion {
                turn: turn.into(),
                tool,
                input: Some(input.clone()),
                answered: false,
            },
        );
        if self.stops.turns.contains(turn) {
            self.pi_cancel_questions();
            return;
        }
        self.output.push_back(ChannelEvent::QuestionRequested {
            turn_key: turn.into(),
            request_id: request.into(),
            question: question.into(),
            input,
        });
    }

    fn pi_question_unsupported(&mut self, turn: &str) {
        self.fault("pi_user_question_unsupported");
        self.output.push_back(ChannelEvent::QuestionUnsupported {
            turn_key: turn.into(),
        });
    }

    pub(super) fn pi_answer_question(
        &mut self,
        request: &str,
        answer: ChannelQuestionAnswer,
    ) -> Result<u64, ChannelError> {
        let pending = self
            .driver
            .pi()
            .questions
            .get(request)
            .ok_or(ChannelError::UnknownQuestion)?;
        if pending.answered {
            return Err(ChannelError::UnknownQuestion);
        }
        let turn = pending.turn.clone();
        let input = pending
            .input
            .as_ref()
            .ok_or(ChannelError::UnknownQuestion)?;
        let frame = match (input, answer) {
            (_, ChannelQuestionAnswer::Cancel) => {
                json!({"type":"extension_ui_response","id":request,"cancelled":true})
            }
            (ChannelQuestionInput::Select { options }, ChannelQuestionAnswer::Select(index)) => {
                json!({"type":"extension_ui_response","id":request,"value":options.get(index).ok_or(ChannelError::InvalidInput)?})
            }
            (ChannelQuestionInput::Input { .. }, ChannelQuestionAnswer::Text(text))
                if text.len() <= TEXT_MAX =>
            {
                json!({"type":"extension_ui_response","id":request,"value":text})
            }
            _ => return Err(ChannelError::InvalidInput),
        };
        if self.active_turn_key() != Some(turn.as_str()) {
            return Err(ChannelError::TurnNotActive);
        }
        let write = self.process.send_json(&frame)?.get();
        self.driver
            .pi()
            .questions
            .get_mut(request)
            .expect("validated question")
            .answered = true;
        self.writes.insert(write, Some(turn));
        Ok(write)
    }

    pub(super) fn pi_close_questions(&mut self, turn: &str, tool: Option<&str>) {
        let closed = self
            .driver
            .pi()
            .questions
            .iter_mut()
            .filter(|(_, question)| {
                question.turn == turn
                    && tool.is_none_or(|tool| tool == question.tool)
                    && question.input.is_some()
            })
            .map(|(id, question)| {
                question.input = None;
                id.clone()
            })
            .collect::<Vec<_>>();
        for request in closed {
            self.output.push_back(ChannelEvent::QuestionClosed {
                turn_key: turn.into(),
                request_id: request,
            });
        }
    }

    pub(super) fn pi_cancel_questions(&mut self) {
        // Failure emits QuestionStopFailed; the actor then owns bounded
        // closure, including when this is a late dialog after an earlier stop.
        let _ = self.pi_cancel_questions_using(|process, frame| {
            process
                .send_json(frame)
                .map(|id| id.get())
                .map_err(ChannelError::from)
        });
    }

    pub(super) fn pi_cancel_questions_using(
        &mut self,
        mut write: impl FnMut(
            &mut prismlab_runtime::process::ManagedProcess,
            &Value,
        ) -> Result<u64, ChannelError>,
    ) -> Result<(), ChannelError> {
        let Some(turn) = self.active_turn_key().map(str::to_owned) else {
            return Ok(());
        };
        let pending = self
            .driver
            .pi()
            .questions
            .iter()
            .filter(|(_, question)| {
                question.turn == turn && !question.answered && question.input.is_some()
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for request in pending {
            let frame = json!({"type":"extension_ui_response","id":request,"cancelled":true});
            match write(&mut self.process, &frame) {
                Ok(id) => {
                    self.writes.insert(id, None);
                    let state = self.driver.pi();
                    state.question_stop_writes.insert(id, turn.clone());
                    state
                        .questions
                        .get_mut(&request)
                        .expect("pending question")
                        .answered = true;
                }
                Err(error) => {
                    // Preserve the request. An abort alone cannot release
                    // this native tool, which ignores its AbortSignal.
                    self.fault("pi_stop_question_cancel_failed");
                    self.output
                        .push_back(ChannelEvent::QuestionStopFailed { turn_key: turn });
                    return Err(error);
                }
            }
        }
        self.pi_close_questions(&turn, None);
        Ok(())
    }
}

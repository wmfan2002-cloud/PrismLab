//! A complete Codex questionnaire is one native response and one Lab decision.
use super::*;
use crate::{
    ChannelQuestionAnswer, ChannelQuestionField, ChannelQuestionInput, ChannelQuestionOption,
};
use prismlab_runtime::codex::UserInputRequest;

pub(super) struct PendingQuestion {
    native: RequestId,
    turn: String,
    item: String,
    answered: bool,
}

impl SessionChannel {
    pub(in crate::channel) fn codex_answer_question(
        &mut self,
        request: &str,
        answer: ChannelQuestionAnswer,
    ) -> Result<u64, ChannelError> {
        let state = self.driver.codex();
        let pending = state
            .questions
            .get(request)
            .filter(|pending| !pending.answered)
            .ok_or(ChannelError::UnknownQuestion)?;
        let native = pending.native.clone();
        let turn = pending.turn.clone();
        let mut protocol = state.protocol.clone();
        if self.active_turn_key() != Some(turn.as_str()) {
            return Err(ChannelError::TurnNotActive);
        }
        let answers = match answer {
            ChannelQuestionAnswer::Form(answers) => Some(answers),
            ChannelQuestionAnswer::Cancel => None,
            _ => return Err(ChannelError::InvalidInput),
        };
        let frame = protocol
            .respond_user_input(&native, answers)
            .map_err(|_| ChannelError::InvalidInput)?
            .into_value();
        let write = self.process.send_json(&frame)?.get();
        let state = self.driver.codex();
        state.protocol = protocol;
        state
            .questions
            .get_mut(request)
            .expect("pending question")
            .answered = true;
        self.writes.insert(write, Some(turn));
        Ok(write)
    }

    pub(super) fn codex_resolve_question(&mut self, native: &RequestId) {
        // Resolution can race ahead of turn/start's response. A buffered
        // questionnaire that never became visible must not open afterward.
        self.driver.codex().pending.retain(|event| {
            !matches!(event,
            CodexEvent::UserInputRequested { request_id, .. } if request_id == native)
        });
        let request = self
            .driver
            .codex()
            .questions
            .iter()
            .find_map(|(id, pending)| (pending.native == *native).then(|| id.clone()));
        if let Some(request) = request {
            self.codex_close_question(&request);
        }
    }

    pub(in crate::channel) fn codex_close_questions(&mut self, turn: &str, item: Option<&str>) {
        let closed = self
            .driver
            .codex()
            .questions
            .iter()
            .filter(|(_, pending)| {
                pending.turn == turn && item.is_none_or(|item| pending.item == item)
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for request in closed {
            self.codex_close_question(&request);
        }
    }

    fn codex_close_question(&mut self, request: &str) {
        if let Some(pending) = self.driver.codex().questions.remove(request) {
            self.output.push_back(ChannelEvent::QuestionClosed {
                turn_key: pending.turn,
                request_id: request.into(),
            });
        }
    }

    pub(in crate::channel) fn codex_question_unsupported(&mut self, code: &'static str) {
        self.fault(code);
        if let Some(turn) = self.active_turn_key().map(str::to_owned) {
            self.output
                .push_back(ChannelEvent::QuestionUnsupported { turn_key: turn });
        }
    }

    pub(super) fn codex_question(
        &mut self,
        turn: &str,
        native: RequestId,
        input: UserInputRequest,
        params: &Value,
    ) {
        if self.active_turn_key() != Some(turn) {
            return self.codex_question_unsupported("codex_user_question_unowned");
        }
        if !input.is_blocking
            || input.auto_resolution_ms.is_some_and(|timeout| timeout != 0)
            || input.questions.iter().any(|question| question.is_secret)
        {
            return self.codex_question_unsupported("codex_user_question_unsupported");
        }
        let safe =
            |text: &str| super::super::turn_error::scrub_forms(text, &self.secret_forms) == text;
        if input.questions.iter().any(|question| {
            !safe(&question.id)
                || !safe(&question.header)
                || !safe(&question.question)
                || question.options.as_ref().is_some_and(|options| {
                    options
                        .iter()
                        .any(|option| !safe(&option.label) || !safe(&option.description))
                })
        }) {
            return self.codex_question_unsupported("codex_user_question_unsafe");
        }
        let Ok(serial) = self.request_id() else {
            return self.codex_question_unsupported("native_request_id_exhausted");
        };
        let request_id = format!("codex-question-{serial}");
        self.driver.codex().questions.insert(
            request_id.clone(),
            PendingQuestion {
                native,
                turn: turn.into(),
                item: params["itemId"].as_str().expect("validated item").into(),
                answered: false,
            },
        );
        if self.stops.turns.contains(turn) {
            if self
                .codex_answer_question(&request_id, ChannelQuestionAnswer::Cancel)
                .is_err()
            {
                self.codex_question_unsupported("codex_stopped_question_unresolved");
            }
            return;
        }
        let questions = input
            .questions
            .into_iter()
            .map(|field| ChannelQuestionField {
                id: field.id,
                header: field.header,
                question: field.question,
                allow_other: field.is_other,
                options: field.options.map(|options| {
                    options
                        .into_iter()
                        .map(|option| ChannelQuestionOption {
                            label: option.label,
                            description: option.description,
                        })
                        .collect()
                }),
            })
            .collect();
        self.output.push_back(ChannelEvent::QuestionRequested {
            turn_key: turn.into(),
            request_id,
            question: "请回答原生问卷中的问题。".into(),
            input: ChannelQuestionInput::Form { questions },
        });
    }
}

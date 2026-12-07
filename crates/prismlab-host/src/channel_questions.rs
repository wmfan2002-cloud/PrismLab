//! Validation shared by the persisted native answer entry point and drivers.
use crate::{ChannelError, ChannelQuestionAnswer, ChannelQuestionInput};
use serde::de::{self, MapAccess, Visitor};
use std::{collections::BTreeMap, fmt};

impl ChannelQuestionInput {
    /// Converts the existing textual answer entry point without changing Pi's
    /// select/input contract. Form text is an exact `question-id -> [answer]` map.
    pub fn answer(&self, text: &str) -> Result<ChannelQuestionAnswer, ChannelError> {
        if text.len() > 16 * 1024 {
            return Err(ChannelError::InvalidInput);
        }
        match self {
            Self::Select { options } => options
                .iter()
                .position(|option| option == text)
                .map(ChannelQuestionAnswer::Select)
                .ok_or(ChannelError::InvalidInput),
            Self::Input { .. } => Ok(ChannelQuestionAnswer::Text(text.into())),
            Self::Form { questions } => {
                let answers = serde_json::from_str::<FormAnswers>(text)
                    .map_err(|_| ChannelError::InvalidInput)?
                    .0;
                if answers.len() != questions.len() {
                    return Err(ChannelError::InvalidInput);
                }
                for question in questions {
                    let answer = answers
                        .get(&question.id)
                        .filter(|values| values.len() == 1)
                        .and_then(|values| values.first())
                        .ok_or(ChannelError::InvalidInput)?;
                    if answer.trim().is_empty()
                        || answer
                            .chars()
                            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
                        || question.options.as_ref().is_some_and(|options| {
                            !question.allow_other
                                && !options.iter().any(|option| option.label == *answer)
                        })
                    {
                        return Err(ChannelError::InvalidInput);
                    }
                }
                Ok(ChannelQuestionAnswer::Form(answers))
            }
        }
    }
}

struct FormAnswers(BTreeMap<String, Vec<String>>);

impl<'de> serde::Deserialize<'de> for FormAnswers {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AnswersVisitor;
        impl<'de> Visitor<'de> for AnswersVisitor {
            type Value = FormAnswers;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("unique question ids mapped to answer arrays")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut answers = BTreeMap::new();
                while let Some((id, values)) = map.next_entry::<String, Vec<String>>()? {
                    if answers.insert(id, values).is_some() {
                        return Err(de::Error::custom("duplicate question id"));
                    }
                }
                Ok(FormAnswers(answers))
            }
        }
        deserializer.deserialize_map(AnswersVisitor)
    }
}

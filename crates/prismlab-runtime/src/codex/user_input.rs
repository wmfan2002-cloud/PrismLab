//! Codex request_user_input data, not a permission or a new model turn.
use super::{BTreeMap, BTreeSet, CodexError, Value, fmt};

const TEXT_LIMIT: usize = 16 * 1024;
const LIST_LIMIT: usize = 32;

pub type UserInputAnswers = BTreeMap<String, Vec<String>>;

#[derive(Clone, PartialEq, Eq)]
pub struct UserInputOption {
    pub label: String,
    pub description: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct UserInputQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub is_other: bool,
    pub is_secret: bool,
    pub options: Option<Vec<UserInputOption>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct UserInputRequest {
    pub questions: Vec<UserInputQuestion>,
    pub is_blocking: bool,
    pub auto_resolution_ms: Option<u64>,
}

macro_rules! redacted_debug {
    ($($kind:ty),+) => {$(impl fmt::Debug for $kind {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(concat!(stringify!($kind), "(<redacted>)"))
        }
    })+};
}
redacted_debug!(UserInputOption, UserInputQuestion, UserInputRequest);

fn text(value: &Value, empty: bool) -> Result<String, CodexError> {
    value
        .as_str()
        .filter(|text| {
            (empty || !text.trim().is_empty())
                && text.len() <= TEXT_LIMIT
                && !text
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        })
        .map(str::to_owned)
        .ok_or(CodexError::InvalidInput)
}

fn flag(value: &Value, default: bool) -> Result<bool, CodexError> {
    if value.is_null() {
        Ok(default)
    } else {
        value.as_bool().ok_or(CodexError::MalformedMessage)
    }
}

fn list(value: &Value) -> Result<&Vec<Value>, CodexError> {
    value
        .as_array()
        .filter(|items| !items.is_empty() && items.len() <= LIST_LIMIT)
        .ok_or(CodexError::InvalidInput)
}

impl UserInputRequest {
    fn options(
        value: &Value,
        size: &mut usize,
    ) -> Result<Option<Vec<UserInputOption>>, CodexError> {
        if value.is_null() {
            return Ok(None);
        }
        let mut labels = BTreeSet::new();
        let mut options = Vec::new();
        for option in list(value)? {
            let label = text(&option["label"], false)?;
            let description = text(&option["description"], true)?;
            if !labels.insert(label.clone()) {
                return Err(CodexError::InvalidInput);
            }
            *size += label.len() + description.len();
            options.push(UserInputOption { label, description });
        }
        Ok(Some(options))
    }

    pub(super) fn validate_answers(&self, answers: &UserInputAnswers) -> Result<(), CodexError> {
        if answers.len() != self.questions.len() {
            return Err(CodexError::InvalidInput);
        }
        for question in &self.questions {
            let answer = answers
                .get(&question.id)
                .filter(|items| items.len() == 1)
                .and_then(|items| items.first())
                .ok_or(CodexError::InvalidInput)?;
            text(&Value::String(answer.clone()), false)?;
            if let Some(options) = &question.options
                && !question.is_other
                && !options.iter().any(|option| option.label == *answer)
            {
                return Err(CodexError::InvalidInput);
            }
        }
        if serde_json::to_vec(answers)
            .map_err(|_| CodexError::InvalidInput)?
            .len()
            > TEXT_LIMIT
        {
            return Err(CodexError::InvalidInput);
        }
        Ok(())
    }

    pub(super) fn parse(params: &Value) -> Result<Self, CodexError> {
        let mut identities = BTreeSet::new();
        let mut size = 0usize;
        let mut questions = Vec::new();
        for value in list(&params["questions"])? {
            let id = text(&value["id"], false)?;
            if id.len() > 256 || id.chars().any(char::is_control) || !identities.insert(id.clone())
            {
                return Err(CodexError::InvalidInput);
            }
            let header = text(&value["header"], true)?;
            let question = text(&value["question"], false)?;
            size += id.len() + header.len() + question.len();
            let options = Self::options(&value["options"], &mut size)?;
            questions.push(UserInputQuestion {
                id,
                header,
                question,
                options,
                is_other: flag(&value["isOther"], false)?,
                is_secret: flag(&value["isSecret"], false)?,
            });
        }
        if size > TEXT_LIMIT {
            return Err(CodexError::InvalidInput);
        }
        let auto_resolution_ms = if params["autoResolutionMs"].is_null() {
            None
        } else {
            Some(
                params["autoResolutionMs"]
                    .as_u64()
                    .ok_or(CodexError::MalformedMessage)?,
            )
        };
        Ok(Self {
            questions,
            auto_resolution_ms,
            is_blocking: flag(&params["isBlocking"], true)?,
        })
    }
}

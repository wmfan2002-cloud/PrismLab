//! Resolves a deliberately cleared override only. Raw configuration replies never enter transcript handling.
use super::*;

#[derive(Default)]
pub(super) struct ResetState {
    request: Option<(i64, bool)>,
    // Keep private-query identities after completion: duplicate responses must
    // never become raw unassociated transcript events.
    owned_requests: BTreeSet<i64>,
    model: Option<String>,
    pub(super) expected: Option<String>,
}

impl SessionChannel {
    pub(super) fn codex_reasoning_or_thread(&mut self) {
        if self
            .plan
            .codex_thread_options
            .get("_prismlabReasoningReset")
            == Some(&json!(true))
        {
            self.reasoning_read(false);
        } else {
            self.codex_start_owned_thread();
        }
    }

    fn reasoning_read(&mut self, models: bool) {
        let Ok(id) = self.request_id() else {
            self.fault("native_request_id_exhausted");
            return;
        };
        self.driver.codex().reasoning_reset.request = Some((id, models));
        self.driver
            .codex()
            .reasoning_reset
            .owned_requests
            .insert(id);
        self.write_control(if models {
            json!({"id":id,"method":"model/list","params":{"limit":100,"includeHidden":true}})
        } else {
            json!({"id":id,"method":"config/read","params":{"includeLayers":false,"cwd":self.plan.cwd.to_string_lossy()}})
        });
    }

    pub(super) fn codex_reasoning_response(&mut self, frame: &Value) -> bool {
        if frame.get("method").is_some() {
            return false;
        }
        let Some(received) = frame["id"].as_i64() else {
            return false;
        };
        if !self
            .driver
            .codex()
            .reasoning_reset
            .owned_requests
            .contains(&received)
        {
            return false;
        }
        let Some((id, models)) = self.driver.codex().reasoning_reset.request else {
            return true;
        };
        if received != id {
            return true;
        }
        self.driver.codex().reasoning_reset.request = None;
        if !frame["error"].is_null() {
            self.fault("native_reasoning_default_unresolved");
            return true;
        }
        let result = &frame["result"];
        let effort = if models {
            let name = self.driver.codex().reasoning_reset.model.clone();
            result["data"]
                .as_array()
                .and_then(|items| {
                    items.iter().find(|item| {
                        item["model"].as_str() == name.as_deref()
                            || item["id"].as_str() == name.as_deref()
                    })
                })
                .and_then(|item| super::super::native_identifier(&item["defaultReasoningEffort"]))
        } else {
            let config = &result["config"];
            let effort = super::super::native_identifier(&config["model_reasoning_effort"]);
            if effort.is_none() && config["model_reasoning_effort"].is_null() {
                let model = self
                    .plan
                    .codex_thread_options
                    .get("model")
                    .and_then(super::super::native_identifier)
                    // A resumed thread can keep a historical model that is
                    // different from today's native default.
                    .or_else(|| {
                        self.plan
                            .resume_native
                            .is_none()
                            .then(|| super::super::native_identifier(&config["model"]))
                            .flatten()
                    });
                if model.is_some() {
                    self.driver.codex().reasoning_reset.model = model;
                    self.reasoning_read(true);
                    return true;
                }
            }
            effort
        };
        let Some(effort) = effort.filter(|value| {
            prismlab_runtime::reasoning::valid_reasoning_effort("codex", Some(value))
        }) else {
            self.fault("native_reasoning_default_unresolved");
            return true;
        };
        self.driver.codex().reasoning_reset.expected = Some(effort.clone());
        self.driver.codex().baseline_effort = Some(effort.clone());
        self.driver.codex().turn_effort = Some(effort.clone());
        self.plan
            .codex_thread_options
            .insert("effort".into(), json!(effort));
        self.codex_start_owned_thread();
        true
    }

    fn codex_start_owned_thread(&mut self) {
        let Ok(id) = self.request_id() else {
            self.fault("native_request_id_exhausted");
            return;
        };
        let resume = self.plan.resume_native.clone();
        let cwd = self.plan.cwd.to_string_lossy().into_owned();
        let protocol = &mut self.driver.codex().protocol;
        let thread = if let Some(native) = resume {
            // Lab already owns its transcript. Fetch only native identity and
            // live status, rather than a growing replay in one bounded frame.
            protocol.resume_thread_without_turns(RequestId::Integer(id), native)
        } else {
            protocol.start_thread(RequestId::Integer(id), &cwd)
        };
        match thread {
            Ok(frame) => {
                let mut frame = frame.into_value();
                for (key, value) in &self.plan.codex_thread_options {
                    if key != "effort" && key != "_prismlabReasoningReset" {
                        frame["params"]
                            .as_object_mut()
                            .expect("codec params")
                            .insert(key.clone(), value.clone());
                    }
                }
                if let Some(effort) = self.plan.codex_thread_options.get("effort") {
                    if frame["params"]["config"].is_null() {
                        frame["params"]["config"] = json!({});
                    }
                    frame["params"]["config"]["model_reasoning_effort"] = effort.clone();
                }
                self.write_control(frame);
            }
            Err(_) => self.fault("native_thread_start_failed"),
        }
    }

    pub(super) fn codex_reasoning_confirmed(&mut self, result: &Value) -> bool {
        let expected = self.driver.codex().reasoning_reset.expected.as_deref();
        if expected.is_some() && result["reasoningEffort"].as_str() != expected {
            self.fault("native_reasoning_default_unconfirmed");
            return false;
        }
        // A reported incompatible explicit value is a failure, not a silent downgrade. Older handshakes may omit it.
        if let (Some(requested), Some(observed)) = (
            self.plan
                .codex_thread_options
                .get("effort")
                .and_then(Value::as_str),
            result["reasoningEffort"].as_str(),
        ) && requested != observed
        {
            self.fault("native_reasoning_effort_mismatch");
            return false;
        }
        true
    }
}

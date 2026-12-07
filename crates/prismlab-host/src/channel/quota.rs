//! Allowlisted passive quota reports. No account/rateLimits/read, credentials,
//! HTTP query or guessed window is used to fill missing native facts.

use crate::{
    NativeQuotaCredits, NativeQuotaOverageUpdate, NativeQuotaScale, NativeQuotaSource,
    NativeQuotaStatus, NativeQuotaUpdate, NativeQuotaUtilization, NativeQuotaWindowUpdate,
};
use serde_json::Value;

pub(super) fn codex(frame: &Value) -> Option<NativeQuotaUpdate> {
    let limits = frame.get("params")?.get("rateLimits")?.as_object()?;
    let limits = Value::Object(limits.clone());
    let mut update = empty(NativeQuotaSource::CodexRateLimits);
    update.bucket_id = text(&limits["limitId"]);
    update.limit_name = text(&limits["limitName"]);
    update.model_alias = text(&limits["normalModelSlug"]);
    update.plan_type = text(&limits["planType"]);
    update.spend_control_reached = limits["spendControlReached"].as_bool();
    update.reached_type = text(&limits["rateLimitReachedType"]);
    update.primary = codex_window(&limits["primary"]);
    update.secondary = codex_window(&limits["secondary"]);
    if limits["credits"].is_object() {
        update.credits = Some(NativeQuotaCredits {
            has_credits: limits["credits"]["hasCredits"].as_bool(),
            unlimited: limits["credits"]["unlimited"].as_bool(),
            balance: text(&limits["credits"]["balance"]),
        });
    }
    update.incomplete = [
        "limitId",
        "limitName",
        "normalModelSlug",
        "planType",
        "rateLimitReachedType",
    ]
    .into_iter()
    .any(|key| invalid(&limits, key, text(&limits[key]).is_some()))
        || invalid(
            &limits,
            "spendControlReached",
            limits["spendControlReached"].is_boolean(),
        )
        || invalid(&limits, "primary", limits["primary"].is_object())
        || invalid(&limits, "secondary", limits["secondary"].is_object())
        || invalid(&limits, "credits", limits["credits"].is_object())
        || [&limits["primary"], &limits["secondary"]]
            .into_iter()
            .any(|window| {
                window.is_object()
                    && (invalid(
                        window,
                        "usedPercent",
                        window["usedPercent"]
                            .as_u64()
                            .is_some_and(|value| value <= 100),
                    ) || invalid(
                        window,
                        "windowDurationMins",
                        super::safe_count(&window["windowDurationMins"]).is_some(),
                    ) || invalid(window, "resetsAt", seconds(&window["resetsAt"]).is_some()))
            });
    Some(update)
}

fn codex_window(value: &Value) -> Option<NativeQuotaWindowUpdate> {
    value.as_object()?;
    Some(NativeQuotaWindowUpdate {
        utilization: value["usedPercent"]
            .as_u64()
            .filter(|value| *value <= 100)
            .map(|value| NativeQuotaUtilization {
                value: value.to_string(),
                scale: NativeQuotaScale::Percent,
            }),
        duration_minutes: super::safe_count(&value["windowDurationMins"]),
        reset_at_ms: seconds(&value["resetsAt"]),
        status: None,
    })
}

pub(super) fn claude(frame: &Value) -> Option<NativeQuotaUpdate> {
    let info = frame.get("rate_limit_info")?.as_object()?;
    let info = Value::Object(info.clone());
    let mut update = empty(NativeQuotaSource::ClaudeRateLimitEvent);
    update.bucket_id = text(&info["rateLimitType"]);
    update.native_event_id = text(&frame["uuid"]);
    update.primary = Some(NativeQuotaWindowUpdate {
        utilization: numeric(&info["utilization"], Some(1.0)).map(|value| NativeQuotaUtilization {
            value,
            scale: NativeQuotaScale::Fraction,
        }),
        duration_minutes: None,
        reset_at_ms: seconds(&info["resetsAt"]),
        status: status(&info["status"]),
    });
    if info.get("overageStatus").is_some()
        || info.get("overageResetsAt").is_some()
        || info.get("overageDisabledReason").is_some()
        || info.get("isUsingOverage").is_some()
    {
        update.overage = Some(NativeQuotaOverageUpdate {
            window: NativeQuotaWindowUpdate {
                reset_at_ms: seconds(&info["overageResetsAt"]),
                status: status(&info["overageStatus"]),
                ..Default::default()
            },
            in_use: info["isUsingOverage"].as_bool(),
            disabled_reason: text(&info["overageDisabledReason"]),
        });
    }
    update.surpassed_threshold = numeric(&info["surpassedThreshold"], None);
    // A future status stays unknown, rather than being normalised to allowed.
    update.incomplete = status(&info["status"]).is_none()
        || invalid(
            &info,
            "utilization",
            numeric(&info["utilization"], Some(1.0)).is_some(),
        )
        || invalid(&info, "resetsAt", seconds(&info["resetsAt"]).is_some())
        || invalid(
            &info,
            "overageStatus",
            status(&info["overageStatus"]).is_some(),
        )
        || invalid(
            &info,
            "overageResetsAt",
            seconds(&info["overageResetsAt"]).is_some(),
        )
        || invalid(&info, "isUsingOverage", info["isUsingOverage"].is_boolean())
        || ["rateLimitType", "overageDisabledReason"]
            .into_iter()
            .any(|key| invalid(&info, key, text(&info[key]).is_some()));
    Some(update)
}

fn status(value: &Value) -> Option<NativeQuotaStatus> {
    match value.as_str()? {
        "allowed" => Some(NativeQuotaStatus::Allowed),
        "allowed_warning" => Some(NativeQuotaStatus::AllowedWarning),
        "rejected" => Some(NativeQuotaStatus::Rejected),
        _ => None,
    }
}

fn seconds(value: &Value) -> Option<u64> {
    if let Some(value) = value.as_u64() {
        return value
            .checked_mul(1000)
            .filter(|value| *value <= 8_640_000_000_000_000);
    }
    let milliseconds = value.as_f64()? * 1000.0;
    (milliseconds.is_finite() && milliseconds >= 0.0 && milliseconds <= 8_640_000_000_000_000.0)
        .then_some(milliseconds.ceil() as u64)
}

fn invalid(value: &Value, key: &str, valid: bool) -> bool {
    value.get(key).is_some_and(|value| !value.is_null()) && !valid
}

fn numeric(value: &Value, max: Option<f64>) -> Option<String> {
    let number = value.as_f64()?;
    (number.is_finite() && number >= 0.0 && max.is_none_or(|max| number <= max))
        .then(|| value.to_string())
}

fn text(value: &Value) -> Option<String> {
    super::native_identifier(value)
}

fn empty(source: NativeQuotaSource) -> NativeQuotaUpdate {
    NativeQuotaUpdate {
        source,
        bucket_id: None,
        limit_name: None,
        model_alias: None,
        plan_type: None,
        primary: None,
        secondary: None,
        credits: None,
        spend_control_reached: None,
        reached_type: None,
        overage: None,
        surpassed_threshold: None,
        native_event_id: None,
        incomplete: false,
    }
}

/// Remove exact launch secrets from every free native string before storage.
/// A redacted bucket identity must not be merged into another known bucket.
pub(super) fn scrub(update: &mut NativeQuotaUpdate, scrub: impl Fn(&mut String)) {
    let old_id = update.bucket_id.clone();
    for field in [
        &mut update.bucket_id,
        &mut update.limit_name,
        &mut update.model_alias,
        &mut update.plan_type,
        &mut update.reached_type,
        &mut update.native_event_id,
        &mut update.surpassed_threshold,
    ] {
        if let Some(value) = field {
            let before = value.clone();
            scrub(value);
            if *value != before {
                *field = None;
                update.incomplete = true;
            }
        }
    }
    for window in [&mut update.primary, &mut update.secondary]
        .into_iter()
        .flatten()
    {
        if let Some(value) = &mut window.utilization {
            let before = value.value.clone();
            scrub(&mut value.value);
            if value.value != before {
                window.utilization = None;
                update.incomplete = true;
            }
        }
    }
    if let Some(credits) = &mut update.credits
        && let Some(value) = &mut credits.balance
    {
        let before = value.clone();
        scrub(value);
        if *value != before {
            credits.balance = None;
            update.incomplete = true;
        }
    }
    if let Some(overage) = &mut update.overage
        && let Some(value) = &mut overage.disabled_reason
    {
        let before = value.clone();
        scrub(value);
        if *value != before {
            overage.disabled_reason = None;
            update.incomplete = true;
        }
    }
    if old_id.is_some() && old_id != update.bucket_id {
        *update = empty(update.source);
        update.incomplete = true;
    }
}

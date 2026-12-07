//! Upstream-reported turn usage. No estimate is substituted for a missing
//! counter, and no native payload or provider-specific fields are persisted.
//! A session-cumulative native cost becomes a turn cost here, against the
//! complete, non-regressed billing baseline of earlier turns in that Lab session.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CollaborationError as E, ConversationStore, activity_store::next_value, store};

/// Usage for one native turn. Estimates are explicitly separated from native
/// reports and never substituted for their missing cost.
/// `cost_usd` is always this turn's cost. When the native side reported only
/// a running total (Claude `total_cost_usd`), that total is kept in
/// `session_cost_usd` and `cost_usd` is its increase since the previous
/// complete billing baseline of the same Lab session (0 before the first).
/// A gap or counter regression leaves the turn cost unknown while preserving
/// the reported session total and the ledger's trusted lower bound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnUsage {
    pub source: UsageSource,
    #[serde(default)]
    pub scope: Option<UsageScope>,
    #[serde(default)]
    pub input_includes_cache: Option<bool>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub session_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metering: Option<crate::UsageMetering>,
    /// Where the turn's cost came from, as the channel labelled it. Absent
    /// in older records and unlabelled reports; see [`TurnUsage::cost_source`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_source: Option<CostSource>,
    /// A Lab-side estimate, never mixed into `cost_usd` or the reported total.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<crate::Usd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_ref: Option<crate::FrozenUsagePrice>,
}

/// `native`: the runtime reported the cost. `estimated`: a price-based
/// estimate, kept apart from reported cost. `unknown`: no trustworthy cost,
/// including a runtime that reports only tokens or prices a model at zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostSource {
    Native,
    Estimated,
    Unknown,
}

fn known_cost(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
}

/// Decodes a stored record. Records written before `session_cost_usd`
/// existed carry Claude's running total in `cost_usd` under `turn_total`
/// (the only turn-total cost source then); that value is relabelled as the
/// session total rather than shown as this turn's cost.
pub(crate) fn stored(text: &str) -> Result<TurnUsage, E> {
    let value: Value = store::decode(text)?;
    let mut usage: TurnUsage =
        serde_json::from_value(value.clone()).map_err(|_| E::CorruptStore)?;
    if value.get("session_cost_usd").is_none() && usage.scope == Some(UsageScope::TurnTotal) {
        usage.session_cost_usd = usage.cost_usd.take();
    }
    usage.cost_source = Some(usage.cost_source());
    Ok(usage)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    Upstream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageScope {
    TurnTotal,
    LastRequest,
    LastMessage,
}

impl TurnUsage {
    /// A numeric report is receipt evidence even if only a cache bucket is
    /// present. Labels alone do not prove that the native accepted input.
    pub(crate) fn has_reported_usage(&self) -> bool {
        self.input_tokens.is_some()
            || self.output_tokens.is_some()
            || self.cost_usd.is_some()
            || self.session_cost_usd.is_some()
            || self.estimated_cost_usd.is_some()
            || self.metering.as_ref().is_some_and(|meter| {
                meter.cache_read_tokens.is_some()
                    || meter.cache_write_tokens.is_some()
                    || meter.cost_usd.is_some()
                    || meter.session_cost_usd.is_some()
                    || meter.token_lower_bound.is_some()
                    || meter.cost_lower_bound.is_some()
            })
    }

    /// The stored label, else `native` when a reported cost exists (older
    /// records and unlabelled channels), else `unknown`.
    pub fn cost_source(&self) -> CostSource {
        self.cost_source.unwrap_or(
            if self.cost_usd.is_some()
                || self.session_cost_usd.is_some()
                || self.metering.as_ref().is_some_and(|m| {
                    m.cost_usd.is_some()
                        || m.session_cost_usd.is_some()
                        || m.cost_lower_bound.is_some()
                })
            {
                CostSource::Native
            } else {
                CostSource::Unknown
            },
        )
    }

    fn from_native(value: &Value) -> Option<Self> {
        // Claude's established TurnEnded shape wraps its native usage in
        // `tokens`; Pi reports `input`/`output`. Codex is normalized by host.
        let tokens = value.get("tokens").unwrap_or(value);
        // An unrecognized label is not trusted as a reported cost.
        let cost_source = match value.get("cost_source") {
            None | Some(Value::Null) => None,
            Some(label) => Some(
                serde_json::from_value::<CostSource>(label.clone()).unwrap_or(CostSource::Unknown),
            ),
        };
        let reported = cost_source.is_none_or(|source| source == CostSource::Native);
        let mut result = Self {
            source: UsageSource::Upstream,
            scope: match value["scope"].as_str() {
                Some("turn_total") => Some(UsageScope::TurnTotal),
                Some("last_request") => Some(UsageScope::LastRequest),
                Some("last_message") => Some(UsageScope::LastMessage),
                _ => None,
            },
            input_includes_cache: value["input_includes_cache"].as_bool(),
            input_tokens: tokens
                .get("input_tokens")
                .or_else(|| tokens.get("input"))
                .and_then(Value::as_u64),
            output_tokens: tokens
                .get("output_tokens")
                .or_else(|| tokens.get("output"))
                .and_then(Value::as_u64),
            cost_usd: known_cost(&value["cost_usd"]),
            session_cost_usd: known_cost(&value["session_cost_usd"]),
            metering: crate::UsageMetering::native(value),
            cost_source,
            estimated_cost_usd: None,
            price_ref: None,
        };
        if !reported {
            // A cost not reported by the runtime never enters the ledger.
            result.cost_usd = None;
            result.session_cost_usd = None;
            if let Some(meter) = result.metering.as_mut() {
                meter.cost_usd = None;
                meter.session_cost_usd = None;
                meter.cost_lower_bound = None;
                if *meter == crate::UsageMetering::default() {
                    result.metering = None;
                }
            }
            if cost_source == Some(CostSource::Estimated) {
                result.estimated_cost_usd = crate::Usd::native(&value["cost_usd"]);
            }
        }
        (result.input_tokens.is_some()
            || result.output_tokens.is_some()
            || result.estimated_cost_usd.is_some()
            || result.cost_usd.is_some()
            || result.session_cost_usd.is_some()
            || result.cost_source.is_some()
            || result.metering.is_some())
        .then_some(result)
    }
}

impl ConversationStore {
    /// Returns only the recognized upstream fields. Missing usage is `None`;
    /// a missing field within a report serializes to JSON `null`.
    pub fn turn_usage(&self, turn: &str) -> Result<Option<TurnUsage>, E> {
        crate::valid_id(turn)?;
        self.turn(turn)?;
        self.connection
            .query_row(
                "SELECT record FROM turn_usage WHERE turn=?1",
                [turn],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|text| {
                let mut usage = stored(&text)?;
                // A late earlier report can change this display delta without
                // changing either native session snapshot or the billed total.
                resolve_turn_cost(&self.connection, turn, &mut usage)?;
                Ok(usage)
            })
            .transpose()
    }

    /// Partial reports merge only within the same explicit upstream scope.
    /// A new input count with unknown cache semantics stays unknown rather
    /// than borrowing the previous report's label. Late reports update billing
    /// without reopening the turn or changing its work result.
    #[cfg(test)]
    pub(crate) fn save_turn_usage(&mut self, turn: &str, value: &Value) -> Result<bool, E> {
        self.save_turn_usage_with_model(turn, value, None)
    }

    pub(crate) fn save_turn_usage_with_model(
        &mut self,
        turn: &str,
        value: &Value,
        reported_model: Option<&str>,
    ) -> Result<bool, E> {
        let Some(mut usage) = TurnUsage::from_native(value) else {
            return Ok(false);
        };
        let snapshot = value["usage_snapshot"] == true;
        let own_cost = usage.cost_usd.is_some()
            || usage.session_cost_usd.is_some()
            || usage.estimated_cost_usd.is_some();
        let new_cumulative = usage
            .metering
            .as_ref()
            .is_some_and(|m| m.session_cost_usd.is_some());
        let new_direct = usage.scope == Some(UsageScope::TurnTotal)
            && usage
                .metering
                .as_ref()
                .is_some_and(|m| m.cost_usd.is_some());
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let order: u64 = transaction
            .query_row(
                "SELECT ord FROM turns WHERE id=?1",
                [turn],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(E::NotFound)?;
        let previous = transaction
            .query_row(
                "SELECT record FROM turn_usage WHERE turn=?1",
                [turn],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|text| stored(&text))
            .transpose()?;
        if let Some(previous) = &previous {
            if let Some(before) = &previous.metering {
                let current = usage.metering.get_or_insert_with(Default::default);
                if usage.scope == Some(UsageScope::TurnTotal) && usage.scope == previous.scope {
                    current.token_counter_regressed |= usage
                        .input_tokens
                        .zip(previous.input_tokens)
                        .is_some_and(|(now, before)| now < before)
                        || usage
                            .output_tokens
                            .zip(previous.output_tokens)
                            .is_some_and(|(now, before)| now < before)
                        || current
                            .cache_read_tokens
                            .zip(before.cache_read_tokens)
                            .is_some_and(|(now, before)| now < before)
                        || current
                            .cache_write_tokens
                            .zip(before.cache_write_tokens)
                            .is_some_and(|(now, before)| now < before);
                }
                current.merge_persistent(before, order);
                if current.token_lower_bound.is_none() {
                    current.token_lower_bound = before.measure_tokens(
                        previous.scope,
                        previous.input_tokens,
                        previous.output_tokens,
                        previous.input_includes_cache,
                    );
                }
                if current.cost_lower_bound.is_none()
                    && previous.scope == Some(UsageScope::TurnTotal)
                    && !before.cost_counter_regressed
                {
                    current.cost_lower_bound = before.cost_usd;
                }
            }
            if !snapshot && usage.scope.is_some() && usage.scope == previous.scope {
                let input_changed = usage.input_tokens.is_some()
                    && (usage.input_tokens != previous.input_tokens
                        || usage.input_includes_cache != previous.input_includes_cache);
                if let Some(before) = &previous.metering {
                    let current = usage.metering.get_or_insert_with(Default::default);
                    if !new_cumulative && !new_direct {
                        current.cost_incomplete |= before.cost_incomplete;
                    }
                    current.merge_window(before, input_changed);
                }
                if usage.input_tokens.is_none() {
                    if usage.input_includes_cache.is_none() {
                        usage.input_tokens = previous.input_tokens;
                        usage.input_includes_cache = previous.input_includes_cache;
                    } else if usage.input_includes_cache == previous.input_includes_cache {
                        usage.input_tokens = previous.input_tokens;
                    }
                }
                usage.output_tokens = usage.output_tokens.or(previous.output_tokens);
                usage.cost_usd = usage.cost_usd.or(previous.cost_usd);
                usage.session_cost_usd = usage.session_cost_usd.or(previous.session_cost_usd);
                // The latest explicit label wins; an unlabelled report keeps
                // the earlier label only when it brought no cost of its own.
                if usage.cost_source.is_none() && !own_cost {
                    usage.cost_source = previous.cost_source;
                }
                if usage.cost_source == previous.cost_source {
                    usage.estimated_cost_usd =
                        usage.estimated_cost_usd.or(previous.estimated_cost_usd);
                }
            }
        }
        usage.cost_source = Some(usage.cost_source());
        if usage.cost_source != Some(CostSource::Native) {
            // A corrected price/source invalidates prior cost fields, including
            // persistent lower bounds. Token counters remain independently valid.
            usage.cost_usd = None;
            usage.session_cost_usd = None;
            if let Some(meter) = usage.metering.as_mut() {
                meter.cost_usd = None;
                meter.session_cost_usd = None;
                meter.cost_lower_bound = None;
                meter.cumulative_covered_order = None;
                meter.cost_counter_regressed = false;
                meter.cumulative_regressed = false;
            }
        }
        if usage.cost_source != Some(CostSource::Estimated) {
            usage.estimated_cost_usd = None;
        }
        if let Some(meter) = usage.metering.as_mut() {
            let measured = meter.measure_tokens(
                usage.scope,
                usage.input_tokens,
                usage.output_tokens,
                usage.input_includes_cache,
            );
            meter.keep_token_bound(measured);
            meter.keep_cost_bound(usage.scope);
            if !new_cumulative
                && new_direct
                && meter.session_cost_usd.is_some()
                && !meter.cumulative_regressed
            {
                // A direct-only packet can advance beyond a retained session
                // snapshot. The older snapshot is a lower bound, not a newly
                // observed counter reset or coverage of this later update.
                meter.cumulative_covered_order = Some(order.saturating_sub(1));
            }
            if let Some(total) = meter.session_cost_usd
                && new_cumulative
                && !meter.cumulative_regressed
            {
                let baseline = crate::budget::prior_cumulative(&transaction, turn)?;
                let floor = baseline
                    .lower_bound
                    .0
                    .checked_add(meter.cost_lower_bound.unwrap_or_default().0)
                    .ok_or(E::CorruptStore)?;
                if baseline.regressed || total.0 < floor {
                    let prior_snapshot = previous
                        .as_ref()
                        .and_then(|u| u.metering.as_ref())
                        .and_then(|m| {
                            m.session_cost_usd.map(|amount| {
                                (
                                    m.cumulative_covered_order
                                        .unwrap_or_else(|| order.saturating_sub(1)),
                                    amount,
                                )
                            })
                        })
                        .or(baseline.snapshot);
                    meter.cumulative_regressed = true;
                    meter.session_cost_usd = prior_snapshot.map(|(_, amount)| amount);
                    meter.cumulative_covered_order = prior_snapshot.map(|(order, _)| order);
                }
            }
            if new_cumulative && meter.cost_incomplete && !meter.cumulative_regressed {
                // A live cumulative snapshot covers prior turns, but this
                // turn can still incur charges before its final response.
                meter.cumulative_covered_order = Some(order.saturating_sub(1));
            }
        }
        resolve_turn_cost(&transaction, turn, &mut usage)?;
        crate::pricing::apply_price(&transaction, turn, &mut usage, reported_model)?;
        if previous.as_ref() == Some(&usage) {
            // apply_price can record an identity conflict even when the raw
            // native counters did not change. Do not roll that evidence back.
            crate::pricing::reconcile(&transaction)?;
            transaction.commit()?;
            return Ok(false);
        }
        transaction.execute(
            "INSERT INTO turn_usage(turn,record) VALUES(?1,?2) ON CONFLICT(turn) DO UPDATE SET record=excluded.record",
            params![turn, store::encode(&usage)?],
        )?;
        let rev = next_value(&transaction, "rev")?;
        transaction.execute("UPDATE turns SET rev=?1 WHERE id=?2", params![rev, turn])?;
        if usage.has_reported_usage() {
            crate::pricing::revive_received(&transaction, turn)?;
        }
        refresh_later_costs(&transaction, turn)?;
        // Direct bills and price-backed estimates may also arrive after the
        // terminal transition; settle their revived reserve in this transaction.
        crate::pricing::reconcile(&transaction)?;
        transaction.commit()?;
        Ok(true)
    }
}

/// Incremental feeds must re-read dependent display deltas after a historical
/// bill changes, even if the later reservations were already settled.
fn refresh_later_costs(connection: &rusqlite::Connection, turn: &str) -> Result<(), E> {
    let mut query = connection.prepare(
        "SELECT t.id FROM turns t JOIN turn_usage u ON u.turn=t.id \
         WHERE t.session=(SELECT session FROM turns WHERE id=?1) \
         AND t.ord>(SELECT ord FROM turns WHERE id=?1) \
         AND json_extract(u.record,'$.scope')='turn_total' \
         AND coalesce(json_extract(u.record,'$.cost_source'),'native')='native' \
         AND json_extract(u.record,'$.session_cost_usd') IS NOT NULL \
         AND json_extract(u.record,'$.metering.cost_usd') IS NULL ORDER BY t.ord",
    )?;
    let affected = query
        .query_map([turn], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for id in affected {
        let rev = next_value(connection, "rev")?;
        connection.execute("UPDATE turns SET rev=?1 WHERE id=?2", params![rev, id])?;
    }
    Ok(())
}

/// Display the same trusted delta as the ledger. Missing earlier bills cannot
/// be assigned to this turn, and a reset does not invent a new billing epoch.
fn resolve_turn_cost(
    connection: &rusqlite::Connection,
    turn: &str,
    usage: &mut TurnUsage,
) -> Result<(), E> {
    if usage.cost_source() != CostSource::Native || usage.scope != Some(UsageScope::TurnTotal) {
        return Ok(());
    }
    let meter = usage.metering.as_ref();
    if meter.is_some_and(|meter| meter.cost_counter_regressed || meter.cost_incomplete) {
        usage.cost_usd = None;
        return Ok(());
    }
    if let Some(direct) = meter.and_then(|meter| meter.cost_usd) {
        usage.cost_usd = direct.to_string().parse().ok();
        return Ok(());
    }
    let Some(total) = usage.session_cost_usd else {
        return Ok(());
    };
    usage.cost_usd = None;
    if meter.is_some_and(|meter| {
        meter.cumulative_regressed || meter.cumulative_covered_order.is_some()
    }) {
        return Ok(());
    }
    let baseline = crate::budget::prior_cumulative(connection, turn)?;
    if baseline.regressed || !baseline.complete {
        return Ok(());
    }
    usage.cost_usd = crate::Usd::native(&serde_json::json!(total))
        .and_then(|total| total.0.checked_sub(baseline.lower_bound.0))
        .and_then(|delta| crate::Usd(delta).to_string().parse().ok());
    Ok(())
}

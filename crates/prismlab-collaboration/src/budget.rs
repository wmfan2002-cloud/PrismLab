//! Optional admission guards over durable upstream reports. A guard is not a
//! provider-side spending cap: admitted turns can still be in flight.

use std::{collections::BTreeMap, fmt};

use rusqlite::Connection;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::{ChatTurn, CollaborationError as E, ConversationStore, TurnState, UsageScope, store};

const NANO_USD: u128 = 1_000_000_000;

/// USD in integer nanodollars. The wire form is an ordinary decimal string.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Usd(pub(crate) u128);

impl Usd {
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > 40
            || text.is_empty()
            || !text.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        {
            return None;
        }
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        if whole.is_empty() || fraction.len() > 9 || (text.contains('.') && fraction.is_empty()) {
            return None;
        }
        let fraction_digits = u32::try_from(fraction.len()).ok()?;
        let whole: u128 = whole.parse().ok()?;
        let fraction = if fraction.is_empty() {
            0
        } else {
            fraction.parse::<u128>().ok()?
        };
        Some(Self(whole.checked_mul(NANO_USD)?.checked_add(
            fraction.checked_mul(10_u128.pow(9 - fraction_digits))?,
        )?))
    }

    /// The source is a JSON number, not a display float. Reports round to
    /// the nearest nanodollar (ties upwards) before addition/comparison.
    pub(crate) fn native(value: &Value) -> Option<Self> {
        let Value::Number(number) = value else {
            return None;
        };
        let text = number.to_string();
        if let Some(unsigned) = text.strip_prefix('-') {
            return unsigned
                .bytes()
                .all(|c| c == b'0' || c == b'.')
                .then_some(Self(0));
        }
        let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((&text, "0"));
        let exponent: i32 = exponent.parse().ok()?;
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits: u128 = format!("{whole}{fraction}").parse().ok()?;
        let scale = 9_i32
            .checked_add(exponent)?
            .checked_sub(i32::try_from(fraction.len()).ok()?)?;
        if scale >= 0 {
            Some(Self(digits.checked_mul(
                10_u128.checked_pow(u32::try_from(scale).ok()?)?,
            )?))
        } else {
            let Some(divisor) = 10_u128.checked_pow(scale.unsigned_abs()) else {
                return Some(Self(0));
            };
            Some(Self(
                digits / divisor + u128::from(digits % divisor >= divisor / 2),
            ))
        }
    }

    fn add(&mut self, other: Self) -> Result<(), E> {
        self.0 = self.0.checked_add(other.0).ok_or(E::CorruptStore)?;
        Ok(())
    }
}

impl fmt::Display for Usd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fraction = self.0 % NANO_USD;
        if fraction == 0 {
            write!(f, "{}", self.0 / NANO_USD)
        } else {
            write!(
                f,
                "{}.{}",
                self.0 / NANO_USD,
                format!("{fraction:09}").trim_end_matches('0')
            )
        }
    }
}
impl Serialize for Usd {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}
impl<'de> Deserialize<'de> for Usd {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| {
            serde::de::Error::custom("expected USD decimal with at most 9 fractional digits")
        })
    }
}

mod optional_tokens {
    use super::*;
    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        value.map(|n| n.to_string()).serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|text| {
                if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(serde::de::Error::custom("expected integer token count"));
                }
                text.parse().map_err(serde::de::Error::custom)
            })
            .transpose()
    }
}

fn serialize_count<S: Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}
fn deserialize_count<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u128, D::Error> {
    let text = String::deserialize(deserializer)?;
    if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
        return Err(serde::de::Error::custom("expected decimal counter"));
    }
    text.parse().map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedBudgetLimits {
    #[serde(default, with = "optional_tokens")]
    pub tokens: Option<u64>,
    #[serde(default)]
    pub cost_usd: Option<Usd>,
    /// The user explicitly accepts turns without a reported cost under a cost
    /// limit. They stay counted and shown; known cost still meets the limit.
    #[serde(default)]
    pub allow_unpriced: bool,
    /// User-confirmed, provenance-backed estimates can count toward the cost
    /// limit. Native cost remains separately reported.
    #[serde(default)]
    pub count_estimates: bool,
}
impl ReportedBudgetLimits {
    pub fn validate(&self) -> Result<(), E> {
        if self.tokens == Some(0) || self.cost_usd == Some(Usd(0)) {
            Err(E::InvalidInput)
        } else {
            Ok(())
        }
    }
    pub fn enabled(&self) -> bool {
        self.tokens.is_some() || self.cost_usd.is_some()
    }
}

/// Missing members retain their current value. Only an explicit null removes
/// a metric, so an old or partial authorization cannot silently weaken it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedBudgetUpdate {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "token_update"
    )]
    pub tokens: Option<Option<u64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "cost_update"
    )]
    pub cost_usd: Option<Option<Usd>>,
    /// Missing or null keeps the current choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_unpriced: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_estimates: Option<bool>,
}

mod token_update {
    use super::*;
    pub fn serialize<S: Serializer>(
        value: &Option<Option<u64>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        optional_tokens::serialize(&value.flatten(), serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<u64>>, D::Error> {
        optional_tokens::deserialize(deserializer).map(Some)
    }
}
fn cost_update<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<Usd>>, D::Error> {
    Option::<Usd>::deserialize(deserializer).map(Some)
}

impl From<ReportedBudgetLimits> for ReportedBudgetUpdate {
    fn from(limits: ReportedBudgetLimits) -> Self {
        Self {
            tokens: Some(limits.tokens),
            cost_usd: Some(limits.cost_usd),
            allow_unpriced: Some(limits.allow_unpriced),
            count_estimates: Some(limits.count_estimates),
        }
    }
}
impl ReportedBudgetUpdate {
    pub fn validate(&self) -> Result<(), E> {
        ReportedBudgetLimits {
            tokens: self.tokens.flatten(),
            cost_usd: self.cost_usd.flatten(),
            allow_unpriced: false,
            count_estimates: false,
        }
        .validate()
    }
    pub(crate) fn apply(&self, limits: &mut ReportedBudgetLimits) {
        if let Some(tokens) = self.tokens {
            limits.tokens = tokens;
        }
        if let Some(cost) = self.cost_usd {
            limits.cost_usd = cost;
        }
        if let Some(allow) = self.allow_unpriced {
            limits.allow_unpriced = allow;
        }
        if let Some(count) = self.count_estimates {
            limits.count_estimates = count;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenCoverage {
    NativeTurn,
    MainLoop,
    AssistantMessages,
    LastRequest,
    LastMessage,
    Unknown,
}
impl TokenCoverage {
    fn additive(self) -> bool {
        matches!(
            self,
            Self::NativeTurn | Self::MainLoop | Self::AssistantMessages
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenBound {
    #[serde(
        serialize_with = "serialize_count",
        deserialize_with = "deserialize_count"
    )]
    pub tokens: u128,
    pub coverage: TokenCoverage,
}

/// The recognized accounting fields kept alongside the existing display
/// projection. An absent field is unknown, including for old records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMetering {
    pub token_coverage: Option<TokenCoverage>,
    /// Counters so far, before the adapter has observed a final turn report.
    #[serde(default)]
    pub token_incomplete: bool,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub cost_usd: Option<Usd>,
    pub session_cost_usd: Option<Usd>,
    /// A cumulative turn report includes known charges but omitted at least
    /// one native call's cost. Its lower bound is not a complete turn bill.
    #[serde(default)]
    pub cost_incomplete: bool,
    #[serde(default)]
    pub token_counter_regressed: bool,
    #[serde(default)]
    pub cumulative_regressed: bool,
    #[serde(default)]
    pub cost_counter_regressed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_lower_bound: Option<TokenBound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_lower_bound: Option<Usd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cumulative_covered_order: Option<u64>,
}
impl UsageMetering {
    pub(crate) fn native(value: &Value) -> Option<Self> {
        let tokens = value.get("tokens").unwrap_or(value);
        let token_coverage = value
            .get("token_coverage")
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        let result = Self {
            token_coverage,
            token_incomplete: value["token_incomplete"] == true,
            cache_read_tokens: tokens
                .get("cache_read_input_tokens")
                .or_else(|| tokens.get("cacheRead"))
                .and_then(Value::as_u64),
            cache_write_tokens: tokens
                .get("cache_creation_input_tokens")
                .or_else(|| tokens.get("cacheWrite"))
                .and_then(Value::as_u64),
            cost_usd: Usd::native(&value["cost_usd"]),
            session_cost_usd: Usd::native(&value["session_cost_usd"]),
            cost_incomplete: value["cost_incomplete"] == true,
            token_counter_regressed: value["token_counter_regressed"] == true,
            cumulative_regressed: false,
            cost_counter_regressed: false,
            token_lower_bound: None,
            cost_lower_bound: (value["cost_incomplete"] == true)
                .then(|| Usd::native(&value["cost_lower_bound_usd"]))
                .flatten(),
            cumulative_covered_order: None,
        };
        (result != Self::default()).then_some(result)
    }

    pub(crate) fn merge_persistent(&mut self, previous: &Self, order: u64) {
        self.token_counter_regressed |= previous.token_counter_regressed;
        if self.session_cost_usd.is_none() {
            self.cumulative_covered_order = previous.cumulative_covered_order;
        }
        let lowered = self
            .session_cost_usd
            .zip(previous.session_cost_usd)
            .is_some_and(|(now, before)| now < before);
        if previous.cumulative_regressed || lowered {
            self.cumulative_regressed = true;
            self.session_cost_usd = previous.session_cost_usd;
            self.cumulative_covered_order = previous.session_cost_usd.map(|_| {
                previous
                    .cumulative_covered_order
                    .unwrap_or_else(|| order.saturating_sub(1))
            });
        }
        self.session_cost_usd = self.session_cost_usd.or(previous.session_cost_usd);
        self.token_lower_bound = previous.token_lower_bound;
        self.cost_counter_regressed |= previous.cost_counter_regressed;
        self.cost_lower_bound = self.cost_lower_bound.max(previous.cost_lower_bound);
    }

    pub(crate) fn merge_window(&mut self, previous: &Self, input_changed: bool) {
        if !input_changed {
            self.token_coverage = self.token_coverage.or(previous.token_coverage);
            self.cache_read_tokens = self.cache_read_tokens.or(previous.cache_read_tokens);
            self.cache_write_tokens = self.cache_write_tokens.or(previous.cache_write_tokens);
        }
        if !self.cost_incomplete {
            self.cost_usd = self.cost_usd.or(previous.cost_usd);
        }
    }

    pub(crate) fn measure_tokens(
        &self,
        scope: Option<UsageScope>,
        input: Option<u64>,
        output: Option<u64>,
        includes_cache: Option<bool>,
    ) -> Option<TokenBound> {
        let coverage = self.token_coverage?;
        if scope != Some(UsageScope::TurnTotal)
            || !coverage.additive()
            || self.token_counter_regressed
        {
            return None;
        }
        let mut tokens = u128::from(input?) + u128::from(output?);
        if !includes_cache? {
            tokens += u128::from(self.cache_read_tokens?) + u128::from(self.cache_write_tokens?);
        }
        Some(TokenBound { tokens, coverage })
    }

    pub(crate) fn keep_token_bound(&mut self, measured: Option<TokenBound>) {
        if let Some(measured) = measured {
            if self
                .token_lower_bound
                .is_some_and(|before| measured.tokens < before.tokens)
            {
                self.token_counter_regressed = true;
            } else {
                self.token_lower_bound = Some(measured);
            }
        }
    }

    pub(crate) fn keep_cost_bound(&mut self, scope: Option<UsageScope>) {
        if scope != Some(UsageScope::TurnTotal) || self.cost_counter_regressed {
            return;
        }
        if let Some(cost) = self.cost_usd {
            if self.cost_lower_bound.is_some_and(|before| cost < before) {
                self.cost_counter_regressed = true;
            } else {
                self.cost_lower_bound = Some(cost);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetBlocker {
    TokensReached,
    CostReached,
    TokenUsageUnknown,
    CostUsageUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoverageCount {
    pub scope: TokenCoverage,
    pub turns: u64,
}

/// Incomplete native cost, grouped by immutable launch observations. A missing
/// runtime means the old turn has no observation, not the current instance's
/// runtime. `estimated_turns` and `unknown_turns` partition this source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnpricedSource {
    pub runtime: Option<crate::AgentRuntime>,
    pub turn_ids: Vec<String>,
    pub estimated_turns: u64,
    pub unknown_turns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportedBudgetStatus {
    pub limits: ReportedBudgetLimits,
    #[serde(serialize_with = "serialize_count")]
    pub reported_tokens: u128,
    pub reported_cost_usd: Usd,
    pub native_cost_turns: u64,
    pub estimated_cost_usd: Usd,
    /// A subset of `unknown_cost_turns`, never part of reported native cost.
    pub estimated_cost_turns: u64,
    /// Native lower bounds plus the non-overlapping accepted estimate amount.
    pub counted_cost_usd: Usd,
    pub counted_estimated_cost_usd: Usd,
    /// Uncovered remainder of held admission reserves, not another cost report.
    pub reserved_cost_usd: Usd,
    pub held_reservations: u64,
    pub settled_reservations: u64,
    pub released_reservations: u64,
    pub in_flight_turns: u64,
    pub unknown_token_turns: u64,
    pub unknown_cost_turns: u64,
    pub unrecorded_turns: u64,
    pub token_coverage: Vec<CoverageCount>,
    pub unpriced_sources: Vec<UnpricedSource>,
    pub blockers: Vec<BudgetBlocker>,
}
impl ReportedBudgetStatus {
    pub fn blocked(&self) -> bool {
        !self.blockers.is_empty()
    }
    pub(crate) fn check(&self) -> Result<(), E> {
        if self.blockers.iter().any(|b| {
            matches!(
                b,
                BudgetBlocker::TokenUsageUnknown | BudgetBlocker::CostUsageUnknown
            )
        }) {
            Err(E::BudgetUsageUnknown)
        } else if self.blocked() {
            Err(E::ReportedBudgetExhausted)
        } else {
            Ok(())
        }
    }
}

struct CostTurn {
    id: String,
    runtime: Option<crate::AgentRuntime>,
    order: u64,
    settled: bool,
    direct: Option<Usd>,
    direct_complete: bool,
    direct_regressed: bool,
    cumulative: Option<Usd>,
    cumulative_regressed: bool,
    covered_order: Option<u64>,
    estimate: Option<Usd>,
    countable_estimate: Option<Usd>,
    terminal: bool,
    received: bool,
    native_contribution: Usd,
    reservation: Option<crate::CostReservation>,
}

pub(crate) struct CumulativeBaseline {
    pub(crate) snapshot: Option<(u64, Usd)>,
    pub(crate) lower_bound: Usd,
    pub(crate) regressed: bool,
    /// Every earlier turn is covered by a snapshot or a complete direct bill.
    pub(crate) complete: bool,
}
impl Default for CumulativeBaseline {
    fn default() -> Self {
        Self {
            snapshot: None,
            lower_bound: Usd::default(),
            regressed: false,
            complete: true,
        }
    }
}
impl CumulativeBaseline {
    fn observe(
        &mut self,
        order: u64,
        direct: Option<Usd>,
        direct_complete: bool,
        total: Option<Usd>,
        regressed: bool,
        covered_order: Option<u64>,
    ) -> Result<(), E> {
        if let Some(direct) = direct {
            self.lower_bound.add(direct)?;
        }
        if !self.regressed && (regressed || covered_order.is_some()) {
            // This is a saved, previously trusted snapshot, not the rejected
            // native value. It may include a partial amount of this turn;
            // max, rather than addition, keeps direct lower bounds disjoint.
            if let Some(total) = total {
                self.lower_bound = self.lower_bound.max(total);
                if self.snapshot.is_none_or(|(_, before)| total >= before) {
                    self.snapshot = Some((
                        covered_order.unwrap_or_else(|| order.saturating_sub(1)),
                        total,
                    ));
                }
            }
            self.regressed = regressed;
        } else if !self.regressed
            && let Some(total) = total
        {
            if total < self.lower_bound {
                self.regressed = true;
            } else {
                self.lower_bound = total;
                self.snapshot = Some((order, total));
            }
        }
        self.complete = self.snapshot.is_some_and(|(covered, _)| covered >= order)
            || self.complete && direct_complete;
        Ok(())
    }
}

/// Only strictly earlier turns can supply this turn's baseline. A late
/// historical report must never be compared backwards against a future one.
pub(crate) fn prior_cumulative(
    connection: &Connection,
    turn: &str,
) -> Result<CumulativeBaseline, E> {
    let mut query = connection.prepare("SELECT t.ord,u.record FROM turns t LEFT JOIN turn_usage u ON u.turn=t.id WHERE t.session=(SELECT session FROM turns WHERE id=?1) AND t.ord<(SELECT ord FROM turns WHERE id=?1) AND NOT EXISTS(SELECT 1 FROM cost_reservations r WHERE r.turn=t.id AND r.state='released') ORDER BY t.ord")?;
    let mut rows = query.query([turn])?;
    let mut baseline = CumulativeBaseline::default();
    while let Some(row) = rows.next()? {
        let usage = row
            .get::<_, Option<String>>(1)?
            .map(|record| crate::usage::stored(&record))
            .transpose()?;
        let meter = usage.as_ref().and_then(|usage| usage.metering.as_ref());
        let (direct, cumulative) = usage.as_ref().map(costs).unwrap_or_default();
        baseline.observe(
            row.get(0)?,
            direct,
            usage
                .as_ref()
                .is_some_and(|usage| direct_cost_complete(usage, direct)),
            cumulative,
            meter.is_some_and(|m| m.cumulative_regressed),
            meter.and_then(|m| m.cumulative_covered_order),
        )?;
    }
    Ok(baseline)
}

impl ConversationStore {
    pub fn reported_budget(&self) -> Result<ReportedBudgetStatus, E> {
        let state = self.state()?;
        status(
            &self.connection,
            &state.authorization.reported_budget,
            state.authorization.used_turns,
        )
    }
}

/// `turn_usage` is the ledger: one immutable turn identity, replaced reports,
/// and all saved session snapshots. No page/window limit enters accounting.
fn status(
    connection: &Connection,
    limits: &ReportedBudgetLimits,
    used_turns: u32,
) -> Result<ReportedBudgetStatus, E> {
    accounting(connection, limits, used_turns).map(|result| result.0)
}

pub(crate) fn check_reservation(
    connection: &Connection,
    limits: &ReportedBudgetLimits,
    used_turns: u32,
    new_amount: Usd,
) -> Result<(), E> {
    if !limits.enabled() {
        return Ok(());
    }
    let status = status(connection, limits, used_turns)?;
    status.check()?;
    if let Some(limit) = limits.cost_usd {
        let total = status
            .counted_cost_usd
            .0
            .checked_add(status.reserved_cost_usd.0)
            .and_then(|total| total.checked_add(new_amount.0))
            .ok_or(E::ReportedBudgetExhausted)?;
        if total > limit.0 {
            return Err(E::ReportedBudgetExhausted);
        }
    }
    Ok(())
}

pub(crate) fn reservation_reason(
    connection: &Connection,
    limits: &ReportedBudgetLimits,
    used_turns: u32,
    new_amount: Usd,
) -> Result<Option<&'static str>, E> {
    let Some(limit) = limits.cost_usd else {
        return Ok(None);
    };
    let status = status(connection, limits, used_turns)?;
    if status
        .blockers
        .iter()
        .any(|blocker| !matches!(blocker, BudgetBlocker::CostReached))
    {
        return Ok(Some("budget"));
    }
    let counted = status.counted_cost_usd.0.checked_add(new_amount.0);
    if status.counted_cost_usd >= limit || counted.is_none_or(|total| total > limit.0) {
        return Ok(Some("budget"));
    }
    if status.reserved_cost_usd != Usd(0)
        && status
            .counted_cost_usd
            .0
            .checked_add(status.reserved_cost_usd.0)
            .is_none_or(|total| total >= limit.0)
    {
        return Ok(Some("cost_reservation"));
    }
    if counted
        .and_then(|total| total.checked_add(status.reserved_cost_usd.0))
        .is_none_or(|total| total > limit.0)
    {
        return Ok(Some("cost_reservation"));
    }
    Ok(None)
}

pub(crate) fn reservation_evidence(
    connection: &Connection,
    limits: &ReportedBudgetLimits,
) -> Result<Vec<crate::pricing::ReservationEvidence>, E> {
    accounting(connection, limits, 0).map(|result| result.1)
}

fn accounting(
    connection: &Connection,
    limits: &ReportedBudgetLimits,
    used_turns: u32,
) -> Result<
    (
        ReportedBudgetStatus,
        Vec<crate::pricing::ReservationEvidence>,
    ),
    E,
> {
    let mut status = ReportedBudgetStatus {
        limits: limits.clone(),
        reported_tokens: 0,
        reported_cost_usd: Usd(0),
        native_cost_turns: 0,
        estimated_cost_usd: Usd(0),
        estimated_cost_turns: 0,
        counted_cost_usd: Usd(0),
        counted_estimated_cost_usd: Usd(0),
        reserved_cost_usd: Usd(0),
        held_reservations: 0,
        settled_reservations: 0,
        released_reservations: 0,
        in_flight_turns: 0,
        unknown_token_turns: 0,
        unknown_cost_turns: 0,
        unrecorded_turns: 0,
        token_coverage: vec![],
        unpriced_sources: vec![],
        blockers: vec![],
    };
    let mut query = connection.prepare("SELECT t.record,t.ord,u.record,json_extract(a.record,'$.runtime'),r.state,r.record,CASE WHEN r.state='released' THEN EXISTS(SELECT 1 FROM messages m WHERE json_extract(m.record,'$.turn_id')=t.id AND m.delivery IN ('accepted','processed')) ELSE 0 END FROM turns t LEFT JOIN turn_usage u ON u.turn=t.id LEFT JOIN attempt_observations a ON a.attempt=json_extract(t.record,'$.attempt_id') AND a.session=t.session LEFT JOIN cost_reservations r ON r.turn=t.id ORDER BY t.session,t.ord")?;
    let mut rows = query.query([])?;
    let mut sessions: BTreeMap<String, Vec<CostTurn>> = BTreeMap::new();
    let mut coverage = BTreeMap::<TokenCoverage, u64>::new();
    let mut unpriced = BTreeMap::<Option<crate::AgentRuntime>, UnpricedSource>::new();
    let mut count = 0_u64;
    let mut evidence = vec![];
    while let Some(row) = rows.next()? {
        count += 1;
        let turn: ChatTurn = store::decode(&row.get::<_, String>(0)?)?;
        let order = row.get(1)?;
        let runtime = row
            .get::<_, Option<String>>(3)?
            .map(|value| crate::AgentRuntime::parse(&value).ok_or(E::CorruptStore))
            .transpose()?;
        let usage = row
            .get::<_, Option<String>>(2)?
            .map(|text| crate::usage::stored(&text))
            .transpose()?;
        let reservation = match (
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ) {
            (Some(state), Some(record)) => Some(crate::pricing::stored_reservation(
                &turn.id, &state, &record,
            )?),
            (None, None) => None,
            _ => return Err(E::CorruptStore),
        };
        let received = turn.native_turn_id.is_some()
            || row.get::<_, bool>(6)?
            || matches!(
                turn.state,
                TurnState::Accepted | TurnState::Running | TurnState::Completed
            )
            || usage
                .as_ref()
                .is_some_and(crate::TurnUsage::has_reported_usage);
        if reservation
            .as_ref()
            .is_some_and(|reservation| reservation.state == crate::CostReservationState::Released)
            && !received
        {
            status.released_reservations += 1;
            evidence.push(crate::pricing::ReservationEvidence {
                reservation: reservation.ok_or(E::CorruptStore)?,
                settled: false,
                received: false,
                cost_source: None,
            });
            continue;
        }
        let in_flight = matches!(
            turn.state,
            TurnState::Planned | TurnState::Writing | TurnState::Accepted | TurnState::Running
        );
        status.in_flight_turns += u64::from(in_flight);
        let measured = usage.as_ref().and_then(token_total);
        let meter = usage.as_ref().and_then(|u| u.metering.as_ref());
        let bound = meter.and_then(|m| m.token_lower_bound).or(measured);
        if let Some(TokenBound {
            tokens: total,
            coverage: scope,
        }) = bound
        {
            status.reported_tokens = status
                .reported_tokens
                .checked_add(total)
                .ok_or(E::CorruptStore)?;
            *coverage.entry(scope).or_default() += 1;
        }
        let token_regressed = meter.is_some_and(|m| m.token_counter_regressed);
        if measured.is_none() && (!in_flight || token_regressed) {
            status.unknown_token_turns += 1;
        }
        let (direct, cumulative) = usage.as_ref().map(costs).unwrap_or_default();
        let direct_regressed = meter.is_some_and(|m| m.cost_counter_regressed);
        let direct_complete = usage
            .as_ref()
            .is_some_and(|usage| direct_cost_complete(usage, direct));
        let cumulative_regressed = usage
            .as_ref()
            .and_then(|u| u.metering.as_ref())
            .is_some_and(|m| m.cumulative_regressed);
        let countable_estimate = usage
            .as_ref()
            .and_then(|usage| crate::pricing::validated_estimate(usage, reservation.as_ref()));
        sessions.entry(turn.session_id).or_default().push(CostTurn {
            id: turn.id,
            runtime,
            order,
            settled: !in_flight,
            direct,
            direct_complete,
            direct_regressed,
            cumulative,
            cumulative_regressed,
            covered_order: meter.and_then(|m| m.cumulative_covered_order),
            estimate: usage.as_ref().and_then(|usage| {
                (usage.cost_source() == crate::CostSource::Estimated
                    && usage.scope == Some(UsageScope::TurnTotal))
                .then_some(usage.estimated_cost_usd)
                .flatten()
            }),
            countable_estimate,
            terminal: matches!(
                turn.state,
                TurnState::Completed | TurnState::Failed | TurnState::Interrupted
            ),
            received,
            native_contribution: Usd(0),
            reservation,
        });
    }
    let mut accepted_estimate_turns = 0_u64;
    for turns in sessions.values_mut() {
        let mut baseline = CumulativeBaseline::default();
        for turn in turns.iter_mut() {
            let before = baseline.lower_bound;
            let earlier_complete = baseline.complete;
            baseline.observe(
                turn.order,
                turn.direct,
                turn.direct_complete,
                turn.cumulative,
                turn.cumulative_regressed,
                turn.covered_order,
            )?;
            // With an exact preceding baseline, a cumulative increase is this
            // turn's contribution. A gap of earlier unknown charges cannot be
            // assigned to this turn just to reduce its reserve.
            turn.native_contribution = turn.direct.unwrap_or_default().max(if earlier_complete {
                Usd(baseline.lower_bound.0.saturating_sub(before.0))
            } else {
                Usd(0)
            });
        }
        status.reported_cost_usd.add(baseline.lower_bound)?;
        for turn in turns.iter() {
            let covered = baseline
                .snapshot
                .is_some_and(|(order, _)| turn.order <= order);
            // Billing coverage is independent of the work's terminal result.
            // Abandoned/reconciled work can retain a valid native bill; only
            // closing the admission reserve needs its separate finality check.
            let native_covered = covered || turn.direct_complete && !turn.cumulative_regressed;
            let accepted_estimate = (turn.terminal && !native_covered && limits.count_estimates)
                .then_some(turn.countable_estimate)
                .flatten();
            if let Some(estimate) = accepted_estimate {
                status
                    .counted_estimated_cost_usd
                    .add(Usd(estimate.0.saturating_sub(turn.native_contribution.0)))?;
            }
            let cost_source = if native_covered {
                Some(crate::CostSource::Native)
            } else if accepted_estimate.is_some() {
                Some(crate::CostSource::Estimated)
            } else {
                None
            };
            if let Some(reservation) = &turn.reservation {
                evidence.push(crate::pricing::ReservationEvidence {
                    reservation: reservation.clone(),
                    settled: turn.terminal,
                    received: turn.received,
                    cost_source,
                });
                if turn.terminal && cost_source.is_some() {
                    status.settled_reservations += 1;
                } else {
                    status.held_reservations += 1;
                    let counted = turn
                        .native_contribution
                        .max(accepted_estimate.unwrap_or_default());
                    status
                        .reserved_cost_usd
                        .add(Usd(reservation.amount_usd.0.saturating_sub(counted.0)))?;
                }
            }
            if native_covered {
                status.native_cost_turns += u64::from(turn.settled);
                continue;
            }
            if turn.settled || turn.direct_regressed || turn.cumulative_regressed {
                status.unknown_cost_turns += 1;
                let source =
                    unpriced
                        .entry(turn.runtime.clone())
                        .or_insert_with(|| UnpricedSource {
                            runtime: turn.runtime.clone(),
                            turn_ids: vec![],
                            estimated_turns: 0,
                            unknown_turns: 0,
                        });
                source.turn_ids.push(turn.id.clone());
                if let Some(estimate) = turn.estimate {
                    status.estimated_cost_usd.add(estimate)?;
                    status.estimated_cost_turns += 1;
                    source.estimated_turns += 1;
                } else {
                    source.unknown_turns += 1;
                }
                accepted_estimate_turns += u64::from(accepted_estimate.is_some());
            }
        }
    }
    status.unrecorded_turns = u64::from(used_turns).saturating_sub(count);
    status.unknown_token_turns += status.unrecorded_turns;
    status.unknown_cost_turns += status.unrecorded_turns;
    if status.unrecorded_turns != 0 {
        unpriced
            .entry(None)
            .or_insert_with(|| UnpricedSource {
                runtime: None,
                turn_ids: vec![],
                estimated_turns: 0,
                unknown_turns: 0,
            })
            .unknown_turns += status.unrecorded_turns;
    }
    status.unpriced_sources = unpriced.into_values().collect();
    status.counted_cost_usd = status.reported_cost_usd;
    status
        .counted_cost_usd
        .add(status.counted_estimated_cost_usd)?;
    status.token_coverage = coverage
        .into_iter()
        .map(|(scope, turns)| CoverageCount { scope, turns })
        .collect();
    if let Some(limit) = limits.tokens {
        if status.reported_tokens >= u128::from(limit) {
            status.blockers.push(BudgetBlocker::TokensReached);
        }
        if status.unknown_token_turns != 0 {
            status.blockers.push(BudgetBlocker::TokenUsageUnknown);
        }
    }
    if let Some(limit) = limits.cost_usd {
        if status
            .counted_cost_usd
            .0
            .checked_add(status.reserved_cost_usd.0)
            .ok_or(E::CorruptStore)?
            >= limit.0
        {
            status.blockers.push(BudgetBlocker::CostReached);
        }
        if status.unknown_cost_turns > accepted_estimate_turns && !limits.allow_unpriced {
            status.blockers.push(BudgetBlocker::CostUsageUnknown);
        }
    }
    Ok((status, evidence))
}

fn token_total(usage: &crate::TurnUsage) -> Option<TokenBound> {
    let metering = usage.metering.as_ref()?;
    if metering.token_incomplete {
        return None;
    }
    metering.measure_tokens(
        usage.scope,
        usage.input_tokens,
        usage.output_tokens,
        usage.input_includes_cache,
    )
}

fn direct_cost_complete(usage: &crate::TurnUsage, direct: Option<Usd>) -> bool {
    direct.is_some()
        && usage.scope == Some(UsageScope::TurnTotal)
        && !usage
            .metering
            .as_ref()
            .is_some_and(|meter| meter.cost_counter_regressed || meter.cost_incomplete)
}

fn costs(usage: &crate::TurnUsage) -> (Option<Usd>, Option<Usd>) {
    if usage.cost_source() != crate::CostSource::Native {
        return (None, None);
    }
    let native = usage.metering.as_ref();
    let cumulative = if native.is_some_and(|m| m.cumulative_regressed) {
        // None means that no earlier native snapshot was trustworthy.
        // Never restore the rejected value from the legacy display field.
        native.and_then(|m| m.session_cost_usd)
    } else {
        native.and_then(|m| m.session_cost_usd).or_else(|| {
            usage
                .session_cost_usd
                .and_then(|v| Usd::native(&serde_json::json!(v)))
        })
    };
    let direct = native.and_then(|m| m.cost_lower_bound).or_else(|| {
        if usage.scope != Some(UsageScope::TurnTotal) {
            return None;
        }
        native.and_then(|m| m.cost_usd).or_else(|| {
            // Only native, explicit direct costs can coexist with a session
            // snapshot; its derived display difference is not another charge.
            if usage.session_cost_usd.is_none()
                && cumulative.is_none()
                && !native.is_some_and(|m| m.cumulative_regressed)
            {
                usage
                    .cost_usd
                    .and_then(|v| Usd::native(&serde_json::json!(v)))
            } else {
                None
            }
        })
    });
    (direct, cumulative)
}

#[cfg(test)]
#[path = "tests/budget.rs"]
mod tests;

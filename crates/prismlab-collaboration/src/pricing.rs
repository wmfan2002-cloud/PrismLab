//! User prices, frozen Run provenance and atomic per-turn admission reserves.

use std::collections::BTreeSet;

use prismlab_application::DispatchRuleRef;
use prismlab_domain::TaskId;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    AgentRuntime, ChatTurn, CollaborationError as E, ConversationStore, CostSource, LabState,
    ProjectController, TokenCoverage, TurnUsage, UsageScope, Usd, WorkerAssignment,
    activity_store::next_value,
    engine::app_error,
    store::{decode, encode},
    valid_id,
};

pub(crate) const MIGRATE_V13: &str = "
CREATE TABLE run_usage_prices(task TEXT NOT NULL,run TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(task,run));
CREATE TABLE cost_reservations(turn TEXT PRIMARY KEY REFERENCES turns(id),state TEXT NOT NULL CHECK(state IN ('held','settled','released')),record TEXT NOT NULL);
CREATE INDEX held_cost_reservations ON cost_reservations(turn) WHERE state='held';
PRAGMA user_version=13;";
pub(crate) const V13_COLUMNS: [&str; 2] = [
    "SELECT task,run,record FROM run_usage_prices LIMIT 0",
    "SELECT turn,state,record FROM cost_reservations LIMIT 0",
];

/// The exact native model identifier, scoped to a runtime and attributed Lab
/// channel. `None` channel means the process uses no attributed Lab channel.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsagePriceKey {
    pub instance_id: String,
    pub runtime: AgentRuntime,
    pub model_id: String,
    pub channel_id: Option<String>,
}

/// USD per one million tokens. All four rates are explicit; a user-confirmed
/// zero rate is valid, while an absent price row remains unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageTokenPrices {
    pub input_usd_per_million: Usd,
    pub output_usd_per_million: Usd,
    pub cache_read_usd_per_million: Usd,
    pub cache_write_usd_per_million: Usd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserUsagePrice {
    pub key: UsagePriceKey,
    pub prices: UsageTokenPrices,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceCostReservation {
    pub instance_id: String,
    pub amount_usd: Usd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleCostReservation {
    pub rule_ref: DispatchRuleRef,
    pub amount_usd: Usd,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageReservationPolicy {
    #[serde(default)]
    pub default_usd: Usd,
    #[serde(default)]
    pub instances: Vec<InstanceCostReservation>,
    /// Matches the Run's frozen rule reference, not a guessed task taxonomy.
    #[serde(default)]
    pub rules: Vec<RuleCostReservation>,
}
impl UsageReservationPolicy {
    pub(crate) fn amount(&self, instance: &str, rule: Option<&DispatchRuleRef>) -> Usd {
        rule.and_then(|rule| {
            self.rules
                .iter()
                .find(|item| &item.rule_ref == rule)
                .map(|item| item.amount_usd)
        })
        .or_else(|| {
            self.instances
                .iter()
                .find(|item| item.instance_id == instance)
                .map(|item| item.amount_usd)
        })
        .unwrap_or(self.default_usd)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsagePricing {
    #[serde(default)]
    pub prices: Vec<UserUsagePrice>,
    #[serde(default)]
    pub reservations: UsageReservationPolicy,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsagePricingView {
    pub version: u64,
    pub configuration: UsagePricing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsagePriceSource {
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenUsagePrice {
    pub source: UsagePriceSource,
    pub pricing_version: u64,
    pub key: UsagePriceKey,
    pub prices: UsageTokenPrices,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenRunUsagePrice {
    pub task_id: String,
    pub run_id: String,
    pub instance_id: String,
    pub runtime: Option<AgentRuntime>,
    pub model_id: Option<String>,
    pub channel_id: Option<String>,
    /// Price-book version at this Run's first admitted turn, even if no row
    /// matched. Later additions cannot price this Run retroactively.
    pub pricing_version: u64,
    pub price_ref: Option<FrozenUsagePrice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostReservationState {
    Held,
    Settled,
    Released,
}
impl CostReservationState {
    fn name(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Settled => "settled",
            Self::Released => "released",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostReservationRelease {
    NotWritten,
    NativeRefused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostReservation {
    pub turn_id: String,
    pub instance_id: String,
    pub runtime: Option<AgentRuntime>,
    pub model_id: Option<String>,
    pub channel_id: Option<String>,
    /// Configuration used for this turn's reservation amount. The Run's
    /// immutable token-price version lives in `price_ref.pricing_version`.
    pub pricing_version: u64,
    pub amount_usd: Usd,
    pub state: CostReservationState,
    pub price_ref: Option<FrozenUsagePrice>,
    #[serde(default)]
    pub rule_ref: Option<DispatchRuleRef>,
    #[serde(default)]
    pub settlement_source: Option<CostSource>,
    #[serde(default)]
    pub release_reason: Option<CostReservationRelease>,
    #[serde(default)]
    pub model_mismatch: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct UsageAdmission {
    pub(crate) runtime: Option<AgentRuntime>,
    pub(crate) model_id: Option<String>,
    pub(crate) channel_id: Option<String>,
    pub(crate) rule_ref: Option<DispatchRuleRef>,
}

fn identifier(text: &str) -> Result<(), E> {
    if text.trim().is_empty()
        || text.len() > 512
        || text.chars().any(char::is_control)
        || crate::activity::sensitive(text)
    {
        Err(E::InvalidInput)
    } else {
        Ok(())
    }
}
impl UsagePricing {
    fn validate(&self, lab: &LabState) -> Result<(), E> {
        if self.prices.len() > 2_000
            || self.reservations.instances.len() > 256
            || self.reservations.rules.len() > 256
        {
            return Err(E::InvalidInput);
        }
        let mut keys = BTreeSet::new();
        for price in &self.prices {
            valid_id(&price.key.instance_id)?;
            identifier(&price.key.model_id)?;
            if let Some(channel) = &price.key.channel_id {
                identifier(channel)?;
            }
            let known = lab
                .instances
                .get(&price.key.instance_id)
                .is_some_and(|instance| instance.runtime == price.key.runtime)
                || lab
                    .instance_versions
                    .get(&price.key.instance_id)
                    .is_some_and(|versions| {
                        versions
                            .values()
                            .any(|instance| instance.runtime == price.key.runtime)
                    });
            if !known || !keys.insert(&price.key) {
                return Err(E::InvalidInput);
            }
        }
        let mut instances = BTreeSet::new();
        for item in &self.reservations.instances {
            valid_id(&item.instance_id)?;
            if !lab.instances.contains_key(&item.instance_id)
                || !instances.insert(&item.instance_id)
            {
                return Err(E::InvalidInput);
            }
        }
        let mut rules = BTreeSet::new();
        for item in &self.reservations.rules {
            valid_id(&item.rule_ref.rule_id)?;
            prismlab_application::customization_version(&item.rule_ref.version)
                .map_err(app_error)?;
            if !rules.insert((&item.rule_ref.rule_id, &item.rule_ref.version)) {
                return Err(E::InvalidInput);
            }
        }
        Ok(())
    }
}

impl ProjectController {
    pub fn usage_pricing(&self) -> Result<UsagePricingView, E> {
        self.conversation.usage_pricing()
    }
    pub fn set_usage_pricing(
        &mut self,
        command: &str,
        expected_version: u64,
        configuration: UsagePricing,
    ) -> Result<UsagePricingView, E> {
        valid_id(command)?;
        let state = self.state()?;
        configuration.validate(&state)?;
        #[derive(Serialize, Deserialize)]
        struct Receipt {
            view: UsagePricingView,
        }
        if let Some(result) = self.conversation.begin_tool(
            command,
            &("usage_pricing", expected_version, &configuration),
        )? {
            let receipt: Receipt = serde_json::from_value(result).map_err(|_| E::CorruptStore)?;
            return Ok(receipt.view);
        }
        self.conversation.decide(
            command,
            None,
            &("usage_pricing", expected_version, &configuration),
            |lab| {
                if lab.usage_pricing.version != expected_version {
                    return Err(E::VersionConflict);
                }
                lab.usage_pricing = UsagePricingView {
                    version: expected_version.checked_add(1).ok_or(E::InvalidInput)?,
                    configuration: configuration.clone(),
                };
                Ok(())
            },
        )?;
        let view = UsagePricingView {
            version: expected_version.checked_add(1).ok_or(E::InvalidInput)?,
            configuration,
        };
        self.conversation.finish_tool(
            command,
            &serde_json::to_value(Receipt { view: view.clone() }).map_err(|_| E::InvalidInput)?,
        )?;
        Ok(view)
    }

    fn usage_rule(&self, worker: Option<&WorkerAssignment>) -> Result<Option<DispatchRuleRef>, E> {
        worker
            .map(|worker| {
                self.application
                    .run_dispatch_selection(
                        &TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?,
                        &worker.run_id,
                    )
                    .map_err(app_error)
                    .map(|grant| grant.and_then(|grant| grant.approval.selection.rule_ref))
            })
            .transpose()
            .map(Option::flatten)
    }
    pub(crate) fn usage_reservation_hold(
        &self,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<bool, E> {
        self.usage_reservation_reason(instance, worker)
            .map(|reason| reason.is_some())
    }
    pub(crate) fn usage_reservation_reason(
        &self,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<Option<&'static str>, E> {
        let state = self.state()?;
        if state.authorization.reported_budget.cost_usd.is_none() {
            return Ok(None);
        }
        let amount = state
            .usage_pricing
            .configuration
            .reservations
            .amount(instance, self.usage_rule(worker)?.as_ref());
        crate::budget::reservation_reason(
            &self.conversation.connection,
            &state.authorization.reported_budget,
            state.authorization.used_turns,
            amount,
        )
    }
    pub(crate) fn usage_admission(
        &self,
        session: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<UsageAdmission, E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        let reported = active.channel.native_model();
        let model = reported
            .as_ref()
            .and_then(|report| {
                price_model_key(
                    &active.context.instance.runtime,
                    report.model.as_deref(),
                    report.provider.as_deref(),
                )
            })
            .or_else(|| active.context.instance.model.clone())
            .or_else(|| active.context.launch.requested_model.clone())
            .or_else(|| active.context.launch.channel_model.clone());
        Ok(UsageAdmission {
            runtime: Some(active.context.instance.runtime.clone()),
            model_id: model,
            channel_id: (active.context.launch.attribution
                == crate::ChannelAttribution::LabChannel)
                .then(|| active.context.launch.channel_id.clone())
                .flatten(),
            rule_ref: self.usage_rule(worker)?,
        })
    }
    pub(crate) fn save_priced_usage(
        &mut self,
        session: &str,
        turn: &str,
        value: &serde_json::Value,
    ) -> Result<bool, E> {
        let record = self.conversation.turn(turn)?;
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if record.session_id != session || record.attempt_id != active.context.attempt_id {
            return Err(E::InvalidTransition);
        }
        // Model observations describe the current native channel. A late bill
        // for an older turn must not inherit a subsequent turn's model switch.
        let reported_model = (active.turn.as_deref() == Some(turn))
            .then(|| active.channel.native_model())
            .flatten()
            .and_then(|report| {
                price_model_key(
                    &active.context.instance.runtime,
                    report.model.as_deref(),
                    report.provider.as_deref(),
                )
            });
        self.conversation
            .save_turn_usage_with_model(turn, value, reported_model.as_deref())
    }
}

/// Pi's configured model ID is provider/id. Native model observations keep
/// their raw model/provider fields; only the price-book key uses this format.
fn price_model_key(
    runtime: &AgentRuntime,
    model: Option<&str>,
    provider: Option<&str>,
) -> Option<String> {
    let model = model?;
    if runtime.catalog_id() == Some("pi") {
        Some(format!("{}/{model}", provider?))
    } else {
        Some(model.into())
    }
}

impl ConversationStore {
    pub fn usage_pricing(&self) -> Result<UsagePricingView, E> {
        Ok(self.state()?.usage_pricing)
    }
    pub fn cost_reservation(&self, turn: &str) -> Result<Option<CostReservation>, E> {
        valid_id(turn)?;
        self.turn(turn)?;
        reservation(&self.connection, turn)
    }
    pub fn run_usage_price(&self, task: &str, run: &str) -> Result<Option<FrozenRunUsagePrice>, E> {
        valid_id(task)?;
        valid_id(run)?;
        run_price(&self.connection, task, run)
    }
    pub(crate) fn release_cost_reservation(
        &mut self,
        turn: &str,
        reason: CostReservationRelease,
    ) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        release(&tx, turn, reason)?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn reconcile_cost_reservations(&mut self) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        reconcile(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn admission_reservation(
    connection: &Connection,
    lab: &LabState,
    turn: &ChatTurn,
    admission: Option<&UsageAdmission>,
) -> Result<CostReservation, E> {
    let fallback;
    let admission = match admission {
        Some(value) => value,
        None => {
            let observation: Option<String> = connection
                .query_row(
                    "SELECT record FROM attempt_observations WHERE attempt=?1 AND session=?2",
                    params![turn.attempt_id, turn.session_id],
                    |row| row.get(0),
                )
                .optional()?;
            let observation: Option<crate::AttemptObservation> =
                observation.map(|text| decode(&text)).transpose()?;
            fallback = UsageAdmission {
                runtime: observation.as_ref().map(|value| value.runtime.clone()),
                model_id: observation.as_ref().and_then(|value| {
                    price_model_key(
                        &value.runtime,
                        value.observed_model.as_deref(),
                        value.observed_provider.as_deref(),
                    )
                    .or_else(|| value.launch.requested_model.clone())
                    .or_else(|| value.launch.channel_model.clone())
                }),
                channel_id: observation.as_ref().and_then(|value| {
                    (value.launch.attribution == crate::ChannelAttribution::LabChannel)
                        .then(|| value.launch.channel_id.clone())
                        .flatten()
                }),
                rule_ref: None,
            };
            &fallback
        }
    };
    let pricing = &lab.usage_pricing;
    let key = admission
        .runtime
        .clone()
        .zip(admission.model_id.clone())
        .map(|(runtime, model_id)| UsagePriceKey {
            instance_id: turn.instance_id.clone(),
            runtime,
            model_id,
            channel_id: admission.channel_id.clone(),
        });
    let current = key
        .as_ref()
        .and_then(|key| {
            pricing
                .configuration
                .prices
                .iter()
                .find(|price| &price.key == key)
        })
        .map(|price| FrozenUsagePrice {
            source: UsagePriceSource::User,
            pricing_version: pricing.version,
            key: price.key.clone(),
            prices: price.prices.clone(),
        });
    let price_ref = if let (Some(task), Some(run)) = (&turn.task_id, &turn.run_id) {
        if let Some(frozen) = run_price(connection, task, run)? {
            if frozen.instance_id != turn.instance_id {
                return Err(E::CorruptStore);
            }
            frozen.price_ref
        } else {
            // A migrated/legacy Run with prior turns already made its initial
            // admission. Keep its proven original identity and unknown price;
            // today's user catalog cannot redefine that first admission.
            let prior: Option<(String, Option<String>)> = connection.query_row(
                "SELECT t.record,a.record FROM turns t LEFT JOIN attempt_observations a ON a.attempt=json_extract(t.record,'$.attempt_id') AND a.session=t.session WHERE t.task=?1 AND t.run=?2 ORDER BY t.ord LIMIT 1",
                params![task, run], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let frozen = if let Some((turn_record, observation)) = prior {
                let first: ChatTurn = decode(&turn_record)?;
                if first.instance_id != turn.instance_id
                    || first.task_id.as_ref() != Some(task)
                    || first.run_id.as_ref() != Some(run)
                {
                    return Err(E::CorruptStore);
                }
                let observation: Option<crate::AttemptObservation> =
                    observation.map(|record| decode(&record)).transpose()?;
                FrozenRunUsagePrice {
                    task_id: task.clone(),
                    run_id: run.clone(),
                    instance_id: first.instance_id,
                    runtime: observation.as_ref().map(|value| value.runtime.clone()),
                    model_id: observation.as_ref().and_then(|value| {
                        price_model_key(
                            &value.runtime,
                            value.observed_model.as_deref(),
                            value.observed_provider.as_deref(),
                        )
                        .or_else(|| value.launch.requested_model.clone())
                        .or_else(|| value.launch.channel_model.clone())
                    }),
                    channel_id: observation.as_ref().and_then(|value| {
                        (value.launch.attribution == crate::ChannelAttribution::LabChannel)
                            .then(|| value.launch.channel_id.clone())
                            .flatten()
                    }),
                    pricing_version: 0,
                    price_ref: None,
                }
            } else {
                FrozenRunUsagePrice {
                    task_id: task.clone(),
                    run_id: run.clone(),
                    instance_id: turn.instance_id.clone(),
                    runtime: admission.runtime.clone(),
                    model_id: admission.model_id.clone(),
                    channel_id: admission.channel_id.clone(),
                    pricing_version: pricing.version,
                    price_ref: current.clone(),
                }
            };
            connection.execute(
                "INSERT INTO run_usage_prices(task,run,record) VALUES(?1,?2,?3)",
                params![task, run, encode(&frozen)?],
            )?;
            frozen.price_ref
        }
    } else {
        current
    };
    Ok(CostReservation {
        turn_id: turn.id.clone(),
        instance_id: turn.instance_id.clone(),
        runtime: admission.runtime.clone(),
        model_id: admission.model_id.clone(),
        channel_id: admission.channel_id.clone(),
        pricing_version: pricing.version,
        amount_usd: pricing
            .configuration
            .reservations
            .amount(&turn.instance_id, admission.rule_ref.as_ref()),
        state: CostReservationState::Held,
        price_ref,
        rule_ref: admission.rule_ref.clone(),
        settlement_source: None,
        release_reason: None,
        model_mismatch: false,
    })
}
pub(crate) fn insert_reservation(
    connection: &Connection,
    value: &CostReservation,
) -> Result<(), E> {
    connection.execute(
        "INSERT INTO cost_reservations(turn,state,record) VALUES(?1,?2,?3)",
        params![value.turn_id, value.state.name(), encode(value)?],
    )?;
    Ok(())
}
fn run_price(
    connection: &Connection,
    task: &str,
    run: &str,
) -> Result<Option<FrozenRunUsagePrice>, E> {
    let value: Option<String> = connection
        .query_row(
            "SELECT record FROM run_usage_prices WHERE task=?1 AND run=?2",
            params![task, run],
            |row| row.get(0),
        )
        .optional()?;
    value
        .map(|text| {
            let value: FrozenRunUsagePrice = decode(&text)?;
            if value.task_id != task || value.run_id != run {
                return Err(E::CorruptStore);
            }
            Ok(value)
        })
        .transpose()
}
pub(crate) fn reservation(
    connection: &Connection,
    turn: &str,
) -> Result<Option<CostReservation>, E> {
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT state,record FROM cost_reservations WHERE turn=?1",
            [turn],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(state, text)| stored_reservation(turn, &state, &text))
        .transpose()
}
pub(crate) fn stored_reservation(
    turn: &str,
    state: &str,
    text: &str,
) -> Result<CostReservation, E> {
    let value: CostReservation = decode(text)?;
    if value.turn_id != turn || value.state.name() != state {
        return Err(E::CorruptStore);
    }
    Ok(value)
}
fn save_reservation(connection: &Connection, value: &CostReservation) -> Result<(), E> {
    connection.execute(
        "UPDATE cost_reservations SET state=?1,record=?2 WHERE turn=?3",
        params![value.state.name(), encode(value)?, value.turn_id],
    )?;
    let rev = next_value(connection, "rev")?;
    connection.execute(
        "UPDATE turns SET rev=?1 WHERE id=?2",
        params![rev, value.turn_id],
    )?;
    Ok(())
}

/// Only positive non-receipt before native processing can release a turn.
pub(crate) fn release(
    connection: &Connection,
    turn: &str,
    reason: CostReservationRelease,
) -> Result<(), E> {
    let Some(mut value) = reservation(connection, turn)? else {
        return Ok(());
    };
    if value.state == CostReservationState::Released {
        return Ok(());
    }
    let usage = connection
        .query_row(
            "SELECT record FROM turn_usage WHERE turn=?1",
            [turn],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|record| crate::usage::stored(&record))
        .transpose()?;
    if usage.as_ref().is_some_and(TurnUsage::has_reported_usage) {
        return Ok(());
    }
    let no_receipt: bool = connection.query_row(
        "SELECT json_extract(t.record,'$.native_turn_id') IS NULL
          AND json_extract(t.record,'$.state') NOT IN ('accepted','running','completed')
          AND NOT EXISTS(SELECT 1 FROM messages m WHERE json_extract(m.record,'$.turn_id')=t.id AND m.delivery IN ('accepted','processed'))
         FROM turns t WHERE id=?1", [turn], |row| row.get(0),
    )?;
    if no_receipt {
        value.state = CostReservationState::Released;
        value.release_reason = Some(reason);
        value.settlement_source = None;
        save_reservation(connection, &value)?;
    }
    Ok(())
}
pub(crate) fn revive_received(connection: &Connection, turn: &str) -> Result<(), E> {
    let Some(mut reservation) = reservation(connection, turn)? else {
        return Ok(());
    };
    if reservation.state == CostReservationState::Released {
        // A later real receipt supersedes a non-receipt conclusion; keep the
        // original release reason as evidence instead of losing the charge.
        reservation.state = CostReservationState::Held;
        reservation.settlement_source = None;
        save_reservation(connection, &reservation)?;
    }
    Ok(())
}

pub(crate) fn apply_price(
    connection: &Connection,
    turn: &str,
    usage: &mut TurnUsage,
    reported_model: Option<&str>,
) -> Result<(), E> {
    let Some(mut reservation) = reservation(connection, turn)? else {
        return Ok(());
    };
    let Some(price) = reservation.price_ref.clone() else {
        return Ok(());
    };
    if reported_model.is_some_and(|model| model != price.key.model_id)
        && !reservation.model_mismatch
    {
        reservation.model_mismatch = true;
        save_reservation(connection, &reservation)?;
    }
    let key_matches = price.key.instance_id == reservation.instance_id
        && Some(&price.key.runtime) == reservation.runtime.as_ref()
        && Some(&price.key.model_id) == reservation.model_id.as_ref()
        && price.key.channel_id == reservation.channel_id
        && !reservation.model_mismatch;
    usage.price_ref = Some(price.clone());
    if usage.cost_source() == CostSource::Native {
        return Ok(());
    }
    // Each packet recomputes from its complete merged native buckets. A new
    // scope, regressed counter or changed model withdraws the old estimate.
    usage.estimated_cost_usd = key_matches
        .then(|| estimate(usage, &price.prices))
        .flatten();
    usage.cost_source = Some(if usage.estimated_cost_usd.is_some() {
        CostSource::Estimated
    } else {
        CostSource::Unknown
    });
    Ok(())
}
pub(crate) fn validated_estimate(
    usage: &TurnUsage,
    reservation: Option<&CostReservation>,
) -> Option<Usd> {
    let price = usage.price_ref.as_ref()?;
    let reservation = reservation?;
    if reservation.model_mismatch
        || reservation.price_ref.as_ref() != Some(price)
        || price.key.instance_id != reservation.instance_id
        || Some(&price.key.runtime) != reservation.runtime.as_ref()
        || Some(&price.key.model_id) != reservation.model_id.as_ref()
        || price.key.channel_id != reservation.channel_id
    {
        return None;
    }
    let computed = estimate(usage, &price.prices)?;
    (usage.estimated_cost_usd == Some(computed)).then_some(computed)
}

fn estimate(usage: &TurnUsage, prices: &UsageTokenPrices) -> Option<Usd> {
    let meter = usage.metering.as_ref()?;
    if usage.scope != Some(UsageScope::TurnTotal)
        || meter.token_coverage != Some(TokenCoverage::NativeTurn)
        || meter.token_counter_regressed
        || meter.token_incomplete
    {
        return None;
    }
    let input = u128::from(usage.input_tokens?);
    let output = u128::from(usage.output_tokens?);
    let includes_cache = usage.input_includes_cache?;
    let mut total = input
        .checked_mul(prices.input_usd_per_million.0)?
        .checked_add(output.checked_mul(prices.output_usd_per_million.0)?)?;
    let known_cache = u128::from(meter.cache_read_tokens.unwrap_or(0))
        + u128::from(meter.cache_write_tokens.unwrap_or(0));
    if includes_cache && known_cache > input {
        return None;
    }
    for (tokens, rate) in [
        (meter.cache_read_tokens, prices.cache_read_usd_per_million.0),
        (
            meter.cache_write_tokens,
            prices.cache_write_usd_per_million.0,
        ),
    ] {
        let included_rate = if includes_cache {
            prices.input_usd_per_million.0
        } else {
            0
        };
        // A missing bucket is usable only when its contribution cancels
        // algebraically (same included input rate, or a zero additional rate).
        // Its count remains None in the saved usage and token accounting.
        let Some(tokens) = tokens else {
            if rate != included_rate {
                return None;
            }
            continue;
        };
        let difference = rate
            .abs_diff(included_rate)
            .checked_mul(u128::from(tokens))?;
        total = if rate >= included_rate {
            total.checked_add(difference)?
        } else {
            total.checked_sub(difference)?
        };
    }
    let million = 1_000_000;
    Some(Usd(
        total / million + u128::from(total % million >= million / 2)
    ))
}

pub(crate) fn reconcile(connection: &Connection) -> Result<(), E> {
    let any: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM cost_reservations)",
        [],
        |row| row.get(0),
    )?;
    if !any {
        return Ok(());
    }
    let limits: crate::ReportedBudgetLimits = decode(&connection.query_row(
        "SELECT coalesce(json_extract(state,'$.authorization.reported_budget'),'{}') FROM lab_state WHERE singleton=1",
        [],
        |row| row.get::<_, String>(0),
    )?)?;
    let evidence = crate::budget::reservation_evidence(connection, &limits)?;
    for fact in evidence {
        let mut reservation = fact.reservation;
        let before = reservation.clone();
        if reservation.state == CostReservationState::Released && !fact.received {
            continue;
        }
        reservation.state = if fact.settled && fact.cost_source.is_some() {
            CostReservationState::Settled
        } else {
            CostReservationState::Held
        };
        reservation.settlement_source = (reservation.state == CostReservationState::Settled)
            .then_some(fact.cost_source)
            .flatten();
        if reservation != before {
            save_reservation(connection, &reservation)?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct ReservationEvidence {
    pub(crate) reservation: CostReservation,
    pub(crate) settled: bool,
    pub(crate) received: bool,
    pub(crate) cost_source: Option<CostSource>,
}

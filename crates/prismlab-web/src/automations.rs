//! Private, local-clock automations. Wire `routes()` into the authenticated
//! Projects router and call `tick_due_automations` from the service timer.
//!
//! Mechanism references (read only): antumi protocol/routine.ts and
//! core/{routine-service,schedule-service}.ts (latest overdue slot, skip audit,
//! serialized passes); open-vetta shared/automation.ts (interval phase, separate
//! run identities in reused conversations). Execution uses PrismLab's controller.
//! A durable claim precedes every side effect; recovery observes that claim and
//! its exact input receipt, and never resends an uncertain input.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as RoutePath, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post, put},
};
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, ChatMessage, ChatTurn, CollaborationError, ControlMode,
    DEFAULT_CONVERSATION, LabControl, MessageAuthor, MessageDelivery, MessageKind,
    ProjectController, TurnState, fresh_id,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

const MAX_STORE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_RUNS: usize = 200;
const MINUTE_MS: u64 = 60_000;
// Keep local-time arithmetic inside SQLite's supported calendar range.
const MAX_TIME_MS: u64 = 253_402_214_399_999;

fn invalid(message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_automation",
        message,
    }
}

fn storage() -> ApiError {
    ApiError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: "automation_storage_error",
        message: "自动化记录无法读取或保存，请检查本机私有目录后重试。",
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AutomationSchedule {
    Manual,
    Once { run_at_ms: u64 },
    Interval { every_minutes: u32 },
    Hourly { every_hours: u8 },
    Daily { time: String },
    Weekdays { time: String },
    Weekly { days: Vec<u8>, time: String },
    Cron { expression: String },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionMode {
    #[default]
    NewConversation,
    ReuseConversation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AutomationTask {
    pub id: String,
    pub title: String,
    pub enabled: bool,
    pub schedule: AutomationSchedule,
    pub project_id: Option<String>,
    pub session_mode: SessionMode,
    pub reuse_conversation_id: Option<String>,
    pub team_preset_id: Option<String>,
    pub coordinator_runtime: Option<String>,
    pub coordinator_model: Option<String>,
    pub control_mode: ControlMode,
    pub prompt: String,
    pub next_run_at_ms: Option<u64>,
    pub last_fired_at_ms: Option<u64>,
    pub last_outcome: Option<String>,
    pub unread: bool,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trigger {
    Schedule,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunStatus {
    Started,
    Completed,
    Failed,
    Skipped,
    Missed,
    AwaitingApproval,
}

impl RunStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Missed => "missed",
            Self::AwaitingApproval => "awaiting_approval",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AutomationRunRecord {
    pub run_id: String,
    pub automation_id: String,
    pub trigger: Trigger,
    pub status: RunStatus,
    pub skip_reason: Option<String>,
    pub project_id: Option<String>,
    pub conversation_id: Option<String>,
    pub scheduled_for_ms: u64,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AutomationInput {
    title: String,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    schedule: AutomationSchedule,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    session_mode: SessionMode,
    #[serde(default)]
    reuse_conversation_id: Option<String>,
    #[serde(default)]
    team_preset_id: Option<String>,
    #[serde(default)]
    coordinator_runtime: Option<String>,
    #[serde(default)]
    coordinator_model: Option<String>,
    #[serde(default = "fine_by_default")]
    control_mode: ControlMode,
    prompt: String,
}

fn enabled_by_default() -> bool {
    true
}
fn fine_by_default() -> ControlMode {
    ControlMode::Fine
}

impl From<&AutomationTask> for AutomationInput {
    fn from(task: &AutomationTask) -> Self {
        Self {
            title: task.title.clone(),
            enabled: task.enabled,
            schedule: task.schedule.clone(),
            project_id: task.project_id.clone(),
            session_mode: task.session_mode,
            reuse_conversation_id: task.reuse_conversation_id.clone(),
            team_preset_id: task.team_preset_id.clone(),
            coordinator_runtime: task.coordinator_runtime.clone(),
            coordinator_model: task.coordinator_model.clone(),
            control_mode: task.control_mode,
            prompt: task.prompt.clone(),
        }
    }
}

impl AutomationInput {
    fn validate(&mut self) -> Result<(), ApiError> {
        self.title = self.title.trim().to_owned();
        if self.title.is_empty() || self.title.chars().count() > 200 {
            return Err(invalid("标题须为 1～200 个字符。"));
        }
        if !crate::dto::text_valid(&self.prompt) {
            return Err(invalid(
                "请填写有效的任务提示词，长度须符合主对话输入限制。",
            ));
        }
        for id in [
            &self.project_id,
            &self.reuse_conversation_id,
            &self.team_preset_id,
        ]
        .into_iter()
        .flatten()
        {
            crate::dto::identity(id).map_err(|_| invalid("项目、对话和团队预设 ID 格式无效。"))?;
        }
        if self
            .coordinator_runtime
            .as_ref()
            .is_some_and(|id| AgentRuntime::parse(id).is_none())
        {
            return Err(invalid("主控运行时 ID 无效。"));
        }
        if self
            .coordinator_model
            .as_ref()
            .is_some_and(|m| m.trim().is_empty() || m.chars().count() > 200)
        {
            return Err(invalid("模型须为 1～200 个字符。"));
        }
        if self.session_mode == SessionMode::NewConversation {
            self.reuse_conversation_id = None;
        }
        self.schedule.validate()
    }
}

fn clock_minutes(time: &str) -> Result<u16, ApiError> {
    let b = time.as_bytes();
    if b.len() != 5 || b[2] != b':' || ![b[0], b[1], b[3], b[4]].iter().all(u8::is_ascii_digit) {
        return Err(invalid("时间须严格采用 HH:mm 格式。"));
    }
    let hour = (b[0] - b'0') * 10 + b[1] - b'0';
    let minute = (b[3] - b'0') * 10 + b[4] - b'0';
    if hour > 23 || minute > 59 {
        return Err(invalid("时间须在 00:00～23:59 之间。"));
    }
    Ok(u16::from(hour) * 60 + u16::from(minute))
}

#[derive(Debug)]
struct CronField {
    values: BTreeSet<u8>,
    wildcard: bool,
}

impl CronField {
    fn parse(text: &str, min: u8, max: u8) -> Result<Self, ApiError> {
        let bad = || invalid("Cron 须为 5 段数字字段，可使用 *、列表、升序范围和正整数步长。");
        let number = |s: &str| -> Result<u8, ApiError> {
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            s.parse::<u8>().map_err(|_| bad())
        };
        let mut values = BTreeSet::new();
        for part in text.split(',') {
            let (base, step) = match part.split_once('/') {
                Some((base, step)) => (base, number(step)?),
                None => (part, 1),
            };
            if step == 0 || step > max - min + 1 {
                return Err(bad());
            }
            let (from, to) = if base == "*" {
                (min, max)
            } else if let Some((a, b)) = base.split_once('-') {
                (number(a)?, number(b)?)
            } else {
                let n = number(base)?;
                (n, if part.contains('/') { max } else { n })
            };
            if from < min || to > max || from > to {
                return Err(bad());
            }
            values.extend((from..=to).step_by(usize::from(step)));
        }
        if values.is_empty() {
            return Err(bad());
        }
        Ok(Self {
            values,
            wildcard: text.starts_with('*'),
        })
    }
}

#[derive(Debug)]
struct Cron {
    minute: CronField,
    hour: CronField,
    day: CronField,
    month: CronField,
    weekday: CronField,
}

impl Cron {
    fn parse(expression: &str) -> Result<Self, ApiError> {
        if expression.len() > 256 {
            return Err(invalid("Cron 表达式过长。"));
        }
        let fields: Vec<_> = expression.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(invalid("Cron 须依次包含分、时、日、月、星期，共 5 段。"));
        }
        let mut cron = Self {
            minute: CronField::parse(fields[0], 0, 59)?,
            hour: CronField::parse(fields[1], 0, 23)?,
            day: CronField::parse(fields[2], 1, 31)?,
            month: CronField::parse(fields[3], 1, 12)?,
            weekday: CronField::parse(fields[4], 0, 7)?,
        };
        if cron.weekday.values.remove(&7) {
            cron.weekday.values.insert(0);
        }
        // With both day fields restricted, cron uses OR; otherwise both must match.
        if (cron.day.wildcard || cron.weekday.wildcard)
            && !cron
                .month
                .values
                .iter()
                .any(|m| cron.day.values.iter().any(|d| *d <= month_days(2000, *m)))
        {
            return Err(invalid("Cron 中的日期不存在，请核对月份与日期。"));
        }
        Ok(cron)
    }

    fn matches_day(&self, day: i64) -> bool {
        let (_, month, date) = civil_date(day);
        let dom = self.day.values.contains(&date);
        let dow = self.weekday.values.contains(&weekday(day));
        self.month.values.contains(&month)
            && if self.day.wildcard || self.weekday.wildcard {
                dom && dow
            } else {
                dom || dow
            }
    }
}

fn month_days(year: i32, month: u8) -> u8 {
    match month {
        2 => {
            if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Gregorian calendar conversion, with day zero at 1970-01-01.
fn civil_date(day: i64) -> (i32, u8, u8) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let date = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (
        (year + i64::from(month <= 2)) as i32,
        month as u8,
        date as u8,
    )
}

fn weekday(day: i64) -> u8 {
    (day + 4).rem_euclid(7) as u8
}

/// SQLite is already a bundled dependency and delegates localtime to the OS.
/// Resolve both sides of a clock change: folds use the earlier occurrence;
/// gaps advance by the offset change, matching the reference local Date model.
trait LocalClock {
    fn offset_seconds(&self, utc_seconds: i64) -> Result<i64, ApiError>;
    fn local_seconds(&self, utc_ms: u64) -> Result<i64, ApiError> {
        if utc_ms > MAX_TIME_MS {
            return Err(invalid("触发时间超出支持范围。"));
        }
        let seconds = (utc_ms / 1000) as i64;
        Ok(seconds + self.offset_seconds(seconds)?)
    }
    fn wall_ms(&self, day: i64, minute: u16) -> Result<Option<u64>, ApiError> {
        let wall = day * 86_400 + i64::from(minute) * 60;
        let mut offsets = BTreeSet::new();
        for delta in [-172_800, 0, 172_800] {
            offsets.insert(self.offset_seconds(wall + delta)?);
        }
        let mut exact = Vec::new();
        let mut shifted = Vec::new();
        for offset in offsets {
            let utc = wall - offset;
            let mapped = utc + self.offset_seconds(utc)?;
            if mapped == wall {
                exact.push(utc);
            } else if mapped > wall {
                shifted.push((mapped, utc));
            }
        }
        let utc = exact
            .into_iter()
            .min()
            .or_else(|| shifted.into_iter().min().map(|(_, utc)| utc));
        Ok(utc
            .filter(|s| *s >= 0 && *s <= (MAX_TIME_MS / 1000) as i64)
            .map(|s| s as u64 * 1000))
    }
}

struct SystemLocalClock(Connection);
impl SystemLocalClock {
    fn new() -> Result<Self, ApiError> {
        Connection::open_in_memory()
            .map(Self)
            .map_err(|_| storage())
    }
}
impl LocalClock for SystemLocalClock {
    fn offset_seconds(&self, seconds: i64) -> Result<i64, ApiError> {
        self.0
            .prepare_cached("SELECT unixepoch(?1, 'unixepoch', 'localtime') - ?1")
            .map_err(|_| storage())?
            .query_row([seconds], |row| row.get(0))
            .map_err(|_| storage())
    }
}

impl AutomationSchedule {
    fn validate(&self) -> Result<(), ApiError> {
        match self {
            Self::Manual => Ok(()),
            Self::Once { run_at_ms } if *run_at_ms <= MAX_TIME_MS => Ok(()),
            Self::Interval { every_minutes } if (5..=10080).contains(every_minutes) => Ok(()),
            Self::Hourly { every_hours } if [1, 2, 3, 4, 6, 8, 12].contains(every_hours) => Ok(()),
            Self::Daily { time } | Self::Weekdays { time } => clock_minutes(time).map(|_| ()),
            Self::Weekly { days, time } if !days.is_empty() && days.iter().all(|day| *day <= 6) => {
                clock_minutes(time).map(|_| ())
            }
            Self::Cron { expression } => Cron::parse(expression).map(|_| ()),
            _ => Err(invalid(
                "计划参数无效：间隔为 5～10080 分钟，小时周期为 1、2、3、4、6、8、12，星期为 0～6。",
            )),
        }
    }

    /// Strictly after `after`; interval callers supply their existing next slot
    /// when catching up so arbitrary intervals keep their original phase.
    fn next_after(&self, after: u64, clock: &impl LocalClock) -> Result<Option<u64>, ApiError> {
        self.validate()?;
        match self {
            Self::Manual => Ok(None),
            Self::Once { run_at_ms } => Ok((*run_at_ms > after).then_some(*run_at_ms)),
            Self::Interval { every_minutes } => after
                .checked_add(u64::from(*every_minutes) * MINUTE_MS)
                .filter(|t| *t <= MAX_TIME_MS)
                .map(Some)
                .ok_or_else(|| invalid("下次触发时间超出支持范围。")),
            _ => self.calendar_slot(after, false, clock),
        }
    }

    fn calendar_slot(
        &self,
        at: u64,
        backwards: bool,
        clock: &impl LocalClock,
    ) -> Result<Option<u64>, ApiError> {
        let first_day = clock.local_seconds(at)?.div_euclid(86_400);
        let cron = match self {
            Self::Cron { expression } => Some(Cron::parse(expression)?),
            _ => None,
        };
        let minutes: Vec<u16> = match self {
            Self::Hourly { every_hours } => (0..24u16)
                .step_by(usize::from(*every_hours))
                .map(|h| h * 60)
                .collect(),
            Self::Daily { time } | Self::Weekdays { time } | Self::Weekly { time, .. } => {
                vec![clock_minutes(time)?]
            }
            Self::Cron { .. } => {
                let c = cron.as_ref().ok_or_else(storage)?;
                c.hour
                    .values
                    .iter()
                    .flat_map(|h| {
                        c.minute
                            .values
                            .iter()
                            .map(move |m| u16::from(*h) * 60 + u16::from(*m))
                    })
                    .collect()
            }
            _ => return Ok(None),
        };
        // Eight years includes the Gregorian 2096 -> 2104 leap-day gap.
        let horizon = if cron.is_some() { 8 * 366 } else { 14 };
        for offset in 0..=horizon {
            let day = first_day + if backwards { -offset } else { offset };
            let (year, _, _) = civil_date(day);
            if !(1969..=9999).contains(&year) {
                break;
            }
            let allowed = match self {
                Self::Weekdays { .. } => (1..=5).contains(&weekday(day)),
                Self::Weekly { days, .. } => days.contains(&weekday(day)),
                _ => cron.as_ref().is_none_or(|c| c.matches_day(day)),
            };
            if !allowed {
                continue;
            }
            let mut best = None;
            for minute in &minutes {
                if let Some(candidate) = clock.wall_ms(day, *minute)? {
                    if backwards && candidate <= at {
                        best = Some(best.map_or(candidate, |old: u64| old.max(candidate)));
                    }
                    if !backwards && candidate > at {
                        best = Some(best.map_or(candidate, |old: u64| old.min(candidate)));
                    }
                }
            }
            if best.is_some() {
                return Ok(best);
            }
        }
        Ok(None)
    }

    fn initial_next(
        &self,
        enabled: bool,
        now: u64,
        clock: &impl LocalClock,
    ) -> Result<Option<u64>, ApiError> {
        if !enabled {
            return Ok(None);
        }
        if let Self::Once { run_at_ms } = self {
            return Ok(Some(*run_at_ms));
        }
        let next = self.next_after(now, clock)?;
        if next.is_none() && !matches!(self, Self::Manual) {
            return Err(invalid("此计划在支持的日期范围内没有下次触发时间。"));
        }
        Ok(next)
    }

    fn due_slots(
        &self,
        first: u64,
        now: u64,
        clock: &impl LocalClock,
    ) -> Result<(u64, Option<u64>), ApiError> {
        match self {
            Self::Once { .. } => Ok((first, None)),
            Self::Interval { every_minutes } => {
                let period = u64::from(*every_minutes) * MINUTE_MS;
                let latest = first + (now - first) / period * period;
                Ok((
                    latest,
                    latest.checked_add(period).filter(|t| *t <= MAX_TIME_MS),
                ))
            }
            _ => Ok((
                self.calendar_slot(now, true, clock)?
                    .unwrap_or(first)
                    .max(first),
                self.next_after(now, clock)?,
            )),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreData {
    items: Vec<AutomationTask>,
    runs: Vec<AutomationRunRecord>,
    /// Active claims survive history eviction. Otherwise 200 skipped ticks
    /// could evict a long-running job and allow another copy to start.
    #[serde(default)]
    active: BTreeMap<String, AutomationRunRecord>,
}

#[derive(Debug, Default)]
struct StoreState {
    data: StoreData,
    dispatching: BTreeSet<String>,
}

#[derive(Debug)]
pub(crate) struct AutomationStore {
    root: PathBuf,
    state: Mutex<StoreState>,
    schedule_hint: Option<Arc<Mutex<Option<ScheduleHint>>>>,
    events: Option<Arc<crate::events::EventBus>>,
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, ApiError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(storage()),
    };
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || !crate::server::single_link(path)
        || meta.len() > MAX_STORE_BYTES
    {
        return Err(storage());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| storage())?
        .take(MAX_STORE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| storage())?;
    if bytes.len() as u64 > MAX_STORE_BYTES {
        return Err(storage());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| storage())
}

fn atomic_store(path: &Path, data: &StoreData) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec(data).map_err(|_| storage())?;
    if bytes.len() as u64 > MAX_STORE_BYTES {
        return Err(invalid(
            "自动化记录已达到 2 MiB 上限，请删除不再使用的任务。",
        ));
    }
    match fs::symlink_metadata(path) {
        Ok(meta)
            if meta.is_file()
                && !meta.file_type().is_symlink()
                && crate::server::single_link(path) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(storage()),
    }
    let temp = path.with_file_name(format!("automations-{}.tmp", fresh_id("")?));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|_| storage())?;
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() || fs::rename(&temp, path).is_err() {
        let _ = fs::remove_file(temp);
        return Err(storage());
    }
    Ok(())
}

impl AutomationStore {
    pub(crate) fn open(root: &Path) -> Result<Self, ApiError> {
        let metadata = fs::symlink_metadata(root).map_err(|_| storage())?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(storage());
        }
        let root = fs::canonicalize(root).map_err(|_| storage())?;
        let mut data: StoreData = read_json(&root.join("automations.json"))?.unwrap_or_default();
        let mut ids = BTreeSet::new();
        for task in &data.items {
            if !ids.insert(&task.id) {
                return Err(storage());
            }
            crate::dto::identity(&task.id).map_err(|_| storage())?;
            AutomationInput::from(task)
                .validate()
                .map_err(|_| storage())?;
            if task.next_run_at_ms.is_some_and(|at| at > MAX_TIME_MS) {
                return Err(storage());
            }
        }
        for (id, run) in &data.active {
            if id != &run.automation_id || run.status != RunStatus::Started {
                return Err(storage());
            }
        }
        for run in &data.runs {
            if run.status == RunStatus::Started {
                data.active
                    .entry(run.automation_id.clone())
                    .or_insert_with(|| run.clone());
            }
        }
        trim_runs(&mut data);
        Ok(Self {
            root,
            state: Mutex::new(StoreState {
                data,
                dispatching: BTreeSet::new(),
            }),
            schedule_hint: None,
            events: None,
        })
    }

    /// Publish while holding `state` so an older pass cannot replace a newer
    /// CRUD/claim result. The timer only reads this small in-memory projection.
    fn refresh_schedule_hint(&self, data: &StoreData) {
        let Some(hint) = &self.schedule_hint else {
            return;
        };
        let mut hint = hint.lock().unwrap_or_else(|error| error.into_inner());
        let generation = hint.map_or(0, |hint| hint.generation.wrapping_add(1));
        *hint = Some(ScheduleHint::from_data(data, generation));
        if let Some(events) = &self.events {
            events.publish(
                "automations",
                String::new(),
                json!({
                    "generation":generation,
                    "unread_count":data.items.iter().filter(|task| task.unread).count(),
                }),
            );
        }
    }

    fn change<T>(
        &self,
        f: impl FnOnce(&mut StoreData) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let mut state = self.state.lock().map_err(|_| storage())?;
        let mut data = state.data.clone();
        let result = f(&mut data)?;
        trim_runs(&mut data);
        atomic_store(&self.root.join("automations.json"), &data)?;
        state.data = data;
        self.refresh_schedule_hint(&state.data);
        Ok(result)
    }

    fn list(&self) -> Result<Value, ApiError> {
        let state = self.state.lock().map_err(|_| storage())?;
        Ok(json!({"items":state.data.items,"runs":state.data.runs}))
    }

    fn create(
        &self,
        mut input: AutomationInput,
        now: u64,
        clock: &impl LocalClock,
    ) -> Result<AutomationTask, ApiError> {
        input.validate()?;
        let task = AutomationTask {
            id: fresh_id("automation-")?,
            next_run_at_ms: input.schedule.initial_next(input.enabled, now, clock)?,
            title: input.title,
            enabled: input.enabled,
            schedule: input.schedule,
            project_id: input.project_id,
            session_mode: input.session_mode,
            reuse_conversation_id: input.reuse_conversation_id,
            team_preset_id: input.team_preset_id,
            coordinator_runtime: input.coordinator_runtime,
            coordinator_model: input.coordinator_model,
            control_mode: input.control_mode,
            prompt: input.prompt,
            last_fired_at_ms: None,
            last_outcome: None,
            unread: false,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.change(|data| {
            data.items.push(task.clone());
            Ok(task)
        })
    }

    fn update(
        &self,
        id: &str,
        patch: Value,
        now: u64,
        clock: &impl LocalClock,
    ) -> Result<AutomationTask, ApiError> {
        let patch = patch
            .as_object()
            .ok_or_else(|| invalid("更新内容须为 JSON 对象。"))?;
        self.change(|data| {
            let task = data
                .items
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(ApiError::not_found)?;
            let mut merged =
                serde_json::to_value(AutomationInput::from(&*task)).map_err(|_| storage())?;
            for (key, value) in patch {
                if merged.get(key).is_none() {
                    return Err(invalid("更新中包含未知字段或只读字段。"));
                }
                merged[key] = value.clone();
            }
            let mut input: AutomationInput =
                serde_json::from_value(merged).map_err(|_| invalid("自动化字段类型无效。"))?;
            input.validate()?;
            if input.schedule != task.schedule || input.enabled != task.enabled {
                task.next_run_at_ms = input.schedule.initial_next(input.enabled, now, clock)?;
            }
            if input.project_id != task.project_id && !patch.contains_key("reuse_conversation_id") {
                input.reuse_conversation_id = None;
            }
            task.title = input.title;
            task.enabled = input.enabled;
            task.schedule = input.schedule;
            task.project_id = input.project_id;
            task.session_mode = input.session_mode;
            task.reuse_conversation_id = input.reuse_conversation_id;
            task.team_preset_id = input.team_preset_id;
            task.coordinator_runtime = input.coordinator_runtime;
            task.coordinator_model = input.coordinator_model;
            task.control_mode = input.control_mode;
            task.prompt = input.prompt;
            task.updated_at_ms = now;
            Ok(task.clone())
        })
    }

    fn claim(
        &self,
        id: &str,
        trigger: Trigger,
        now: u64,
        clock: &impl LocalClock,
    ) -> Result<Option<(AutomationTask, AutomationRunRecord)>, ApiError> {
        let mut state = self.state.lock().map_err(|_| storage())?;
        let mut data = state.data.clone();
        let index = data
            .items
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(ApiError::not_found)?;
        let original = data.items[index].clone();
        if trigger == Trigger::Schedule && matches!(original.schedule, AutomationSchedule::Manual) {
            return Ok(None);
        }
        let mut run = AutomationRunRecord {
            run_id: fresh_id("automation-run-")?,
            automation_id: id.into(),
            trigger,
            status: RunStatus::Started,
            skip_reason: None,
            project_id: original.project_id.clone(),
            conversation_id: None,
            scheduled_for_ms: now,
            started_at_ms: now,
            finished_at_ms: None,
            error: None,
        };
        if trigger == Trigger::Schedule {
            let Some(first) = original.next_run_at_ms.filter(|t| *t <= now) else {
                return Ok(None);
            };
            let (latest, next) = original.schedule.due_slots(first, now, clock)?;
            run.scheduled_for_ms = latest;
            data.items[index].next_run_at_ms = next;
            if latest > first {
                let mut missed = run.clone();
                missed.run_id = fresh_id("automation-missed-")?;
                missed.status = RunStatus::Missed;
                missed.scheduled_for_ms = first;
                missed.finished_at_ms = Some(now);
                data.runs.push(missed);
            }
            if !original.enabled {
                run.status = RunStatus::Skipped;
                run.skip_reason = Some("disabled".into());
                data.items[index].next_run_at_ms = None;
            }
        }
        if matches!(original.schedule, AutomationSchedule::Once { .. }) {
            data.items[index].enabled = false;
            data.items[index].next_run_at_ms = None;
        }
        if run.status == RunStatus::Started && data.active.contains_key(id) {
            run.status = RunStatus::Skipped;
            run.skip_reason = Some("previous_running".into());
        }
        if run.status == RunStatus::Started {
            data.active.insert(id.into(), run.clone());
        } else {
            run.finished_at_ms = Some(now);
        }
        data.items[index].unread = true;
        data.items[index].last_fired_at_ms = Some(now);
        data.items[index].last_outcome = Some(run.status.name().into());
        data.items[index].updated_at_ms = now;
        data.runs.push(run.clone());
        trim_runs(&mut data);
        atomic_store(&self.root.join("automations.json"), &data)?;
        state.data = data;
        self.refresh_schedule_hint(&state.data);
        if run.status == RunStatus::Started {
            state.dispatching.insert(run.run_id.clone());
        }
        Ok(Some((original, run)))
    }

    fn record(&self, run: &AutomationRunRecord, release: bool) -> Result<(), ApiError> {
        self.change(|data| {
            if let Some(old) = data.runs.iter_mut().find(|r| r.run_id == run.run_id) {
                *old = run.clone();
            }
            if run.status == RunStatus::Started {
                data.active.insert(run.automation_id.clone(), run.clone());
            } else if data
                .active
                .get(&run.automation_id)
                .is_some_and(|old| old.run_id == run.run_id)
            {
                data.active.remove(&run.automation_id);
            }
            if let Some(task) = data.items.iter_mut().find(|t| t.id == run.automation_id) {
                // An older completion must not overwrite a newer skip's outcome.
                let latest = data
                    .runs
                    .iter()
                    .rev()
                    .find(|r| r.automation_id == run.automation_id);
                if latest.is_some_and(|r| r.run_id == run.run_id) {
                    task.last_outcome = Some(run.status.name().into());
                }
                task.unread = true;
                task.updated_at_ms = task
                    .updated_at_ms
                    .max(run.finished_at_ms.unwrap_or(run.started_at_ms));
            }
            Ok(())
        })?;
        if release {
            self.state
                .lock()
                .map_err(|_| storage())?
                .dispatching
                .remove(&run.run_id);
        }
        Ok(())
    }
}

fn trim_runs(data: &mut StoreData) {
    let excess = data.runs.len().saturating_sub(MAX_RUNS);
    data.runs.drain(..excess);
}

#[derive(Clone, Copy, Debug)]
struct ScheduleHint {
    generation: u64,
    has_enabled: bool,
    next_due_at_ms: Option<u64>,
    has_active: bool,
}

impl ScheduleHint {
    fn from_data(data: &StoreData, generation: u64) -> Self {
        let mut has_enabled = false;
        let mut next_due_at_ms = None;
        for task in &data.items {
            if task.enabled && !matches!(task.schedule, AutomationSchedule::Manual) {
                has_enabled = true;
                if let Some(at) = task.next_run_at_ms {
                    next_due_at_ms = Some(next_due_at_ms.map_or(at, |next: u64| next.min(at)));
                }
            }
        }
        Self {
            generation,
            has_enabled,
            next_due_at_ms,
            // Once/manual tasks can still have an input receipt to reconcile
            // after their schedule has been disabled or removed.
            has_active: !data.active.is_empty(),
        }
    }

    fn needs_pass(self, now: u64) -> bool {
        self.has_active || (self.has_enabled && self.next_due_at_ms.is_some_and(|due| due <= now))
    }
}

#[derive(Default)]
struct TickState {
    last_check: Option<u64>,
    last_generation: Option<u64>,
    running: bool,
}

#[derive(Default)]
struct Scheduler {
    store: Mutex<Option<Arc<AutomationStore>>>,
    hint: Arc<Mutex<Option<ScheduleHint>>>,
    tick: Mutex<TickState>,
    events: OnceLock<Arc<crate::events::EventBus>>,
    #[cfg(test)]
    worker_spawns: std::sync::atomic::AtomicUsize,
}

struct SchedulerEntry {
    owner: Weak<Mutex<prismlab_collaboration::ProjectRegistry>>,
    scheduler: Arc<Scheduler>,
}
static SCHEDULERS: OnceLock<Mutex<BTreeMap<PathBuf, SchedulerEntry>>> = OnceLock::new();

fn private_root(manager: &Projects) -> Result<PathBuf, ApiError> {
    manager
        .agents
        .resources()
        .map(|c| c.private_root().to_owned())
        .ok_or(ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "automation_config_unavailable",
            message: "自动化需要本机私有配置目录，请等待配置管理就绪或使用配套启动器启动。",
        })
}

fn scheduler(manager: &Projects) -> Result<(PathBuf, Arc<Scheduler>), ApiError> {
    let root = private_root(manager)?;
    let mut entries = SCHEDULERS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| storage())?;
    entries.retain(|_, entry| entry.owner.strong_count() > 0);
    let entry = entries
        .entry(root.clone())
        .or_insert_with(|| SchedulerEntry {
            owner: Arc::downgrade(&manager.registry),
            scheduler: Arc::new(Scheduler::default()),
        });
    entry
        .scheduler
        .events
        .get_or_init(|| manager.agents.events());
    Ok((root, entry.scheduler.clone()))
}

impl Scheduler {
    fn store(&self, root: &Path) -> Result<Arc<AutomationStore>, ApiError> {
        let mut stored = self.store.lock().map_err(|_| storage())?;
        if let Some(store) = &*stored {
            return Ok(store.clone());
        }
        let mut store = AutomationStore::open(root)?;
        store.schedule_hint = Some(self.hint.clone());
        store.events = self.events.get().cloned();
        {
            let state = store.state.lock().map_err(|_| storage())?;
            store.refresh_schedule_hint(&state.data);
        }
        let store = Arc::new(store);
        *stored = Some(store.clone());
        Ok(store)
    }
}

/// Safe from either Tokio or the existing std::thread service timer. Disk I/O,
/// calendar scans and controller locks run on one bounded background pass.
pub(crate) fn tick_due_automations(manager: &Arc<Projects>, now_ms: u64) {
    if manager.is_shutting_down() {
        return;
    }
    let Ok((root, scheduler)) = scheduler(manager) else {
        return;
    };
    let hint = {
        let Ok(hint) = scheduler.hint.try_lock() else {
            return;
        };
        *hint
    };
    if hint.is_some_and(|hint| !hint.needs_pass(now_ms)) {
        return;
    }
    {
        let Ok(mut tick) = scheduler.tick.try_lock() else {
            return;
        };
        if tick.running
            || (tick.last_generation == hint.map(|hint| hint.generation)
                && tick
                    .last_check
                    .is_some_and(|last| now_ms >= last && now_ms - last < 1000)
                // A deadline reached since the previous pass is never delayed
                // by the active-run reconciliation throttle.
                && !hint.is_some_and(|hint| {
                    hint.next_due_at_ms.is_some_and(|due| {
                        due <= now_ms && tick.last_check.is_some_and(|last| due > last)
                    })
                }))
        {
            return;
        }
        tick.running = true;
        tick.last_check = Some(now_ms);
        tick.last_generation = hint.map(|hint| hint.generation);
    }
    let weak = Arc::downgrade(manager);
    let worker = scheduler.clone();
    let spawned = std::thread::Builder::new()
        .name("prismlab-automations".into())
        .spawn(move || {
            struct Reset(Arc<Scheduler>);
            impl Drop for Reset {
                fn drop(&mut self) {
                    if let Ok(mut tick) = self.0.tick.lock() {
                        tick.running = false;
                    }
                }
            }
            let _reset = Reset(worker.clone());
            let Some(manager) = weak.upgrade() else {
                return;
            };
            let result = worker
                .store(&root)
                .and_then(|store| scheduler_pass(&manager, &store, now_ms));
            if let Err(error) = result {
                eprintln!("PrismLab automation scheduler: {}", error.code);
            }
        });
    if spawned.is_err()
        && let Ok(mut tick) = scheduler.tick.lock()
    {
        tick.running = false;
    }
    #[cfg(test)]
    if spawned.is_ok() {
        scheduler
            .worker_spawns
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// True only after the first scheduler load and with no run receipt or deadline
/// needing a pass before the service's 250 ms idle sleep ends.
pub(crate) fn scheduler_idle(manager: &Arc<Projects>, now_ms: u64) -> bool {
    let Ok((_, scheduler)) = scheduler(manager) else {
        return true;
    };
    let Ok(tick) = scheduler.tick.try_lock() else {
        return false;
    };
    if tick.running {
        return false;
    }
    drop(tick);
    scheduler
        .hint
        .try_lock()
        .is_ok_and(|hint| hint.is_some_and(|hint| !hint.needs_pass(now_ms.saturating_add(250))))
}

fn scheduler_pass(
    manager: &Arc<Projects>,
    store: &AutomationStore,
    now: u64,
) -> Result<(), ApiError> {
    reconcile(manager, store, now)?;
    let due: Vec<_> = store
        .state
        .lock()
        .map_err(|_| storage())?
        .data
        .items
        .iter()
        .filter(|task| task.enabled && task.next_run_at_ms.is_some_and(|at| at <= now))
        .map(|task| task.id.clone())
        .collect();
    if due.is_empty() {
        return Ok(());
    }
    let clock = SystemLocalClock::new()?;
    for id in due {
        if manager.is_shutting_down() {
            break;
        }
        match store.claim(&id, Trigger::Schedule, now, &clock) {
            Ok(Some((task, run))) if run.status == RunStatus::Started => {
                execute_claim(manager, store, &task, run)?;
            }
            Ok(_) => {}
            Err(error) if error.status == StatusCode::NOT_FOUND => {} // deleted between snapshot and claim
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Only persisted facts concerning this run's input can settle it. For closed
/// conversations use a read-only connection; inspecting history never resumes a
/// native session or creates a missing store.
fn observe_run(
    manager: &Projects,
    run: &AutomationRunRecord,
) -> Result<Option<(RunStatus, Option<&'static str>)>, ApiError> {
    let (Some(project), Some(conversation)) = (&run.project_id, &run.conversation_id) else {
        return Ok(Some((
            RunStatus::Failed,
            Some("服务在准备对话时中断；本次输入未自动重放。"),
        )));
    };
    let opened = match manager.opened_conversation(project, conversation) {
        Ok(opened) => opened,
        Err(error) if error.status == StatusCode::NOT_FOUND => {
            return Ok(Some((RunStatus::Failed, Some("运行所属项目已移除。"))));
        }
        Err(error) => return Err(error),
    };
    if let Some(state) = opened {
        let owner = state.owned.lock().map_err(|_| storage())?;
        let message = match owner.conversation.message(&run.run_id) {
            Ok(message) => Some(message),
            Err(CollaborationError::NotFound) => None,
            Err(e) => return Err(e.into()),
        };
        let turn = message
            .as_ref()
            .and_then(|m| m.turn_id.as_ref())
            .map(|id| owner.conversation.turn(id))
            .transpose()?;
        return Ok(observed_outcome(
            message.as_ref(),
            turn.as_ref(),
            !owner.conversation.active_turns()?.is_empty(),
            true,
        ));
    }
    let registration = match manager
        .registry
        .lock()
        .map_err(|_| storage())?
        .project(project)
    {
        Ok(registration) => registration,
        Err(CollaborationError::NotFound) => {
            return Ok(Some((RunStatus::Failed, Some("运行所属项目已移除。"))));
        }
        Err(e) => return Err(e.into()),
    };
    crate::dto::identity(conversation).map_err(|_| storage())?;
    let directory = if conversation == DEFAULT_CONVERSATION {
        registration.private_state
    } else {
        registration
            .private_state
            .join("conversations")
            .join(conversation)
    };
    let path = directory.join("collaboration.sqlite");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some((
                RunStatus::Failed,
                Some("运行所属对话已移除或未完成创建。"),
            )));
        }
        Ok(meta)
            if meta.is_file()
                && !meta.file_type().is_symlink()
                && crate::server::single_link(&path) => {}
        _ => return Err(storage()),
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| storage())?;
    db.busy_timeout(std::time::Duration::from_millis(200))
        .map_err(|_| storage())?;
    let stored_project: String = db
        .query_row(
            "SELECT project FROM lab_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .map_err(|_| storage())?;
    if stored_project != *project {
        return Err(storage());
    }
    let message: Option<String> = db
        .query_row(
            "SELECT record FROM messages WHERE id=?1",
            [&run.run_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| storage())?;
    let message: Option<ChatMessage> = message
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(|_| storage())?;
    let turn: Option<ChatTurn> = if let Some(id) = message.as_ref().and_then(|m| m.turn_id.as_ref())
    {
        let record: Option<String> = db
            .query_row("SELECT record FROM turns WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|_| storage())?;
        record
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|_| storage())?
    } else {
        None
    };
    Ok(observed_outcome(
        message.as_ref(),
        turn.as_ref(),
        false,
        false,
    ))
}

fn observed_outcome(
    message: Option<&ChatMessage>,
    turn: Option<&ChatTurn>,
    active: bool,
    opened: bool,
) -> Option<(RunStatus, Option<&'static str>)> {
    if active {
        return None;
    }
    if let Some(turn) = turn {
        match turn.state {
            TurnState::Completed => return Some((RunStatus::Completed, None)),
            TurnState::Failed
            | TurnState::Interrupted
            | TurnState::Abandoned
            | TurnState::Reconcile => {
                return Some((
                    RunStatus::Failed,
                    Some("本次输入对应的轮次失败、被中断或需要核对。"),
                ));
            }
            // A closed controller's persisted active turn must first be
            // reconciled by the existing session-recovery owner.
            _ => return None,
        }
    }
    match message.map(|m| m.delivery) {
        Some(
            MessageDelivery::Queued
            | MessageDelivery::Writing
            | MessageDelivery::Accepted
            | MessageDelivery::Processed,
        ) if opened => None,
        // A closed conversation may still own a queued input. Keep its claim
        // until a receipt settles it; never duplicate it in a new conversation.
        Some(MessageDelivery::Queued) => None,
        Some(_) => Some((RunStatus::Failed, Some("输入回执异常，需在原对话核对。"))),
        None => Some((
            RunStatus::Failed,
            Some("服务在投递前中断；本次输入未自动重放。"),
        )),
    }
}

fn reconcile(manager: &Projects, store: &AutomationStore, now: u64) -> Result<(), ApiError> {
    let active: Vec<_> = {
        let state = store.state.lock().map_err(|_| storage())?;
        state
            .data
            .active
            .values()
            .filter(|r| !state.dispatching.contains(&r.run_id))
            .cloned()
            .collect()
    };
    for mut run in active {
        let observed = match observe_run(manager, &run) {
            Ok(observed) => observed,
            Err(error) => {
                // Keep this run's claim; one unavailable store must not stop
                // scheduling independent automations in other conversations.
                eprintln!("PrismLab automation reconciliation: {}", error.code);
                continue;
            }
        };
        if let Some((status, error)) = observed {
            run.status = status;
            run.error = error.map(str::to_owned);
            run.finished_at_ms = (status != RunStatus::AwaitingApproval).then_some(now);
            store.record(&run, true)?;
        }
    }
    Ok(())
}

fn target_conversation(
    manager: &Projects,
    task: &AutomationTask,
    run: &AutomationRunRecord,
) -> Result<(String, String), ApiError> {
    let mut registry = manager.registry.lock().map_err(|_| storage())?;
    let registration = if let Some(id) = &task.project_id {
        registry.ensure_project_openable(id)?;
        registry.project(id)?
    } else {
        // The same scratch location and registration mechanism as open_scratch.
        let root = fs::canonicalize(registry.private_root().parent().ok_or_else(storage)?)
            .map_err(|_| storage())?;
        let path = root.join("scratch-workspace");
        fs::create_dir_all(&path).map_err(|_| storage())?;
        let meta = fs::symlink_metadata(&path).map_err(|_| storage())?;
        if !meta.is_dir()
            || meta.file_type().is_symlink()
            || fs::canonicalize(&path).map_err(|_| storage())? != path
        {
            return Err(storage());
        }
        registry.register(&format!("{}-scratch", run.run_id), &path, "独立对话")?
    };
    if !registration.workspace.is_dir() {
        return Err(ApiError::not_found());
    }
    if task.session_mode == SessionMode::ReuseConversation
        && let Some(id) = &task.reuse_conversation_id
    {
        let deleted = id == DEFAULT_CONVERSATION
            && crate::conversations::Flags::read(&registration)?.deleted_default;
        if !deleted {
            match registry.conversation(&registration.project_id, id) {
                Ok(existing) => return Ok((existing.project_id, existing.conversation_id)),
                Err(CollaborationError::NotFound) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    let local = SystemLocalClock::new()?.local_seconds(run.started_at_ms)?;
    let (_, month, day) = civil_date(local.div_euclid(86_400));
    let minute = local.rem_euclid(86_400) / 60;
    let title = format!(
        "{} · {month:02}-{day:02} {:02}:{:02}",
        task.title,
        minute / 60,
        minute % 60
    );
    let conversation =
        registry.create_conversation(&registration.project_id, &run.run_id, &title)?;
    Ok((conversation.project_id, conversation.conversation_id))
}

#[derive(Default, Deserialize)]
struct PresetSnapshot {
    #[serde(default)]
    mode: crate::agent_config::TeamPreferenceMode,
    #[serde(default)]
    members: BTreeMap<String, crate::agent_config::TeamMemberPreference>,
    coordinator_runtime: Option<String>,
    coordinator_model: Option<String>,
    parallel_limit: Option<u8>,
}

fn preset_snapshot(root: &Path, id: Option<&str>) -> Result<Option<PresetSnapshot>, ApiError> {
    let Some(id) = id else {
        return Ok(None);
    };
    let Some(document) = read_json::<Value>(&root.join("team-presets.json"))? else {
        return Ok(None);
    };
    // Ignore unrelated fields/new metadata, but validate a selected snapshot.
    let items = document
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(storage)?;
    let Some(value) = items
        .iter()
        .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
    else {
        return Ok(None);
    };
    let snapshot: PresetSnapshot = serde_json::from_value(value.clone()).map_err(|_| storage())?;
    if snapshot
        .parallel_limit
        .is_some_and(|n| !(1..=32).contains(&n))
        || snapshot
            .coordinator_runtime
            .as_ref()
            .is_some_and(|r| AgentRuntime::parse(r).is_none())
        || snapshot
            .coordinator_model
            .as_ref()
            .is_some_and(|m| m.trim().is_empty() || m.chars().count() > 200)
    {
        return Err(storage());
    }
    Ok(Some(snapshot))
}

fn configure_owner(
    owner: &mut ProjectController,
    manager: &Projects,
    task: &AutomationTask,
    run: &AutomationRunRecord,
    root: &Path,
) -> Result<bool, ApiError> {
    let preset = preset_snapshot(root, task.team_preset_id.as_deref())?;
    if let Some(preset) = &preset {
        crate::agent_config::write_team_preferences_in(
            owner.private_state(),
            crate::agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
            crate::agent_config::TeamPreferences {
                mode: preset.mode,
                members: preset.members.clone(),
            },
        )?;
        if let Some(limit) = preset.parallel_limit {
            owner.set_parallel_limit(&format!("{}-parallel", run.run_id), Some(limit))?;
        }
    }
    crate::team::assemble_team(owner, &manager.agents, &format!("{}-team", run.run_id))?;
    let state = owner.state()?;
    let runtime = task.coordinator_runtime.as_deref().or_else(|| {
        preset
            .as_ref()
            .and_then(|p| p.coordinator_runtime.as_deref())
    });
    let model = task
        .coordinator_model
        .as_ref()
        .or_else(|| preset.as_ref().and_then(|p| p.coordinator_model.as_ref()));
    let selected = if let Some(runtime) = runtime {
        if let Some(instance) = state
            .instances
            .values()
            .find(|i| i.runtime.as_str() == runtime && owner.can_coordinate(i))
        {
            Some(instance.clone())
        } else {
            let entry = manager
                .agents
                .entry(runtime)
                .ok_or_else(|| invalid("指定的主控尚未登记在 Agent 目录中。"))?;
            let profile =
                crate::team::default_profile_any(&manager.agents, entry).ok_or(ApiError {
                    status: StatusCode::CONFLICT,
                    code: "automation_runtime_unavailable",
                    message: "指定主控当前不可用，请在 Agent 设置中检查本机配置。",
                })?;
            Some(owner.put_instance(
                &format!("{}-instance", run.run_id),
                0,
                AgentInstance {
                    instance_id: format!("auto-{runtime}"),
                    version: 0,
                    label: entry.display_name.clone(),
                    runtime: AgentRuntime::parse(runtime).ok_or_else(ApiError::invalid)?,
                    model: model.cloned(),
                    role_description: None,
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    profile: Some(profile),
                },
            )?)
        }
    } else {
        state
            .coordinator
            .as_ref()
            .and_then(|c| state.instances.get(&c.instance_id))
            .cloned()
            .or_else(|| {
                state
                    .instances
                    .values()
                    .find(|i| owner.can_coordinate(i))
                    .cloned()
            })
    };
    let Some(mut selected) = selected else {
        let current = owner.state()?;
        owner.configure_without_coordinator(
            &format!("{}-mode", run.run_id),
            current.version,
            current.executor_ids,
            task.control_mode,
        )?;
        return Ok(false);
    };
    if let Some(model) = model
        && selected.model.as_ref() != Some(model)
    {
        selected.model = Some(model.clone());
        selected =
            owner.put_instance(&format!("{}-model", run.run_id), selected.version, selected)?;
    }
    let current = owner.state()?;
    let profile = manager
        .agents
        .entry(selected.runtime.as_str())
        .and_then(|e| crate::team::default_profile_any(&manager.agents, e));
    let command = format!("{}-coordinator", run.run_id);
    let version = owner.prepare_coordinator_profile(
        &command,
        current.version,
        &selected.instance_id,
        profile,
        crate::team::default_profile_stale(&manager.agents, &selected),
    )?;
    // Re-selecting an unchanged coordinator clears its registered session in
    // select_coordinator. Keep that identity so reuse means native reuse too.
    let configured = owner.state()?;
    if configured.mode == task.control_mode
        && configured
            .coordinator
            .as_ref()
            .is_some_and(|c| c.instance_id == selected.instance_id)
    {
        return Ok(true);
    }
    // The automation's explicit control_mode wins over preset recommendations.
    owner.select_coordinator(
        &command,
        version,
        &selected.instance_id,
        current.executor_ids,
        task.control_mode,
    )?;
    Ok(true)
}

fn approval_notice(
    owner: &mut ProjectController,
    task: &AutomationTask,
    run: &AutomationRunRecord,
    reason: &str,
) -> Result<(), ApiError> {
    owner.conversation.append(ChatMessage {
        id: format!("{}-approval", run.run_id),
        sequence: 0,
        author: MessageAuthor::Lab,
        instance_id: None,
        task_id: None,
        run_id: None,
        kind: MessageKind::Status,
        text: format!(
            "自动化「{}」待批准：{}\n\n{}",
            task.title, reason, task.prompt
        ),
        delivery: MessageDelivery::Processed,
        turn_id: None,
        recipient: None,
        source_outbox: None,
        target_run: None,
    })?;
    Ok(())
}

fn execute_claim(
    manager: &Arc<Projects>,
    store: &AutomationStore,
    task: &AutomationTask,
    mut run: AutomationRunRecord,
) -> Result<AutomationRunRecord, ApiError> {
    // Always clear the in-process preparation flag, including persistence errors.
    struct DispatchGuard<'a>(&'a AutomationStore, String);
    impl Drop for DispatchGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut s) = self.0.state.lock() {
                s.dispatching.remove(&self.1);
            }
        }
    }
    let _guard = DispatchGuard(store, run.run_id.clone());
    let target = target_conversation(manager, task, &run);
    let (project, conversation) = match target {
        Ok(target) => target,
        Err(error) => {
            run.status = RunStatus::Skipped;
            run.skip_reason = Some("project_unavailable".into());
            run.error = Some(error.message.into());
            run.finished_at_ms = Some(now_ms());
            store.record(&run, true)?;
            return Ok(run);
        }
    };
    run.project_id = Some(project.clone());
    run.conversation_id = Some(conversation.clone());
    // Persist the exact target before opening a controller or queueing input.
    store.record(&run, false)?;
    if task.session_mode == SessionMode::ReuseConversation {
        store.change(|data| {
            if let Some(current) = data.items.iter_mut().find(|t| t.id == task.id)
                && current.project_id == task.project_id
                && current.session_mode == task.session_mode
                && current.reuse_conversation_id == task.reuse_conversation_id
            {
                current.reuse_conversation_id = Some(conversation.clone());
            }
            Ok(())
        })?;
    }
    let state = match manager.open_conversation(&project, &conversation) {
        Ok(state) => state,
        Err(error) => {
            run.status = RunStatus::Skipped;
            run.skip_reason = Some("project_unavailable".into());
            run.error = Some(error.message.into());
            run.finished_at_ms = Some(now_ms());
            store.record(&run, true)?;
            return Ok(run);
        }
    };
    let result: Result<(), ApiError> = (|| {
        let mut owner = state.owned.lock().map_err(|_| storage())?;
        if manager.is_shutting_down() {
            return Err(ApiError::busy());
        }
        let disabled = {
            let state = store.state.lock().map_err(|_| storage())?;
            state
                .data
                .items
                .iter()
                .find(|t| t.id == task.id)
                .is_none_or(|current| {
                    run.trigger == Trigger::Schedule
                        && !current.enabled
                        && !matches!(task.schedule, AutomationSchedule::Once { .. })
                })
        };
        if disabled {
            run.status = RunStatus::Skipped;
            run.skip_reason = Some("disabled".into());
            run.finished_at_ms = Some(now_ms());
            return Ok(());
        }
        // Reusing a busy conversation must never switch its coordinator/mode.
        if !owner.conversation.active_turns()?.is_empty() {
            run.status = RunStatus::Skipped;
            run.skip_reason = Some("previous_running".into());
            run.finished_at_ms = Some(now_ms());
            return Ok(());
        }
        let current = owner.state()?;
        if current.control == LabControl::Paused {
            approval_notice(
                &mut owner,
                task,
                &run,
                "对话已暂停，请在原对话恢复并确认本次提示词。",
            )?;
            run.status = RunStatus::AwaitingApproval;
            return Ok(());
        }
        let configured = configure_owner(&mut owner, manager, task, &run, &store.root)?;
        if task.control_mode == ControlMode::Fine || !configured {
            approval_notice(
                &mut owner,
                task,
                &run,
                if configured {
                    "请在此对话确认并发送以下提示词。"
                } else {
                    "请先选择主控，再确认并发送以下提示词。"
                },
            )?;
            run.status = RunStatus::AwaitingApproval;
            return Ok(());
        }
        let current = owner.state()?;
        if !current.authorization.native_config
            || !current.authorization.model_calls
            || current.authorization.turns_exhausted()
        {
            approval_notice(&mut owner, task, &run, "本对话的授权或轮次预算需要确认。")?;
            run.status = RunStatus::AwaitingApproval;
            return Ok(());
        }
        owner.send(&run.run_id, current.version, &task.prompt)?;
        // Projects::tick starts the queued turn under its ordinary budget,
        // admission, native approval and shutdown gates.
        Ok(())
    })();
    if let Err(error) = result {
        run.status = RunStatus::Failed;
        run.error = Some(error.message.into());
        run.finished_at_ms = Some(now_ms());
    }
    store.record(&run, true)?;
    Ok(run)
}

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/automations", get(list).post(create))
        .route("/api/v1/automations/{id}", put(update).delete(remove))
        .route("/api/v1/automations/{id}/toggle", post(toggle))
        .route("/api/v1/automations/{id}/run", post(run_now))
        .route("/api/v1/automations/{id}/mark-read", post(mark_read))
        .layer(DefaultBodyLimit::max(MAX_STORE_BYTES as usize))
}

async fn operation<T: Send + 'static>(
    manager: Arc<Projects>,
    f: impl FnOnce(&Arc<Projects>, &AutomationStore) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(move || {
        let (root, scheduler) = scheduler(&manager)?;
        let store = scheduler.store(&root)?;
        f(&manager, &store)
    })
    .await
    .map_err(|_| storage())?
}

fn body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body.map(|Json(v)| v)
        .map_err(|_| invalid("请求须为字段类型正确的 JSON，计划参数不可包含未知字段。"))
}

async fn list(State(manager): State<Arc<Projects>>) -> Result<Json<Value>, ApiError> {
    operation(manager, |_, store| store.list().map(Json)).await
}
async fn create(
    State(manager): State<Arc<Projects>>,
    input: Result<Json<AutomationInput>, JsonRejection>,
) -> Result<Json<AutomationTask>, ApiError> {
    let input = body(input)?;
    operation(manager, move |_, store| {
        store
            .create(input, now_ms(), &SystemLocalClock::new()?)
            .map(Json)
    })
    .await
}
async fn update(
    State(manager): State<Arc<Projects>>,
    RoutePath(id): RoutePath<String>,
    patch: Result<Json<Value>, JsonRejection>,
) -> Result<Json<AutomationTask>, ApiError> {
    let patch = body(patch)?;
    operation(manager, move |_, store| {
        store
            .update(&id, patch, now_ms(), &SystemLocalClock::new()?)
            .map(Json)
    })
    .await
}
async fn remove(
    State(manager): State<Arc<Projects>>,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    operation(manager, move |_, store| {
        store.change(|data| {
            let index = data
                .items
                .iter()
                .position(|t| t.id == id)
                .ok_or_else(ApiError::not_found)?;
            data.items.remove(index);
            // Retain run evidence; deletion stops future scheduling, not live work.
            Ok(Json(json!({"deleted":true,"id":id})))
        })
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toggle {
    enabled: bool,
}
async fn toggle(
    State(manager): State<Arc<Projects>>,
    RoutePath(id): RoutePath<String>,
    input: Result<Json<Toggle>, JsonRejection>,
) -> Result<Json<AutomationTask>, ApiError> {
    let input = body(input)?;
    operation(manager, move |_, store| {
        store
            .update(
                &id,
                json!({"enabled":input.enabled}),
                now_ms(),
                &SystemLocalClock::new()?,
            )
            .map(Json)
    })
    .await
}
async fn mark_read(
    State(manager): State<Arc<Projects>>,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    operation(manager, move |_, store| {
        store.change(|data| {
            let task = data
                .items
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(ApiError::not_found)?;
            task.unread = false;
            task.updated_at_ms = now_ms();
            Ok(Json(json!({"id":id,"unread":false})))
        })
    })
    .await
}
async fn run_now(
    State(manager): State<Arc<Projects>>,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    operation(manager, move |manager, store| {
        if manager.is_shutting_down() {
            return Err(ApiError::busy());
        }
        let now = now_ms();
        reconcile(manager, store, now)?;
        let (task, mut run) = store
            .claim(&id, Trigger::Manual, now, &SystemLocalClock::new()?)?
            .ok_or_else(ApiError::not_found)?;
        if run.status == RunStatus::Started {
            run = execute_claim(manager, store, &task, run)?;
        }
        let state = store.state.lock().map_err(|_| storage())?;
        let task = state
            .data
            .items
            .iter()
            .find(|t| t.id == id)
            .cloned()
            .unwrap_or(task);
        Ok(Json(json!({"automation":task,"run":run})))
    })
    .await
}

#[cfg(test)]
#[path = "tests/automations_http.rs"]
mod tests;

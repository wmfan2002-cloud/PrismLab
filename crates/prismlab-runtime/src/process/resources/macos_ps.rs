//! Read-only CPU and resident-memory observations for one owned macOS process group.
//! `ps` is called with a fixed field list; command lines, environments and other
//! process metadata are never captured or returned.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use super::{
    MAX_PROCESS_ROWS, OwnedProcessView, ProcessResourceReading, ProcessResourceRow,
    ProcessResourceState,
};
use crate::process::{ProcessSpec, capture_output};

const SAMPLE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MIN_CPU_INTERVAL: Duration = Duration::from_millis(500);
const MAX_CPU_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Identity {
    pid: u32,
    started_at: String,
}

#[derive(Clone, Copy)]
struct CpuCounter {
    seconds: f64,
    sampled_at: Instant,
}

#[derive(Default)]
pub(super) struct History {
    root: Option<Identity>,
    counters: BTreeMap<Identity, CpuCounter>,
}

struct ProcessRow {
    identity: Identity,
    parent_pid: Option<u32>,
    cpu_seconds: f64,
    memory_bytes: u64,
}

fn cpu_seconds(raw: &str) -> Option<f64> {
    let (days, clock) = if let Some((days, clock)) = raw.split_once('-') {
        (days.parse::<f64>().ok()?, clock)
    } else {
        (0.0, raw)
    };
    let parts = clock.split(':').collect::<Vec<_>>();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [minutes, seconds] => (
            0.0,
            minutes.parse::<f64>().ok()?,
            seconds.parse::<f64>().ok()?,
        ),
        [hours, minutes, seconds] => (
            hours.parse::<f64>().ok()?,
            minutes.parse::<f64>().ok()?,
            seconds.parse::<f64>().ok()?,
        ),
        _ => return None,
    };
    let total = days * 86_400.0 + hours * 3_600.0 + minutes * 60.0 + seconds;
    total.is_finite().then_some(total)
}

fn read_group(root_pid: u32) -> Result<(Vec<ProcessRow>, usize), ProcessResourceState> {
    let spec = ProcessSpec::new("/bin/ps", "/")
        .clear_environment()
        .env("LC_ALL", "C")
        .arg("-axo")
        .arg("pid=,ppid=,pgid=,lstart=,time=,rss=");
    let output = capture_output(spec, SAMPLE_TIMEOUT, MAX_OUTPUT_BYTES)
        .map_err(|_| ProcessResourceState::Unavailable)?;
    if !output.exit.success {
        return Err(ProcessResourceState::Unavailable);
    }

    let mut rows = Vec::new();
    let mut uncertain = 0;
    for line in output.stdout.split(|byte| *byte == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let mut fields = line.split_whitespace();
        let Some(pid) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        let Some(parent_pid) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        let Some(group_id) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        if group_id != root_pid {
            continue;
        }

        // Darwin `lstart` has five locale-stable fields with LC_ALL=C. Keeping
        // it beside the PID prevents a later sample from using a recycled PID's
        // CPU counter as if it belonged to the original process.
        let start_fields = fields.by_ref().take(5).collect::<Vec<_>>();
        let Some(cpu) = fields.next().and_then(cpu_seconds) else {
            uncertain += 1;
            continue;
        };
        let Some(memory_kib) = fields.next().and_then(|value| value.parse::<u64>().ok()) else {
            uncertain += 1;
            continue;
        };
        if start_fields.len() != 5 {
            uncertain += 1;
            continue;
        }
        let memory_bytes = match memory_kib.checked_mul(1024) {
            Some(value) => value,
            None => {
                uncertain += 1;
                continue;
            }
        };
        rows.push(ProcessRow {
            identity: Identity {
                pid,
                started_at: start_fields.join(" "),
            },
            parent_pid: (pid != root_pid).then_some(parent_pid),
            cpu_seconds: cpu,
            memory_bytes,
        });
    }
    Ok((rows, uncertain))
}

#[cfg(test)]
mod tests {
    use super::cpu_seconds;

    #[test]
    fn parses_darwin_ps_cpu_clock_formats() {
        assert_eq!(cpu_seconds("01:02"), Some(62.0));
        assert_eq!(cpu_seconds("01:02:03.5"), Some(3_723.5));
        assert_eq!(cpu_seconds("1-02:03:04.25"), Some(93_784.25));
        assert_eq!(cpu_seconds("invalid"), None);
        assert_eq!(cpu_seconds("1:2:3:4"), None);
        assert_eq!(cpu_seconds("NaN:00"), None);
    }
}

pub(super) fn sample(view: &OwnedProcessView, history: &mut History) -> ProcessResourceReading {
    let (mut members, mut uncertain) = match read_group(view.owner.pid) {
        Ok(result) => result,
        Err(state) => return ProcessResourceReading::empty(state),
    };
    let Some(root_row) = members
        .iter()
        .find(|row| row.identity.pid == view.owner.pid)
    else {
        return ProcessResourceReading::empty(ProcessResourceState::NotObserved);
    };
    if history
        .root
        .as_ref()
        .is_some_and(|previous| previous != &root_row.identity)
    {
        return ProcessResourceReading::empty(ProcessResourceState::IdentityUnavailable);
    }
    let root = root_row.identity.clone();
    history.root = Some(root.clone());

    let sampled_at = Instant::now();
    let mut next_counters = BTreeMap::new();
    let mut rows = Vec::with_capacity(members.len());
    let mut cpu_intervals = Vec::with_capacity(members.len());
    let mut cpu_total = 0.0;
    let mut cpu_complete = true;
    let mut memory_total = 0_u64;
    let mut memory_complete = true;

    for member in members.drain(..) {
        let cpu = history.counters.get(&member.identity).and_then(|previous| {
            let elapsed = sampled_at.saturating_duration_since(previous.sampled_at);
            let consumed = member.cpu_seconds - previous.seconds;
            if !(MIN_CPU_INTERVAL..=MAX_CPU_INTERVAL).contains(&elapsed)
                || !consumed.is_finite()
                || consumed < 0.0
            {
                return None;
            }
            Some((consumed / elapsed.as_secs_f64() * 100.0, elapsed))
        });
        if let Some((percent, interval)) = cpu {
            if percent.is_finite() && percent >= 0.0 {
                cpu_total += percent;
                cpu_intervals.push(interval);
            } else {
                cpu_complete = false;
            }
        } else {
            cpu_complete = false;
        }
        memory_total = match memory_total.checked_add(member.memory_bytes) {
            Some(total) => total,
            None => {
                memory_complete = false;
                memory_total
            }
        };
        next_counters.insert(
            member.identity.clone(),
            CpuCounter {
                seconds: member.cpu_seconds,
                sampled_at,
            },
        );
        rows.push(ProcessResourceRow {
            pid: member.identity.pid,
            parent_pid: member.parent_pid,
            root: member.identity == root,
            cpu_percent: cpu.map(|(percent, _)| percent),
            cpu_interval_ms: cpu.map(|(_, interval)| interval.as_millis() as u64),
            memory_bytes: Some(member.memory_bytes),
        });
    }
    history.counters = next_counters;

    let state = if uncertain > 0 {
        ProcessResourceState::Partial
    } else {
        ProcessResourceState::Observed
    };
    let process_count = rows.len();
    let list_truncated = process_count > MAX_PROCESS_ROWS;
    rows.sort_by_key(|row| (!row.root, row.pid));
    rows.truncate(MAX_PROCESS_ROWS);
    let cpu_percent = (cpu_complete && !cpu_intervals.is_empty()).then_some(cpu_total);
    let sample_interval_ms = cpu_percent.and_then(|_| {
        cpu_intervals
            .iter()
            .map(|interval| interval.as_millis() as u64)
            .min()
    });

    // `ps` is a point-in-time list, so this source does not expose a kernel
    // accounting total. It only reports entries observed in the owned group.
    if process_count == 0 {
        uncertain = 1;
    }
    ProcessResourceReading {
        source: "macos_process_group_ps",
        state: if uncertain > 0 {
            ProcessResourceState::Partial
        } else {
            state
        },
        observed_at_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64),
        cpu_percent,
        memory_bytes: (memory_complete && uncertain == 0).then_some(memory_total),
        sample_interval_ms,
        process_count,
        uncertain_process_count: uncertain,
        list_truncated,
        processes: rows,
    }
}

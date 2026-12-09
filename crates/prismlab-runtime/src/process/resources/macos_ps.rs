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

enum ParsedRow {
    Ignore,
    Uncertain,
    Row(ProcessRow),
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
    if days < 0.0 || hours < 0.0 || minutes < 0.0 || seconds < 0.0 {
        return None;
    }
    let total = days * 86_400.0 + hours * 3_600.0 + minutes * 60.0 + seconds;
    total.is_finite().then_some(total)
}

fn parse_ps_row(line: &str, root_pid: u32) -> ParsedRow {
    let mut fields = line.split_whitespace();
    let Some(pid) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
        return ParsedRow::Ignore;
    };
    let Some(parent_pid) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
        return ParsedRow::Ignore;
    };
    let Some(group_id) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
        return ParsedRow::Ignore;
    };
    if group_id != root_pid {
        return ParsedRow::Ignore;
    }
    let Some(state) = fields.next() else {
        return ParsedRow::Uncertain;
    };
    if state.starts_with('Z') {
        return ParsedRow::Ignore;
    }

    // Parse `rss` and `time` from the right so `lstart` keeps whatever
    // locale-stable tokens appear in the middle without brittle field counts.
    // Keeping `lstart` beside the PID prevents a later sample from using a
    // recycled PID's CPU counter as if it belonged to the original process.
    let Some(memory_kib) = fields
        .next_back()
        .and_then(|value| value.parse::<u64>().ok())
    else {
        return ParsedRow::Uncertain;
    };
    let Some(cpu) = fields.next_back().and_then(cpu_seconds) else {
        return ParsedRow::Uncertain;
    };
    let start_fields = fields.collect::<Vec<_>>();
    if start_fields.is_empty() {
        return ParsedRow::Uncertain;
    }
    let Some(memory_bytes) = memory_kib.checked_mul(1024) else {
        return ParsedRow::Uncertain;
    };
    ParsedRow::Row(ProcessRow {
        identity: Identity {
            pid,
            started_at: start_fields.join(" "),
        },
        parent_pid: (pid != root_pid).then_some(parent_pid),
        cpu_seconds: cpu,
        memory_bytes,
    })
}

fn parse_group_output(stdout: &[u8], root_pid: u32) -> (Vec<ProcessRow>, usize) {
    let mut rows = Vec::new();
    let mut uncertain = 0;
    for line in stdout.split(|byte| *byte == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        match parse_ps_row(line, root_pid) {
            ParsedRow::Ignore => {}
            ParsedRow::Uncertain => uncertain += 1,
            ParsedRow::Row(row) => rows.push(row),
        }
    }
    (rows, uncertain)
}

fn read_group(root_pid: u32) -> Result<(Vec<ProcessRow>, usize), ProcessResourceState> {
    let spec = ProcessSpec::new("/bin/ps", "/")
        .clear_environment()
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .arg("-axo")
        .arg("pid=,ppid=,pgid=,state=,lstart=,time=,rss=");
    let output = capture_output(spec, SAMPLE_TIMEOUT, MAX_OUTPUT_BYTES)
        .map_err(|_| ProcessResourceState::Unavailable)?;
    if !output.exit.success {
        return Err(ProcessResourceState::Unavailable);
    }
    Ok(parse_group_output(&output.stdout, root_pid))
}

fn build_reading(
    root_pid: u32,
    mut members: Vec<ProcessRow>,
    uncertain: usize,
    history: &mut History,
    sampled_at: Instant,
) -> ProcessResourceReading {
    let Some(root_row) = members.iter().find(|row| row.identity.pid == root_pid) else {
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

    let mut next_counters = BTreeMap::new();
    let mut rows = Vec::with_capacity(members.len());
    let mut cpu_intervals = Vec::with_capacity(members.len());
    let mut cpu_total = 0.0;
    let mut cpu_complete = true;
    let mut memory_total = 0_u64;
    let mut memory_complete = true;

    for member in members.drain(..) {
        let (cpu, next_counter) = match history.counters.get(&member.identity) {
            Some(previous) => {
                let elapsed = sampled_at.saturating_duration_since(previous.sampled_at);
                let consumed = member.cpu_seconds - previous.seconds;
                if elapsed < MIN_CPU_INTERVAL && member.cpu_seconds >= previous.seconds {
                    // Preserve the existing baseline across rapid polls so
                    // sub-interval sampling never starves CPU observations.
                    (None, *previous)
                } else {
                    let cpu = if (MIN_CPU_INTERVAL..=MAX_CPU_INTERVAL).contains(&elapsed)
                        && consumed.is_finite()
                        && consumed >= 0.0
                    {
                        let percent = consumed / elapsed.as_secs_f64() * 100.0;
                        (percent.is_finite() && percent >= 0.0).then_some((percent, elapsed))
                    } else {
                        None
                    };
                    (
                        cpu,
                        CpuCounter {
                            seconds: member.cpu_seconds,
                            sampled_at,
                        },
                    )
                }
            }
            None => (
                None,
                CpuCounter {
                    seconds: member.cpu_seconds,
                    sampled_at,
                },
            ),
        };
        if let Some((percent, interval)) = cpu {
            cpu_total += percent;
            cpu_intervals.push(interval);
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
        next_counters.insert(member.identity.clone(), next_counter);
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
    let cpu_percent = (cpu_complete
        && uncertain == 0
        && !cpu_intervals.is_empty()
        && cpu_total.is_finite())
    .then_some(cpu_total);
    let sample_interval_ms = cpu_percent.and_then(|_| {
        cpu_intervals
            .iter()
            .map(|interval| interval.as_millis() as u64)
            .min()
    });

    // `ps` is a point-in-time list, so this source does not expose a kernel
    // accounting total. It only reports entries observed in the owned group.
    ProcessResourceReading {
        source: "macos_process_group_ps",
        state,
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

pub(super) fn sample(view: &OwnedProcessView, history: &mut History) -> ProcessResourceReading {
    let (members, uncertain) = match read_group(view.owner.pid) {
        Ok(result) => result,
        Err(state) => return ProcessResourceReading::empty(state),
    };
    build_reading(view.owner.pid, members, uncertain, history, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_darwin_ps_cpu_clock_formats() {
        assert_eq!(cpu_seconds("01:02"), Some(62.0));
        assert_eq!(cpu_seconds("01:02:03.5"), Some(3_723.5));
        assert_eq!(cpu_seconds("1-02:03:04.25"), Some(93_784.25));
        assert_eq!(cpu_seconds("invalid"), None);
        assert_eq!(cpu_seconds("1:2:3:4"), None);
        assert_eq!(cpu_seconds("NaN:00"), None);
        assert_eq!(cpu_seconds("inf:00"), None);
        assert_eq!(cpu_seconds("01:-02"), None);
        assert_eq!(cpu_seconds("1-01:-02"), None);
        assert_eq!(cpu_seconds("0--01:02"), None);
        assert_eq!(cpu_seconds("-01:02"), None);
        assert_eq!(cpu_seconds("-1-02:03:04"), None);
        assert_eq!(cpu_seconds("1--02:03:04"), None);
    }

    #[test]
    fn parses_group_rows_skips_zombies_and_counts_malformed_rows() {
        let output = concat!(
            "  100     1   100 S+   Mon Dec  9 07:00:00 2026   0:01.25  2048\n",
            "  101   100   100 S    2026-12-09 07:00:01 UTC    0:00.50  1024\n",
            "  102   100   100 Z    -                          0:00.00     0\n",
            "  103   100   100 Z+   -                          0:00.00     0\n",
            "  200     1   200 Ss   Mon Dec  9 06:00:00 2026   1:23.45 54321\n",
        );
        let (rows, uncertain) = parse_group_output(output.as_bytes(), 100);
        assert_eq!(uncertain, 0);
        assert_eq!(rows.len(), 2);

        assert_eq!(rows[0].identity.pid, 100);
        assert_eq!(rows[0].identity.started_at, "Mon Dec 9 07:00:00 2026");
        assert_eq!(rows[0].parent_pid, None);
        assert_eq!(rows[0].cpu_seconds, 1.25);
        assert_eq!(rows[0].memory_bytes, 2048 * 1024);

        assert_eq!(rows[1].identity.pid, 101);
        assert_eq!(rows[1].identity.started_at, "2026-12-09 07:00:01 UTC");
        assert_eq!(rows[1].parent_pid, Some(100));
        assert_eq!(rows[1].cpu_seconds, 0.5);
        assert_eq!(rows[1].memory_bytes, 1024 * 1024);

        let malformed = concat!(
            "  104   100   100 S    0:00.10  512\n",
            "  105   100   100 S    Mon Dec  9 07:00:02 2026   1-01:-02  512\n",
            "  106   100   100 S    Mon Dec  9 07:00:02 2026   0:00.10  nope\n",
            "  107   100   100 S    Mon Dec  9 07:00:02 2026   0:00.10  18446744073709551615\n",
            "  108   100   100\n",
        );
        let (bad_rows, bad_uncertain) = parse_group_output(malformed.as_bytes(), 100);
        assert!(bad_rows.is_empty());
        assert_eq!(bad_uncertain, 5);

        let zombie_root = b"  100     1   100 Z    -  0:00.00  0\n";
        let (zombie_rows, zombie_uncertain) = parse_group_output(zombie_root, 100);
        assert!(zombie_rows.is_empty());
        assert_eq!(zombie_uncertain, 0);
        let mut history = History::default();
        let reading = build_reading(
            100,
            zombie_rows,
            zombie_uncertain,
            &mut history,
            Instant::now(),
        );
        assert_eq!(reading.state, ProcessResourceState::NotObserved);
    }

    #[test]
    fn rapid_polling_under_min_interval_retains_cpu_baseline_and_gates_partial_cpu() {
        let identity = Identity {
            pid: 100,
            started_at: "Mon Dec 9 07:00:00 2026".into(),
        };
        let make_row = |cpu_seconds| ProcessRow {
            identity: identity.clone(),
            parent_pid: None,
            cpu_seconds,
            memory_bytes: 4096 * 1024,
        };
        let mut history = History::default();
        let t0 = Instant::now();

        let first = build_reading(100, vec![make_row(1.0)], 0, &mut history, t0);
        assert_eq!(first.state, ProcessResourceState::Observed);
        assert_eq!(first.cpu_percent, None);
        assert_eq!(first.memory_bytes, Some(4096 * 1024));
        assert_eq!(history.counters[&identity].sampled_at, t0);

        let rapid_1 = build_reading(
            100,
            vec![make_row(1.125)],
            0,
            &mut history,
            t0 + Duration::from_millis(250),
        );
        assert_eq!(rapid_1.state, ProcessResourceState::Observed);
        assert_eq!(rapid_1.cpu_percent, None);
        assert_eq!(history.counters[&identity].sampled_at, t0);
        assert_eq!(history.counters[&identity].seconds, 1.0);

        let rapid_2 = build_reading(
            100,
            vec![make_row(1.2)],
            0,
            &mut history,
            t0 + Duration::from_millis(450),
        );
        assert_eq!(rapid_2.cpu_percent, None);
        assert_eq!(history.counters[&identity].sampled_at, t0);
        assert_eq!(history.counters[&identity].seconds, 1.0);

        let t500 = t0 + Duration::from_millis(500);
        let ready = build_reading(100, vec![make_row(1.25)], 0, &mut history, t500);
        assert_eq!(ready.state, ProcessResourceState::Observed);
        assert!((ready.cpu_percent.unwrap() - 50.0).abs() < 1e-9);
        assert_eq!(ready.sample_interval_ms, Some(500));
        assert_eq!(history.counters[&identity].sampled_at, t500);
        assert_eq!(history.counters[&identity].seconds, 1.25);

        let t1000 = t0 + Duration::from_millis(1000);
        let partial = build_reading(100, vec![make_row(1.375)], 1, &mut history, t1000);
        assert_eq!(partial.state, ProcessResourceState::Partial);
        assert_eq!(partial.cpu_percent, None);
        assert_eq!(partial.sample_interval_ms, None);
        assert_eq!(partial.memory_bytes, None);
        assert_eq!(partial.uncertain_process_count, 1);
        assert!((partial.processes[0].cpu_percent.unwrap() - 25.0).abs() < 1e-9);

        let t1200 = t0 + Duration::from_millis(1200);
        let regressed = build_reading(100, vec![make_row(0.5)], 0, &mut history, t1200);
        assert_eq!(regressed.cpu_percent, None);
        assert_eq!(history.counters[&identity].sampled_at, t1200);
        assert_eq!(history.counters[&identity].seconds, 0.5);
    }
}

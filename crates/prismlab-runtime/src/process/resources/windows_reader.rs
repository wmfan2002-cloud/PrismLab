//! Fixed, hidden .NET reader. Job membership supplies ownership independently
//! of parent PIDs. Property failures return null, not sysinfo's cached values.

use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::{Duration, Instant},
};

use super::{
    MAX_PROCESS_ROWS, OwnedProcessView, ProcessResourceReading, ProcessResourceRow,
    ProcessResourceState,
};
use crate::process::{ProcessSpec, capture_output};

const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const MIN_CPU_INTERVAL: f64 = 0.2;
const MAX_CPU_INTERVAL: f64 = 30.0;
const DOTNET_UNIX_EPOCH_TICKS: u64 = 621_355_968_000_000_000;

// Only backend-issued numeric PIDs are input. Each property has its own
// success path. Exit and precise birth are rechecked on the same Process.
const READER: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding
$items = [System.Collections.Generic.List[object]]::new()
foreach ($entry in $env:PRISMLAB_RESOURCE_PIDS.Split(',')) {
    [uint32]$id = 0
    if (-not [uint32]::TryParse($entry, [ref]$id) -or $id -eq 0 -or $id -gt [int]::MaxValue) { continue }
    $row = [ordered]@{ pid=$id; state='unknown'; birth_ticks=$null; cpu_ticks=$null; cpu_sample_ticks=$null; memory_bytes=$null }
    $process = $null
    try {
        $process = [System.Diagnostics.Process]::GetProcessById([int]$id)
        $process.Refresh()
        if ($process.HasExited) { $row.state = 'ended' }
        else {
            try { $row.birth_ticks = $process.StartTime.ToUniversalTime().Ticks } catch {}
            try { $row.cpu_ticks = $process.TotalProcessorTime.Ticks; $row.cpu_sample_ticks = [System.Diagnostics.Stopwatch]::GetTimestamp() } catch {}
            try { $row.memory_bytes = $process.WorkingSet64 } catch {}
            $process.Refresh()
            if ($process.HasExited) { $row.state = 'ended' }
            elseif ($null -eq $row.birth_ticks -or $process.StartTime.ToUniversalTime().Ticks -ne $row.birth_ticks) { $row.state = 'unknown' }
            else { $row.state = 'alive' }
        }
    } catch [System.ArgumentException] { $row.state = 'missing' }
      catch { $row.state = 'unknown' }
      finally { if ($null -ne $process) { $process.Dispose() } }
    $items.Add([pscustomobject]$row)
}
[pscustomobject]@{ frequency=[System.Diagnostics.Stopwatch]::Frequency; observed_at_ticks=[DateTime]::UtcNow.Ticks; items=@($items.ToArray()) } | ConvertTo-Json -Depth 4 -Compress
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Birth {
    pid: u32,
    ticks: u64,
}
#[derive(Clone, Copy)]
struct CpuCounter {
    cpu: u64,
    sample: u64,
    frequency: u64,
}

#[derive(Default)]
pub(super) struct History {
    root: Option<Birth>,
    counters: BTreeMap<Birth, CpuCounter>,
    cached: Option<(Instant, u32, ProcessResourceReading)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadBatch {
    frequency: u64,
    observed_at_ticks: u64,
    items: Vec<ReadProcess>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadProcess {
    pid: u32,
    state: String,
    birth_ticks: Option<u64>,
    cpu_ticks: Option<u64>,
    cpu_sample_ticks: Option<u64>,
    memory_bytes: Option<u64>,
}

impl ReadProcess {
    fn birth(&self) -> Option<Birth> {
        (self.state == "alive")
            .then_some(self.birth_ticks)
            .flatten()
            .filter(|ticks| *ticks >= DOTNET_UNIX_EPOCH_TICKS)
            .map(|ticks| Birth {
                pid: self.pid,
                ticks,
            })
    }
    fn counter(&self, frequency: u64) -> Option<CpuCounter> {
        if frequency == 0 {
            return None;
        }
        Some(CpuCounter {
            cpu: self.cpu_ticks?,
            sample: self.cpu_sample_ticks?,
            frequency,
        })
    }
}

fn members(job: &win32job::Job) -> Result<(BTreeSet<u32>, u32), ProcessResourceState> {
    let before = job
        .query_basic_and_io_accounting_info()
        .map_err(|_| ProcessResourceState::Unavailable)?;
    let ids = job
        .query_process_id_list()
        .map_err(|_| ProcessResourceState::Unavailable)?;
    let after = job
        .query_basic_and_io_accounting_info()
        .map_err(|_| ProcessResourceState::Unavailable)?;
    if ids.len() > 1024 {
        return Err(ProcessResourceState::Unavailable);
    }
    // The PID and accounting APIs are separate reads. Bracket the list with
    // accounting so a new member cannot hide between the last counter and
    // list query, even when an exited PID is reused inside this same Job.
    if before.total_processes != after.total_processes
        || before.active_processes as usize != ids.len()
        || after.active_processes as usize != ids.len()
    {
        return Err(ProcessResourceState::Partial);
    }
    let ids = ids
        .into_iter()
        .map(u32::try_from)
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|_| ProcessResourceState::Unavailable)?;
    Ok((ids, after.total_processes))
}

fn read_processes(ids: &BTreeSet<u32>) -> Option<ReadBatch> {
    let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR"))?;
    let directory = PathBuf::from(&root);
    let executable = directory.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let spec = ProcessSpec::new(executable, &directory)
        .clear_environment()
        .env("SystemRoot", &root)
        .env("WINDIR", &root)
        .env(
            "PRISMLAB_RESOURCE_PIDS",
            ids.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
        )
        .arg("-NoLogo")
        .arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-Command")
        .arg(READER);
    let output = capture_output(spec, Duration::from_secs(3), 512 * 1024).ok()?;
    if !output.exit.success {
        return None;
    }
    let batch: ReadBatch = serde_json::from_slice(&output.stdout).ok()?;
    if batch.items.len() != ids.len() || batch.items.iter().any(|row| !ids.contains(&row.pid)) {
        return None;
    }
    let unique = batch
        .items
        .iter()
        .map(|row| row.pid)
        .collect::<BTreeSet<_>>();
    (unique.len() == batch.items.len()).then_some(batch)
}

pub(super) fn sample(view: &OwnedProcessView, history: &mut History) -> ProcessResourceReading {
    let Some(job) = view.owner.job.as_ref() else {
        return ProcessResourceReading::empty(ProcessResourceState::Unavailable);
    };
    let (before, started_before) = match members(job) {
        Ok(members) => members,
        Err(state) => return ProcessResourceReading::empty(state),
    };
    if !before.contains(&view.owner.pid) {
        return ProcessResourceReading::empty(ProcessResourceState::NotObserved);
    }
    if let Some((read_at, total_started, reading)) = &history.cached
        && read_at.elapsed() < REFRESH_INTERVAL
        && *total_started == started_before
        && before == reading.processes.iter().map(|row| row.pid).collect()
        && !reading.list_truncated
    {
        return reading.clone();
    }
    let Some(batch) = read_processes(&before) else {
        return ProcessResourceReading::empty(ProcessResourceState::Unavailable);
    };
    let (after, started_after) = match members(job) {
        Ok(members) => members,
        Err(state) => return ProcessResourceReading::empty(state),
    };
    let reads = batch
        .items
        .iter()
        .map(|row| (row.pid, row))
        .collect::<BTreeMap<_, _>>();
    let Some(root) = reads.get(&view.owner.pid).and_then(|row| row.birth()) else {
        return ProcessResourceReading::empty(ProcessResourceState::IdentityUnavailable);
    };
    if history.root.is_some_and(|previous| previous != root) {
        return ProcessResourceReading::empty(ProcessResourceState::IdentityUnavailable);
    }
    history.root = Some(root);
    // A process entered then exited during the read can leave equal PID
    // sets. Job's monotonic total-started counter closes that hidden race.
    let stable = before == after && started_before == started_after;
    let mut uncertain = before
        .symmetric_difference(&after)
        .copied()
        .collect::<BTreeSet<_>>();
    let mut rows = Vec::new();
    let mut counters = BTreeMap::new();
    let mut failed_read = false;
    for pid in before.intersection(&after) {
        let row = reads[pid];
        let Some(birth) = row.birth() else {
            uncertain.insert(*pid);
            continue;
        };
        // This exact PID belonged to our Job before and after the read; the
        // kernel, not a possibly reused parent PID, supplies its ownership.
        if !stable {
            uncertain.insert(*pid);
            continue;
        }
        let counter = row.counter(batch.frequency);
        failed_read |= counter.is_none() || row.memory_bytes.is_none();
        let previous = history.counters.get(&birth).copied();
        let cpu = previous.zip(counter).and_then(|(previous, current)| {
            if previous.frequency != current.frequency
                || current.sample <= previous.sample
                || current.cpu < previous.cpu
            {
                return None;
            }
            let seconds = (current.sample - previous.sample) as f64 / current.frequency as f64;
            if !(MIN_CPU_INTERVAL..=MAX_CPU_INTERVAL).contains(&seconds) {
                return None;
            }
            let percent = (current.cpu - previous.cpu) as f64 / 10_000_000.0 / seconds * 100.0;
            (percent.is_finite() && percent >= 0.0).then_some((percent, (seconds * 1000.0) as u64))
        });
        rows.push(ProcessResourceRow {
            pid: birth.pid,
            parent_pid: None,
            root: birth == root,
            cpu_percent: cpu.map(|value| value.0),
            cpu_interval_ms: cpu.map(|value| value.1),
            memory_bytes: row.memory_bytes,
        });
        if let Some(counter) = counter {
            counters.insert(birth, counter);
        }
    }
    history.counters = counters;
    let incomplete = !stable || !uncertain.is_empty() || failed_read;
    let cpu_percent = (!incomplete)
        .then(|| {
            rows.iter()
                .try_fold(0.0, |sum, row| row.cpu_percent.map(|cpu| sum + cpu))
        })
        .flatten();
    let memory_bytes = (!incomplete)
        .then(|| {
            rows.iter().try_fold(0_u64, |sum, row| {
                row.memory_bytes.and_then(|memory| sum.checked_add(memory))
            })
        })
        .flatten();
    let interval_ms = cpu_percent.and(rows.iter().filter_map(|row| row.cpu_interval_ms).min());
    rows.sort_by_key(|row| (!row.root, row.pid));
    let process_count = rows.len();
    let list_truncated = process_count > MAX_PROCESS_ROWS;
    rows.truncate(MAX_PROCESS_ROWS);
    let reading = ProcessResourceReading {
        source: "windows_job_dotnet",
        state: if incomplete {
            ProcessResourceState::Partial
        } else {
            ProcessResourceState::Observed
        },
        observed_at_ms: batch
            .observed_at_ticks
            .checked_sub(DOTNET_UNIX_EPOCH_TICKS)
            .map(|ticks| ticks / 10_000),
        cpu_percent,
        memory_bytes,
        sample_interval_ms: interval_ms,
        process_count,
        uncertain_process_count: uncertain.len(),
        list_truncated,
        processes: rows,
    };
    history.cached = Some((Instant::now(), started_after, reading.clone()));
    reading
}

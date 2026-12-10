//! Measurement tools behind the hidden `bench` command.
//!
//! How often to read the session list is a trade between cost and lag, and
//! both depend on the machine and on how the sessions behave. These tools
//! put numbers on that trade:
//!
//! - `costs` times each source on its own.
//! - `record` reads everything once a second and logs what it saw.
//! - `replay` runs a recording through the real [`Scheduler`] under several
//!   schedules and reports how many reads each needed and how late each
//!   would have shown a status change.
//!
//! A recording holds session ids and so must never be committed. The
//! reports print counts and timings only.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::model::AgentEntry;
use crate::poller::{
    Collector, PollReason, Schedule, Scheduler, AGENTS_TIMEOUT, PORTS_TIMEOUT, TICK,
};
use crate::sources::agents::Source;
use crate::sources::ports;
use crate::sources::procs::{ProcessTable, ProcessTree};

/// CPU time used so far by this process or by its finished children.
fn cpu_seconds(who: libc::c_int) -> f64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `getrusage` only writes into the struct it is given, and the
    // struct is read only after the call reports success.
    let usage = unsafe {
        if libc::getrusage(who, usage.as_mut_ptr()) != 0 {
            return 0.0;
        }
        usage.assume_init()
    };
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1_000_000.0;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

/// CPU time of this process plus its finished children. Reading the session
/// list runs the agent CLI as a child, which is where most of the cost is.
fn cpu_with_children() -> f64 {
    cpu_seconds(libc::RUSAGE_SELF) + cpu_seconds(libc::RUSAGE_CHILDREN)
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    match sorted.len() {
        0 => 0.0,
        n if n % 2 == 1 => sorted[n / 2],
        n => (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0,
    }
}

fn ms(seconds: f64) -> String {
    format!("{:.2} ms", seconds * 1_000.0)
}

/// Time each source on its own. `ports` is where listening ports are read
/// from; `None` skips that line.
pub fn costs(
    agents: Source,
    status_dir: Option<PathBuf>,
    ports: Option<ports::Source>,
    rounds: usize,
) -> String {
    let rounds = rounds.max(1);
    let mut out = String::new();
    // Two samples closer than this give no CPU figure, so the dashboard
    // never takes them; the measurement keeps the same spacing.
    let spacing = Duration::from_millis(300);

    // Reading the session list.
    let mut list_cpu = Vec::new();
    let mut list_wall = Vec::new();
    let mut failures = 0;
    for _ in 0..rounds.min(10) {
        let (cpu, wall) = (cpu_with_children(), Instant::now());
        if agents.read(AGENTS_TIMEOUT).is_err() {
            failures += 1;
        }
        list_cpu.push(cpu_with_children() - cpu);
        list_wall.push(wall.elapsed().as_secs_f64());
    }
    let _ = writeln!(
        out,
        "session list read:     {} CPU, {} wall (mean of {}, {} failed)",
        ms(mean(&list_cpu)),
        ms(mean(&list_wall)),
        list_cpu.len(),
        failures
    );

    // One tick of the cheap local sources, as the dashboard runs it.
    let mut collector = Collector::new(agents, status_dir);
    let _ = collector.poll_agents();
    let pids: Vec<u32> = collector.entries().iter().filter_map(|e| e.pid).collect();
    collector.sample_local();
    let mut tick_cpu = Vec::new();
    let mut tick_wall = Vec::new();
    let mut snapshot_cpu = Vec::new();
    for _ in 0..rounds {
        thread::sleep(spacing);
        let (cpu, wall) = (cpu_seconds(libc::RUSAGE_SELF), Instant::now());
        collector.sample_local();
        tick_cpu.push(cpu_seconds(libc::RUSAGE_SELF) - cpu);
        tick_wall.push(wall.elapsed().as_secs_f64());

        let cpu = cpu_seconds(libc::RUSAGE_SELF);
        let snapshot = collector.snapshot();
        snapshot_cpu.push(cpu_seconds(libc::RUSAGE_SELF) - cpu);
        drop(snapshot);
    }
    let _ = writeln!(
        out,
        "local tick:            {} CPU, {} wall (payload folder + {} session processes, mean of {})",
        ms(mean(&tick_cpu)),
        ms(mean(&tick_wall)),
        pids.len(),
        rounds
    );
    let _ = writeln!(
        out,
        "building the snapshot: {} CPU ({} payloads loaded)",
        ms(mean(&snapshot_cpu)),
        collector.payloads()
    );

    // The process table on its own, both ways of asking.
    match ProcessTable::new() {
        Err(error) => {
            let _ = writeln!(out, "process table:         unavailable ({error})");
        }
        Ok(mut table) => {
            table.sample(&pids);
            let mut some_cpu = Vec::new();
            for _ in 0..rounds {
                thread::sleep(spacing);
                let cpu = cpu_seconds(libc::RUSAGE_SELF);
                table.sample(&pids);
                some_cpu.push(cpu_seconds(libc::RUSAGE_SELF) - cpu);
            }
            let _ = writeln!(
                out,
                "process table, ours:   {} CPU ({} session processes, mean of {})",
                ms(mean(&some_cpu)),
                pids.len(),
                rounds
            );

            let mut count = table.sample_all();
            let mut all_cpu = Vec::new();
            for _ in 0..rounds {
                thread::sleep(spacing);
                let cpu = cpu_seconds(libc::RUSAGE_SELF);
                count = table.sample_all();
                all_cpu.push(cpu_seconds(libc::RUSAGE_SELF) - cpu);
            }
            let _ = writeln!(
                out,
                "process table, all:    {} CPU ({} processes, mean of {})",
                ms(mean(&all_cpu)),
                count,
                rounds
            );
        }
    }

    // The whole process tree, as walked after each read of the session list.
    match ProcessTree::new() {
        Err(error) => {
            let _ = writeln!(out, "process tree sample:   unavailable ({error})");
        }
        Ok(mut tree) => {
            let mut tree_cpu = Vec::new();
            let mut tree_wall = Vec::new();
            let mut count = 0;
            for _ in 0..rounds {
                let (cpu, wall) = (cpu_seconds(libc::RUSAGE_SELF), Instant::now());
                count = tree.sample(&pids).processes;
                tree_cpu.push(cpu_seconds(libc::RUSAGE_SELF) - cpu);
                tree_wall.push(wall.elapsed().as_secs_f64());
            }
            let _ = writeln!(
                out,
                "process tree sample:   {} CPU, {} wall ({} processes, mean of {})",
                ms(mean(&tree_cpu)),
                ms(mean(&tree_wall)),
                count,
                rounds
            );
        }
    }

    // Listening ports, which starts `lsof`.
    if let Some(source) = ports {
        let mut ports_cpu = Vec::new();
        let mut ports_wall = Vec::new();
        let mut failures = 0;
        let mut count = 0;
        for _ in 0..rounds.min(10) {
            let (cpu, wall) = (cpu_with_children(), Instant::now());
            match source.read(PORTS_TIMEOUT) {
                Ok(listeners) => count = listeners.len(),
                Err(_) => failures += 1,
            }
            ports_cpu.push(cpu_with_children() - cpu);
            ports_wall.push(wall.elapsed().as_secs_f64());
        }
        let _ = writeln!(
            out,
            "ports read:            {} CPU, {} wall ({} listeners, mean of {}, {} failed)",
            ms(mean(&ports_cpu)),
            ms(mean(&ports_wall)),
            count,
            ports_cpu.len(),
            failures
        );
    }
    out
}

/// What one session looked like at one tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Seen {
    pid: Option<u32>,
    status: String,
}

/// Everything observed at one tick of a recording.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Tick {
    /// Seconds since the recording started.
    t: f64,
    /// The session list as read at this tick, keyed by session id.
    sessions: BTreeMap<String, Seen>,
    /// Local signals seen just before that read.
    changed: Vec<String>,
    switched: Vec<u32>,
    exited: Vec<u32>,
    poll_ok: bool,
    /// CPU spent reading the session list, child included.
    poll_cpu: f64,
    poll_wall: f64,
    /// CPU spent sampling the local sources.
    local_cpu: f64,
}

fn key(entry: &AgentEntry) -> String {
    entry
        .session_id
        .clone()
        .or_else(|| entry.pid.map(|pid| format!("pid-{pid}")))
        .unwrap_or_else(|| "unidentified".to_string())
}

fn status_word(entry: &AgentEntry) -> String {
    let status = entry.status.as_deref().unwrap_or("none");
    match entry.waiting_for.as_deref() {
        Some(what) => format!("{status}: {what}"),
        None => status.to_string(),
    }
}

/// Read every source once a second for `seconds` and log each tick to
/// `out` as one JSON object per line. This is the ground truth that
/// [`replay`] measures schedules against.
pub fn record(
    agents: Source,
    status_dir: Option<PathBuf>,
    seconds: u64,
    out: &Path,
) -> io::Result<String> {
    let mut file = BufWriter::new(File::create(out)?);
    let mut collector = Collector::new(agents, status_dir);
    let started = Instant::now();
    let mut ticks = 0u64;

    for second in 0..seconds {
        if let Some(wait) = (TICK * second as u32).checked_sub(started.elapsed()) {
            thread::sleep(wait);
        }
        let t = started.elapsed().as_secs_f64();

        // Local signals first, then the read: a schedule that reacts to a
        // signal reads straight after noticing it, and sees this.
        let cpu = cpu_seconds(libc::RUSAGE_SELF);
        let signals = collector.sample_local();
        let local_cpu = cpu_seconds(libc::RUSAGE_SELF) - cpu;

        let (cpu, wall) = (cpu_with_children(), Instant::now());
        let poll_ok = collector.poll_agents().is_ok();
        let poll_cpu = cpu_with_children() - cpu;
        let poll_wall = wall.elapsed().as_secs_f64();

        let tick = Tick {
            t,
            sessions: collector
                .entries()
                .iter()
                .map(|entry| {
                    (
                        key(entry),
                        Seen {
                            pid: entry.pid,
                            status: status_word(entry),
                        },
                    )
                })
                .collect(),
            changed: signals.changed_sessions,
            switched: signals.switched_pids,
            exited: signals.exited_pids,
            poll_ok,
            poll_cpu,
            poll_wall,
            local_cpu,
        };
        serde_json::to_writer(&mut file, &tick)?;
        file.write_all(b"\n")?;
        file.flush()?;
        ticks += 1;
    }

    Ok(format!(
        "recorded {ticks} ticks over {:.0} s\n",
        started.elapsed().as_secs_f64()
    ))
}

/// A status change in the ground truth.
struct Change {
    tick: usize,
    key: String,
    from: Option<String>,
    to: Option<String>,
}

fn changes(ticks: &[Tick]) -> Vec<Change> {
    let mut found = Vec::new();
    for i in 1..ticks.len() {
        let (before, after) = (&ticks[i - 1].sessions, &ticks[i].sessions);
        let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        for key in keys {
            let from = before.get(key).map(|s| s.status.clone());
            let to = after.get(key).map(|s| s.status.clone());
            if from != to {
                found.push(Change {
                    tick: i,
                    key: key.clone(),
                    from,
                    to,
                });
            }
        }
    }
    found
}

/// What one schedule would have done with a recording.
struct Run {
    name: &'static str,
    polls: usize,
    trigger_polls: usize,
    /// Seconds from each change to the read that showed it.
    lags: Vec<f64>,
    /// Changes that were undone before any read could show them.
    missed: usize,
}

/// The whole second a tick belongs to. Ticks are a second apart by design;
/// using the nominal time keeps timer jitter from shifting a schedule.
fn nominal(tick: &Tick) -> Duration {
    Duration::from_secs(tick.t.round().max(0.0) as u64)
}

fn simulate(name: &'static str, schedule: Schedule, ticks: &[Tick], changes: &[Change]) -> Run {
    let mut scheduler = Scheduler::new(schedule);
    let mut known_pids: HashSet<u32> = HashSet::new();
    let mut polled_at: Vec<usize> = Vec::new();
    let mut trigger_polls = 0;

    for (i, tick) in ticks.iter().enumerate() {
        // A payload change is visible for any session; process signals only
        // for sessions the last read told this schedule about.
        let fired = !tick.changed.is_empty()
            || tick.switched.iter().any(|pid| known_pids.contains(pid))
            || tick.exited.iter().any(|pid| known_pids.contains(pid));
        if fired {
            scheduler.note_trigger();
        }
        let now = nominal(tick);
        if let Some(reason) = scheduler.due(now) {
            scheduler.polled(now);
            known_pids = tick.sessions.values().filter_map(|s| s.pid).collect();
            polled_at.push(i);
            if reason == PollReason::Trigger {
                trigger_polls += 1;
            }
        }
    }

    let mut lags = Vec::new();
    let mut missed = 0;
    for change in changes {
        let Some(&read) = polled_at.iter().find(|&&i| i >= change.tick) else {
            continue; // the recording ended first
        };
        let shown = ticks[read]
            .sessions
            .get(&change.key)
            .map(|s| s.status.clone());
        if shown == change.to {
            lags.push((nominal(&ticks[read]) - nominal(&ticks[change.tick])).as_secs_f64());
        } else {
            missed += 1;
        }
    }

    Run {
        name,
        polls: polled_at.len(),
        trigger_polls,
        lags,
        missed,
    }
}

/// Run a recording through each schedule and report reads, cost and lag.
pub fn replay(path: &Path) -> io::Result<String> {
    let mut ticks: Vec<Tick> = Vec::new();
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        ticks.push(
            serde_json::from_str(&line)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
        );
    }
    let (Some(first), Some(last)) = (ticks.first(), ticks.last()) else {
        return Ok("the recording is empty\n".to_string());
    };
    let span = (last.t - first.t).max(1.0);

    let changes = changes(&ticks);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "recording: {} ticks over {:.0} s, {} to {} sessions",
        ticks.len(),
        span,
        ticks.iter().map(|t| t.sessions.len()).min().unwrap_or(0),
        ticks.iter().map(|t| t.sessions.len()).max().unwrap_or(0),
    );

    let good: Vec<&Tick> = ticks.iter().filter(|t| t.poll_ok).collect();
    let poll_cpu = mean(&good.iter().map(|t| t.poll_cpu).collect::<Vec<_>>());
    let poll_wall = mean(&good.iter().map(|t| t.poll_wall).collect::<Vec<_>>());
    let local_cpu = mean(&ticks.iter().map(|t| t.local_cpu).collect::<Vec<_>>());
    let _ = writeln!(
        out,
        "one session list read: {} CPU, {} wall ({} of {} reads failed)",
        ms(poll_cpu),
        ms(poll_wall),
        ticks.len() - good.len(),
        ticks.len()
    );
    let _ = writeln!(out, "one local tick:        {} CPU", ms(local_cpu));
    let _ = writeln!(
        out,
        "ticks with a signal:   payload changed {}, activity switched {}, process exited {}",
        ticks.iter().filter(|t| !t.changed.is_empty()).count(),
        ticks.iter().filter(|t| !t.switched.is_empty()).count(),
        ticks.iter().filter(|t| !t.exited.is_empty()).count(),
    );

    // Sessions are numbered rather than named, so a report can be shared.
    let mut numbers: HashMap<&str, usize> = HashMap::new();
    for change in &changes {
        let next = numbers.len() + 1;
        numbers.entry(change.key.as_str()).or_insert(next);
    }
    let _ = writeln!(
        out,
        "status changes:        {} across {} sessions (timed to the nearest second)",
        changes.len(),
        numbers.len()
    );

    let runs = [
        simulate(
            "fixed 10 s",
            Schedule::Fixed {
                every: Duration::from_secs(10),
            },
            &ticks,
            &changes,
        ),
        simulate(
            "fixed 5 s",
            Schedule::Fixed {
                every: Duration::from_secs(5),
            },
            &ticks,
            &changes,
        ),
        simulate(
            "adaptive 10 s / 5 s",
            Schedule::adaptive(),
            &ticks,
            &changes,
        ),
    ];

    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "{:<20} {:>6} {:>10} {:>9} {:>6} {:>7} {:>8} {:>8} {:>8}",
        "schedule", "reads", "on signal", "CPU", "seen", "missed", "median", "mean", "worst"
    );
    for run in &runs {
        // Local ticks run every second under every schedule.
        let cpu = (run.polls as f64 * poll_cpu + ticks.len() as f64 * local_cpu) / span * 100.0;
        // With no change to time there is no lag to report, not a lag of zero.
        let lag = |seconds: f64| {
            if run.lags.is_empty() {
                "-".to_string()
            } else {
                format!("{seconds:.1} s")
            }
        };
        let worst = run.lags.iter().copied().fold(0.0, f64::max);
        let _ = writeln!(
            out,
            "{:<20} {:>6} {:>10} {:>8.2}% {:>6} {:>7} {:>8} {:>8} {:>8}",
            run.name,
            run.polls,
            run.trigger_polls,
            cpu,
            run.lags.len(),
            run.missed,
            lag(median(&run.lags)),
            lag(mean(&run.lags)),
            lag(worst)
        );
    }
    let _ = writeln!(
        out,
        "\nCPU is a share of one core. Lag is from a change to the read that showed it."
    );

    if !changes.is_empty() && changes.len() <= 40 {
        let _ = writeln!(out, "\nchanges:");
        for change in &changes {
            let word = |status: &Option<String>| status.clone().unwrap_or_else(|| "gone".into());
            let _ = writeln!(
                out,
                "  {:>5.0} s  session {:<3} {} -> {}",
                ticks[change.tick].t,
                numbers[change.key.as_str()],
                word(&change.from),
                word(&change.to)
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(second: u64, status: &str, changed: bool) -> Tick {
        Tick {
            t: second as f64 + 0.02,
            sessions: BTreeMap::from([(
                "s".to_string(),
                Seen {
                    pid: Some(1),
                    status: status.to_string(),
                },
            )]),
            changed: if changed {
                vec!["s".to_string()]
            } else {
                vec![]
            },
            switched: vec![],
            exited: vec![],
            poll_ok: true,
            poll_cpu: 0.1,
            poll_wall: 0.2,
            local_cpu: 0.001,
        }
    }

    /// Busy until second 12, then idle, with a payload write at the switch.
    fn recording() -> Vec<Tick> {
        (0..40)
            .map(|second| {
                let status = if second < 12 { "busy" } else { "idle" };
                tick(second, status, second == 12)
            })
            .collect()
    }

    #[test]
    fn a_change_is_found_once() {
        let ticks = recording();
        let found = changes(&ticks);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].tick, 12);
        assert_eq!(found[0].to.as_deref(), Some("idle"));
    }

    #[test]
    fn fixed_schedule_shows_the_change_at_its_next_read() {
        let ticks = recording();
        let found = changes(&ticks);
        let run = simulate("fixed", Schedule::fixed(), &ticks, &found);
        assert_eq!(run.polls, 4, "reads at 0, 10, 20 and 30");
        assert_eq!(run.lags, vec![8.0], "changed at 12, read at 20");
        assert_eq!(run.trigger_polls, 0);
    }

    #[test]
    fn adaptive_schedule_reads_on_the_signal() {
        let ticks = recording();
        let found = changes(&ticks);
        let run = simulate("adaptive", Schedule::adaptive(), &ticks, &found);
        assert_eq!(
            run.lags,
            vec![3.0],
            "the payload write at 12 prompts a read once the gap since 10 has passed"
        );
        assert_eq!(run.trigger_polls, 1);
        assert_eq!(run.polls, 5, "reads at 0, 10, 15, 25 and 35");
    }

    #[test]
    fn a_change_undone_before_a_read_counts_as_missed() {
        let mut ticks = recording();
        for tick in &mut ticks[14..] {
            tick.sessions.get_mut("s").unwrap().status = "busy".to_string();
        }
        let found = changes(&ticks);
        assert_eq!(found.len(), 2);
        let run = simulate("fixed", Schedule::fixed(), &ticks, &found);
        assert_eq!(run.missed, 1, "idle from 12 to 14 was never shown");
        assert_eq!(run.lags, vec![6.0], "back to busy at 14, read at 20");
    }

    #[test]
    fn statistics_handle_empty_and_even_inputs() {
        assert_eq!(mean(&[]), 0.0);
        assert_eq!(median(&[]), 0.0);
        assert_eq!(median(&[3.0, 1.0]), 2.0);
        assert_eq!(median(&[5.0, 1.0, 3.0]), 3.0);
    }
}

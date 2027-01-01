use std::time::Duration;

use russh_sftp::client::SftpSession;
use tauri::ipc::Channel;
use tokio::time::{interval, timeout, Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::model::SessionEvent;

use super::directory::read_proc;

const STATS_INTERVAL: Duration = Duration::from_secs(2);
const PROC_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
pub(super) struct CpuSample {
    total: u64,
    idle: u64,
}

pub(super) fn parse_cpu_stat(text: &str) -> Option<CpuSample> {
    let line = text.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let values: Vec<u64> = parts.take(8).filter_map(|value| value.parse().ok()).collect();
    if values.len() < 4 {
        return None;
    }
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    let total = values.iter().sum();
    Some(CpuSample { total, idle })
}

pub(super) fn cpu_percent(previous: &CpuSample, current: &CpuSample) -> Option<f64> {
    let total = current.total.checked_sub(previous.total)?;
    if total == 0 {
        return None;
    }
    let idle = current.idle.checked_sub(previous.idle)?;
    let busy = total.saturating_sub(idle);
    Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

/// Returns (used_kb, total_kb) from /proc/meminfo.
pub(super) fn parse_memory(text: &str) -> Option<(u64, u64)> {
    let mut total = None;
    let mut available = None;
    let mut free = None;
    let mut buffers = 0;
    let mut cached = 0;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(value) = parts.next().and_then(|value| value.parse::<u64>().ok()) else { continue };
        match key {
            "MemTotal:" => total = Some(value),
            "MemAvailable:" => available = Some(value),
            "MemFree:" => free = Some(value),
            "Buffers:" => buffers = value,
            "Cached:" => cached = value,
            _ => {}
        }
    }
    let total = total.filter(|value| *value > 0)?;
    let available = available.or_else(|| free.map(|value| value + buffers + cached))?;
    Some((total.saturating_sub(available), total))
}

pub(super) async fn run(
    sftp: &SftpSession,
    events: &Channel<SessionEvent>,
    cancellation: &CancellationToken,
) {
    let mut tick = interval(STATS_INTERVAL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut previous: Option<CpuSample> = None;
    let mut failures = 0;

    loop {
        tokio::select! {
            _ = cancellation.cancelled() => break,
            _ = tick.tick() => {}
        }

        let started = Instant::now();
        let latency = timeout(PROC_TIMEOUT, sftp.metadata("/proc/stat")).await;
        let latency_ms = match latency {
            Ok(Ok(_)) => started.elapsed().as_millis() as u64,
            _ => {
                failures += 1;
                if failures >= 3 {
                    break;
                }
                continue;
            }
        };

        let cpu_text = timeout(PROC_TIMEOUT, read_proc(sftp, "/proc/stat".into())).await;
        let mem_text = timeout(PROC_TIMEOUT, read_proc(sftp, "/proc/meminfo".into())).await;
        let (Ok(Ok(cpu_text)), Ok(Ok(mem_text))) = (cpu_text, mem_text) else {
            failures += 1;
            if failures >= 3 {
                break;
            }
            continue;
        };

        let Some(current) = parse_cpu_stat(&cpu_text) else {
            failures += 1;
            if failures >= 3 {
                break;
            }
            continue;
        };
        let cpu = previous.as_ref().and_then(|sample| cpu_percent(sample, &current));
        previous = Some(current);

        let Some((used_kb, total_kb)) = parse_memory(&mem_text) else {
            failures += 1;
            if failures >= 3 {
                break;
            }
            continue;
        };
        let memory_percent = (used_kb as f64 / total_kb as f64 * 100.0).clamp(0.0, 100.0);
        failures = 0;

        let event = SessionEvent::Stats {
            latency_ms,
            cpu_percent: cpu,
            memory_percent,
            memory_used_mb: used_kb / 1024,
            memory_total_mb: total_kb / 1024,
        };
        if events.send(event).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cpu_totals_and_idle() {
        let sample = parse_cpu_stat("cpu  100 0 50 850 20 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        assert_eq!(sample.total, 1020);
        assert_eq!(sample.idle, 870);
        assert!(parse_cpu_stat("intr 123").is_none());
        assert!(parse_cpu_stat("cpu 1 2").is_none());
    }

    #[test]
    fn computes_cpu_delta_and_clamps() {
        let previous = CpuSample { total: 1000, idle: 800 };
        let current = CpuSample { total: 1100, idle: 880 };
        let percent = cpu_percent(&previous, &current).unwrap();
        assert!((percent - 20.0).abs() < 0.001);
        assert!(cpu_percent(&current, &previous).is_none());
        assert!(cpu_percent(&previous, &previous).is_none());
    }

    #[test]
    fn parses_memory_with_and_without_available() {
        let text = "MemTotal:       16384000 kB\nMemFree:         1000000 kB\nMemAvailable:    8192000 kB\nBuffers:          100000 kB\nCached:          2000000 kB\n";
        assert_eq!(parse_memory(text), Some((8192000, 16384000)));
        let fallback = "MemTotal:       1000 kB\nMemFree:         200 kB\nBuffers:          100 kB\nCached:          300 kB\n";
        assert_eq!(parse_memory(fallback), Some((400, 1000)));
        assert_eq!(parse_memory("MemTotal: 0 kB\n"), None);
    }
}

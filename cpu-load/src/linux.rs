//! Processor times from `/proc/stat`.

#[cfg(target_os = "linux")]
use nexus_plugin_common::{Error, Result};

#[cfg(target_os = "linux")]
use crate::{Meter, Reading};

/// Time a processor has spent, since boot, busy and in all.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Times {
    busy: u64,
    all: u64,
}

/// The `cpu` line for all processors together, and each `cpuN` line.
#[derive(Debug, Default, PartialEq)]
pub struct Snapshot {
    total: Times,
    cores: Vec<(u32, Times)>,
}

/// `user nice system idle iowait irq softirq steal`; what follows is already
/// counted in these.
fn times<'a>(fields: impl Iterator<Item = &'a str>) -> Option<Times> {
    let fields: Vec<u64> = fields
        .take(8)
        .map(|f| f.parse().ok())
        .collect::<Option<_>>()?;
    let idle = fields.get(3)? + fields.get(4).copied().unwrap_or(0);
    let all: u64 = fields.iter().sum();
    Some(Times {
        busy: all - idle,
        all,
    })
}

pub fn parse(stat: &str) -> Option<Snapshot> {
    let mut total = None;
    let mut cores = Vec::new();
    for line in stat.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(name) = fields.next().and_then(|n| n.strip_prefix("cpu")) else {
            continue;
        };
        if name.is_empty() {
            total = Some(times(fields)?);
        } else {
            cores.push((name.parse().ok()?, times(fields)?));
        }
    }
    Some(Snapshot {
        total: total?,
        cores,
    })
}

fn percent(before: Times, now: Times) -> f32 {
    match now.all.checked_sub(before.all) {
        Some(all) if all > 0 => {
            // The idle counters can step back a little.
            let busy = now.busy.saturating_sub(before.busy);
            (busy as f32 * 100.0 / all as f32).min(100.0)
        }
        _ => f32::NAN,
    }
}

impl Snapshot {
    /// Load between `before` and this, for the processors `ids`. One that has
    /// gone offline reads as NaN.
    pub fn since(&self, before: &Snapshot, ids: &[u32]) -> (f32, Vec<f32>) {
        let find = |s: &Snapshot, id| s.cores.iter().find(|c| c.0 == id).map(|c| c.1);
        let cores = ids
            .iter()
            .map(|&id| match (find(before, id), find(self, id)) {
                (Some(then), Some(now)) => percent(then, now),
                _ => f32::NAN,
            });
        (percent(before.total, self.total), cores.collect())
    }
}

#[cfg(target_os = "linux")]
pub struct ProcStat {
    /// The processors online at the start.
    ids: Vec<u32>,
    last: Snapshot,
}

#[cfg(target_os = "linux")]
fn snapshot() -> Result<Snapshot> {
    let stat = std::fs::read_to_string("/proc/stat")
        .map_err(|e| Error(format!("cannot read /proc/stat: {e}")))?;
    parse(&stat).ok_or_else(|| Error::new("cannot make sense of /proc/stat"))
}

#[cfg(target_os = "linux")]
impl Meter for ProcStat {
    fn open() -> Result<Self> {
        let last = snapshot()?;
        let ids = last.cores.iter().map(|c| c.0).collect();
        Ok(ProcStat { ids, last })
    }

    fn cores(&self) -> usize {
        self.ids.len()
    }

    fn read(&mut self) -> Result<Reading> {
        let now = snapshot()?;
        let (total, cores) = now.since(&self.last, &self.ids);
        self.last = now;
        Ok(Reading { total, cores })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = "cpu  100 0 100 700 100 0 0 0 50 0\n\
                          cpu0 50 0 50 350 50 0 0 0 0 0\n\
                          cpu2 50 0 50 350 50 0 0 0 0 0\n\
                          intr 12345\n";

    #[test]
    fn load_is_the_busy_share_of_the_time_between_readings() {
        let before = parse(BEFORE).unwrap();
        assert_eq!(
            before.total,
            Times {
                busy: 200,
                all: 1000
            }
        );
        // cpu0: 30 busy of 40. cpu2: gone. Together: 30 of 120.
        let now = parse("cpu 130 0 100 780 110 0 0 0\ncpu0 70 10 50 355 55 0 0 0\n").unwrap();
        let (total, cores) = now.since(&before, &[0, 2]);
        assert_eq!(total, 25.0);
        assert_eq!(cores[0], 75.0);
        assert!(cores[1].is_nan());
        assert!(now.since(&now, &[0]).0.is_nan(), "no time has passed");
    }

    #[test]
    fn nonsense_is_refused() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("cpu a b c d\n"), None);
        assert_eq!(parse("cpu 1 2\n"), None);
    }
}

//! `cpu-load`: how busy the processor is, in percent. The series are `total`
//! and one for each logical processor, `core0` upwards.
//!
//! Each poll adds one sample, covering the time since the sample before.

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(any(windows, test))]
mod windows;

use std::time::{Duration, Instant};

use nexus_plugin_common::{
    ElementType, Error, HostHandle, InstanceConfig, Result, SeriesSpec, Source, Values,
    export_source, parse_config,
};
use serde::Deserialize;

/// Samples kept for each series: one for each column of the widest graph.
const HISTORY: usize = 640;
/// A poll sooner than this after the last sample adds nothing, as too little
/// time has passed to measure. The host's first poll, straight after `start`,
/// is one.
const SHORTEST: Duration = Duration::from_millis(50);

#[cfg(target_os = "linux")]
type SystemMeter = linux::ProcStat;
#[cfg(windows)]
type SystemMeter = windows::Counters;
#[cfg(not(any(target_os = "linux", windows)))]
type SystemMeter = Unsupported;

/// Percent busy since the reading before. NaN where it could not be measured.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub total: f32,
    pub cores: Vec<f32>,
}

/// Where the figures come from.
pub trait Meter: Sized {
    /// Start measuring.
    fn open() -> Result<Self>;
    /// How many processors each [`Reading`] covers. Does not change.
    fn cores(&self) -> usize;
    fn read(&mut self) -> Result<Reading>;
}

#[cfg(not(any(target_os = "linux", windows)))]
pub struct Unsupported;

#[cfg(not(any(target_os = "linux", windows)))]
impl Meter for Unsupported {
    fn open() -> Result<Self> {
        Err(Error::new("cpu-load does not support this system"))
    }
    fn cores(&self) -> usize {
        0
    }
    fn read(&mut self) -> Result<Reading> {
        Self::open().map(|_| unreachable!())
    }
}

/// The config block takes no keys.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Settings {}

pub struct CpuLoad<M = SystemMeter> {
    /// Set by `set_config`.
    meter: Option<M>,
    /// `total`, then each core; oldest first.
    history: Vec<Vec<f32>>,
    sampled: Instant,
}

impl<M: Meter> Source for CpuLoad<M> {
    const NAME: &'static str = "cpu-load";
    const DEFAULT_CONFIG: &'static str = "# no settings\n";

    fn init(_: HostHandle) -> Result<Self> {
        Ok(CpuLoad {
            meter: None,
            history: Vec::new(),
            sampled: Instant::now(),
        })
    }

    fn set_config(&mut self, config: &InstanceConfig) -> Result<()> {
        let Settings {} = parse_config(config.yaml)?;
        let meter = M::open()?;
        self.history = vec![Vec::new(); 1 + meter.cores()];
        self.meter = Some(meter);
        self.sampled = Instant::now();
        Ok(())
    }

    fn series(&self) -> Vec<SeriesSpec> {
        let percent = |name: String, label: String| SeriesSpec {
            name,
            label,
            unit: "%".into(),
            element_type: ElementType::F32,
            min: Some(0.0),
            max: Some(100.0),
        };
        let cores = (0..self.history.len().saturating_sub(1))
            .map(|i| percent(format!("core{i}"), format!("CPU {i}")));
        std::iter::once(percent("total".into(), "CPU".into()))
            .chain(cores)
            .collect()
    }

    fn poll(&mut self) -> Result<Vec<Values<'_>>> {
        let meter = self
            .meter
            .as_mut()
            .ok_or_else(|| Error::new("poll before set_config"))?;
        if self.sampled.elapsed() >= SHORTEST {
            let reading = meter.read()?;
            self.sampled = Instant::now();
            let newest = std::iter::once(reading.total).chain(reading.cores);
            for (series, value) in self.history.iter_mut().zip(newest) {
                if series.len() == HISTORY {
                    series.remove(0);
                }
                series.push(value);
            }
        }
        Ok(self.history.iter().map(|s| Values::F32(s)).collect())
    }
}

export_source!(CpuLoad);

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_plugin_common::testing::SourceHarness;

    /// Two cores. Reading `n` reports `n`, `n + 1` and `n + 2` percent.
    struct Steps(u32);

    impl Meter for Steps {
        fn open() -> Result<Self> {
            Ok(Steps(0))
        }
        fn cores(&self) -> usize {
            2
        }
        fn read(&mut self) -> Result<Reading> {
            self.0 += 1;
            let n = self.0 as f32;
            Ok(Reading {
                total: n,
                cores: vec![n + 1.0, n + 2.0],
            })
        }
    }

    fn started<M: Meter>() -> SourceHarness<CpuLoad<M>> {
        let mut h = SourceHarness::<CpuLoad<M>>::new();
        h.set_config("", 1000).expect("set_config");
        h.series().expect("get_series");
        h.start().expect("start");
        h
    }

    fn later() {
        std::thread::sleep(SHORTEST + Duration::from_millis(5));
    }

    #[test]
    fn describes_the_total_and_each_core() {
        let mut h = SourceHarness::<CpuLoad<Steps>>::new();
        h.set_config(CpuLoad::<Steps>::DEFAULT_CONFIG, 1000)
            .unwrap();
        let series = h.series().unwrap();
        let names: Vec<_> = series.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["total", "core0", "core1"]);
        for s in series {
            assert_eq!((s.min, s.max), (Some(0.0), Some(100.0)));
            assert_eq!(s.element_type, ElementType::F32);
        }
    }

    #[test]
    fn settings_are_rejected() {
        let mut h = SourceHarness::<CpuLoad<Steps>>::new();
        let e = h.set_config("history: 10", 1000).unwrap_err();
        assert!(e.contains("unknown field `history`"), "{e}");
    }

    #[test]
    fn each_spaced_poll_adds_a_sample() {
        let mut h = started::<Steps>();
        assert_eq!(
            h.poll().unwrap(),
            [[0.0f64; 0]; 3],
            "too soon to have measured"
        );
        later();
        assert_eq!(h.poll().unwrap(), [[1.0], [2.0], [3.0]]);
        assert_eq!(
            h.poll().unwrap(),
            [[1.0], [2.0], [3.0]],
            "polled again at once"
        );
        later();
        assert_eq!(h.poll().unwrap(), [[1.0, 2.0], [2.0, 3.0], [3.0, 4.0]]);
    }

    #[test]
    fn history_is_limited() {
        let mut source = CpuLoad::<Steps> {
            meter: Some(Steps(0)),
            history: vec![Vec::new(); 3],
            sampled: Instant::now(),
        };
        for _ in 0..HISTORY + 5 {
            source.sampled = Instant::now() - SHORTEST;
            source.poll().unwrap();
        }
        assert_eq!(source.history[0].len(), HISTORY);
        assert_eq!(source.history[0][0], 6.0);
        assert_eq!(source.history[0][HISTORY - 1], (HISTORY + 5) as f32);
    }

    /// Against the real processor.
    #[cfg(target_os = "linux")]
    #[test]
    fn reads_this_system() {
        let mut h = started::<SystemMeter>();
        std::thread::sleep(Duration::from_millis(200));
        let sample = h.poll().unwrap();
        assert!(sample.len() >= 2);
        for series in sample {
            assert!(
                series.len() == 1 && (0.0..=100.0).contains(&series[0]),
                "{series:?}"
            );
        }
    }
}

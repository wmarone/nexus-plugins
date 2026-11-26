//! Processor load from the Windows performance counters (PDH).

/// Where a counter instance belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Instance {
    /// All processors together.
    Total,
    /// Processor group and number within it.
    Core(u32, u32),
}

/// An instance name of the `Processor Information` object: `_Total`, `0,3` or,
/// for one group's total, `0,_Total`, which is of no interest.
pub fn instance(name: &str) -> Option<Instance> {
    if name == "_Total" {
        return Some(Instance::Total);
    }
    let (group, number) = name.split_once(',')?;
    Some(Instance::Core(group.parse().ok()?, number.parse().ok()?))
}

#[cfg(windows)]
pub use counters::Counters;

#[cfg(windows)]
mod counters {
    use std::ptr;
    use std::time::Duration;

    use nexus_plugin_common::{Error, Result};
    use windows_sys::Win32::System::Performance::{
        PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
        PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
        PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };

    use super::{Instance, instance};
    use crate::{Meter, Reading};

    /// The English name works whatever language Windows is in.
    const PATH: &str = r"\Processor Information(*)\% Processor Time";
    /// How long the first measurement takes, to learn what there is.
    const SETTLE: Duration = Duration::from_millis(100);

    pub struct Counters {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
        /// The processors found at the start, in order.
        cores: Vec<Instance>,
        /// Room for the results, aligned for them.
        buffer: Vec<u64>,
    }

    fn check(function: &str, status: u32) -> Result<()> {
        match status {
            0 => Ok(()),
            _ => Err(Error(format!(
                "{function} failed with status 0x{status:08X}"
            ))),
        }
    }

    /// # Safety
    /// `name` must point to a NUL-terminated UTF-16 string.
    unsafe fn wide(name: *const u16) -> String {
        // SAFETY: guaranteed by the caller; reading stops at the NUL.
        unsafe {
            let len = (0..).take_while(|&i| *name.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(name, len))
        }
    }

    impl Counters {
        fn collect(&self) -> Result<()> {
            // SAFETY: the query is open.
            check("PdhCollectQueryData", unsafe {
                PdhCollectQueryData(self.query)
            })
        }

        /// The value of each instance between the last two collections.
        fn values(&mut self) -> Result<Vec<(Instance, f32)>> {
            let (mut size, mut count) = (0u32, 0u32);
            // SAFETY: a null buffer of size 0 asks for the size needed.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    ptr::null_mut(),
                )
            };
            if status != PDH_MORE_DATA {
                check("PdhGetFormattedCounterArrayW", status)?;
            }
            self.buffer.resize((size as usize).div_ceil(8), 0);
            let items = self
                .buffer
                .as_mut_ptr()
                .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            // SAFETY: the buffer holds at least `size` bytes.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    items,
                )
            };
            check("PdhGetFormattedCounterArrayW", status)?;
            if count == 0 {
                return Ok(Vec::new());
            }
            // SAFETY: PDH wrote `count` items, whose names point into the
            // same buffer.
            let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
            Ok(items
                .iter()
                .filter_map(|item| {
                    // SAFETY: as above.
                    let which = instance(&unsafe { wide(item.szName) })?;
                    let valid = [PDH_CSTATUS_VALID_DATA, PDH_CSTATUS_NEW_DATA]
                        .contains(&item.FmtValue.CStatus);
                    // SAFETY: a double was asked for.
                    let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                    Some((which, if valid { value as f32 } else { f32::NAN }))
                })
                .collect())
        }
    }

    impl Meter for Counters {
        fn open() -> Result<Self> {
            let mut query: PDH_HQUERY = ptr::null_mut();
            // SAFETY: `query` receives the handle.
            check("PdhOpenQueryW", unsafe {
                PdhOpenQueryW(ptr::null(), 0, &mut query)
            })?;
            // From here, dropping `this` closes the query.
            let mut this = Counters {
                query,
                counter: ptr::null_mut(),
                cores: Vec::new(),
                buffer: Vec::new(),
            };
            let path: Vec<u16> = PATH.encode_utf16().chain([0]).collect();
            // SAFETY: the path is NUL-terminated.
            check("PdhAddEnglishCounterW", unsafe {
                PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut this.counter)
            })?;
            // A rate needs two collections.
            this.collect()?;
            std::thread::sleep(SETTLE);
            this.collect()?;
            this.cores = this
                .values()?
                .into_iter()
                .map(|(which, _)| which)
                .filter(|which| *which != Instance::Total)
                .collect();
            this.cores.sort();
            Ok(this)
        }

        fn cores(&self) -> usize {
            self.cores.len()
        }

        fn read(&mut self) -> Result<Reading> {
            self.collect()?;
            let values = self.values()?;
            let find = |wanted| {
                values
                    .iter()
                    .find(|v| v.0 == wanted)
                    .map_or(f32::NAN, |v| v.1)
            };
            Ok(Reading {
                total: find(Instance::Total),
                cores: self.cores.iter().map(|&core| find(core)).collect(),
            })
        }
    }

    impl Drop for Counters {
        fn drop(&mut self) {
            // SAFETY: the query is open, and not used again.
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_names() {
        assert_eq!(instance("_Total"), Some(Instance::Total));
        assert_eq!(instance("0,3"), Some(Instance::Core(0, 3)));
        assert_eq!(instance("0,_Total"), None);
        assert_eq!(instance("3"), None);
        // In order of number, not of spelling.
        assert!(instance("0,2") < instance("0,10"));
        assert!(instance("0,63") < instance("1,0"));
    }
}

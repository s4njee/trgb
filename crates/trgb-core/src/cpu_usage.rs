//! Aggregate CPU utilization calculated from consecutive system snapshots.

#[cfg(target_os = "linux")]
use std::fs::File;
use std::io;
#[cfg(target_os = "linux")]
use std::os::unix::fs::FileExt;
use std::time::Duration;

const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct CpuUsage {
    #[cfg(target_os = "linux")]
    stat: Option<File>,
    previous: Option<Counters>,
    pct: Option<f64>,
    next_read: Duration,
}

impl CpuUsage {
    pub fn sample(&mut self, now: Duration) -> Option<f64> {
        if now < self.next_read {
            return self.pct;
        }
        match self.read_counters() {
            Ok(current) => {
                self.pct = self
                    .previous
                    .replace(current)
                    .and_then(|old| current.usage_since(old));
                self.next_read = now.saturating_add(SAMPLE_INTERVAL);
            }
            Err(_) => {
                #[cfg(target_os = "linux")]
                {
                    self.stat = None;
                }
                self.previous = None;
                self.pct = None;
                self.next_read = now.saturating_add(RETRY_INTERVAL);
            }
        }
        self.pct
    }

    #[cfg(target_os = "linux")]
    fn read_counters(&mut self) -> io::Result<Counters> {
        if self.stat.is_none() {
            self.stat = Some(File::open("/proc/stat")?);
        }
        let mut buf = [0; 512];
        let stat = self.stat.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let n = stat.read_at(&mut buf, 0)?;
        // Ignore the per-CPU rows, interrupt counts, and other metrics.
        let first = buf[..n].split(|&b| b == b'\n').next().unwrap_or_default();
        let first = std::str::from_utf8(first).map_err(io::Error::other)?;
        Counters::parse(first)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid /proc/stat CPU row"))
    }

    #[cfg(target_os = "macos")]
    fn read_counters(&mut self) -> io::Result<Counters> {
        use nix::libc;

        let mut ticks = [0u32; 4];
        let mut count = ticks.len() as u32;
        // SAFETY: the four-word buffer matches host_cpu_load_info_data_t.
        // Balance the send right returned by mach_host_self.
        let result = unsafe {
            let host = mach_host_self();
            let result = libc::host_statistics(
                host,
                libc::HOST_CPU_LOAD_INFO,
                ticks.as_mut_ptr().cast(),
                &mut count,
            );
            mach_port_deallocate(crate::macos::current_task(), host);
            result
        };
        if result != 0 || count != ticks.len() as u32 {
            return Err(io::Error::other(format!(
                "host CPU load unavailable ({result})"
            )));
        }
        let [user, system, idle, nice] = ticks.map(u64::from);
        Ok(Counters {
            busy: user + system + nice,
            idle,
        })
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mach_host_self() -> u32;
    fn mach_port_deallocate(task: u32, name: u32) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Counters {
    busy: u64,
    idle: u64,
}

impl Counters {
    #[cfg(any(target_os = "linux", test))]
    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split_ascii_whitespace();
        if fields.next()? != "cpu" {
            return None;
        }
        let mut times = [0u64; 8];
        for (i, time) in times.iter_mut().enumerate() {
            match fields.next() {
                Some(field) => *time = field.parse().ok()?,
                None if i >= 4 => break,
                None => return None,
            }
        }
        let [user, nice, system, idle, iowait, irq, softirq, steal] = times;
        // Guest and guest_nice are already included in user and nice.
        let busy = [user, nice, system, irq, softirq, steal]
            .into_iter()
            .try_fold(0u64, u64::checked_add)?;
        Some(Self {
            busy,
            idle: idle.checked_add(iowait)?,
        })
    }

    fn usage_since(self, previous: Self) -> Option<f64> {
        let busy = self.busy.checked_sub(previous.busy)?;
        let idle = self.idle.checked_sub(previous.idle)?;
        let total = busy.checked_add(idle)?;
        (total != 0).then(|| 100.0 * (busy as f64 / total as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_aggregate_deltas_without_double_counting_guests() {
        let a = Counters::parse("cpu   100 20 30 200 10 2 3 4 50 10").unwrap();
        let b = Counters::parse("cpu   130 20 40 230 20 2 3 4 80 10").unwrap();
        assert_eq!(b.usage_since(a), Some(50.0));
        assert_eq!(a.usage_since(b), None);
        assert_eq!(a.usage_since(a), None);
    }

    #[test]
    fn accepts_older_rows_and_rejects_per_core_or_corrupt_rows() {
        let a = Counters::parse("cpu 1 2 3 4").unwrap();
        assert_eq!(a, Counters { busy: 6, idle: 4 });
        assert!(Counters::parse("cpu0 1 2 3 4").is_none());
        assert!(Counters::parse("cpu 1 2 3").is_none());
        assert!(Counters::parse("cpu 1 2 broken 4").is_none());
    }
}

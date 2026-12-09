use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::time::Duration;

use trgb_core::engine::Engine;

use crate::format_output;

pub fn play(path: &Path, engine: &mut Engine) -> io::Result<()> {
    let file = BufReader::new(File::open(path)?);
    let mut out = BufWriter::new(io::stdout().lock());
    let poll_ms = engine.config().response.poll_ms;
    let mut prev = None;
    for (i, line) in file.lines().enumerate() {
        let sample = parse_sample(&line?, prev, poll_ms).map_err(|reason| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}:{}: {reason}", path.display(), i + 1),
            )
        })?;
        if let Some(Sample {
            ms,
            milli,
            cpu_usage_pct,
        }) = sample
        {
            prev = Some(ms);
            let output = engine.tick_with_usage(
                f64::from(milli) / 1000.0,
                cpu_usage_pct,
                Duration::from_millis(ms),
            );
            writeln!(out, "{ms} {milli} {}", format_output(output))?;
        }
    }
    if prev.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "trace has no samples",
        ));
    }
    out.flush()
}

#[derive(Debug, PartialEq)]
struct Sample {
    ms: u64,
    milli: i32,
    cpu_usage_pct: Option<f64>,
}

fn parse_sample(
    line: &str,
    prev: Option<u64>,
    poll_ms: u64,
) -> Result<Option<Sample>, &'static str> {
    let mut words = line
        .split('#')
        .next()
        .unwrap_or_default()
        .split_whitespace();
    let Some(first) = words.next() else {
        return Ok(None);
    };
    let (time, value) = if let Some(second) = words.next() {
        (
            first.parse().map_err(|_| "invalid elapsed milliseconds")?,
            second,
        )
    } else {
        let time = match prev {
            None => 0,
            Some(prev) => prev.checked_add(poll_ms).ok_or("trace time overflow")?,
        };
        (time, first)
    };
    let cpu_usage_pct = match words.next() {
        Some(usage) => Some(
            usage
                .parse::<f64>()
                .ok()
                .filter(|v| (0.0..=100.0).contains(v))
                .ok_or("CPU usage must be a percentage from 0 to 100")?,
        ),
        None => None,
    };
    if words.next().is_some() {
        return Err("expected at most three fields");
    }
    if prev.is_some_and(|prev| time <= prev) {
        return Err("trace times must strictly increase");
    }
    Ok(Some(Sample {
        ms: time,
        milli: value.parse().map_err(|_| "invalid Tctl millidegrees")?,
        cpu_usage_pct,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_sysfs_values_and_timestamped_traces() {
        assert_eq!(
            parse_sample("70125", None, 100),
            Ok(Some(Sample {
                ms: 0,
                milli: 70125,
                cpu_usage_pct: None
            }))
        );
        assert_eq!(
            parse_sample("72000 # sample", Some(120), 100),
            Ok(Some(Sample {
                ms: 220,
                milli: 72000,
                cpu_usage_pct: None
            }))
        );
        assert_eq!(
            parse_sample("555\t69500", Some(220), 100),
            Ok(Some(Sample {
                ms: 555,
                milli: 69500,
                cpu_usage_pct: None
            }))
        );
        assert_eq!(
            parse_sample("555 69500 75.5", Some(220), 100),
            Ok(Some(Sample {
                ms: 555,
                milli: 69500,
                cpu_usage_pct: Some(75.5)
            }))
        );
        assert_eq!(parse_sample("# comment", Some(555), 100), Ok(None));
    }

    #[test]
    fn rejects_malformed_and_nonmonotonic_samples() {
        assert!(parse_sample("9 80000", Some(10), 100).is_err());
        assert!(parse_sample("10 80000", Some(10), 100).is_err());
        assert!(parse_sample("10 80.0", None, 100).is_err());
        assert!(parse_sample("10 80000 end", None, 100).is_err());
        assert!(parse_sample("10 80000 101", None, 100).is_err());
        assert!(parse_sample("10 80000 0 extra", None, 100).is_err());
    }
}

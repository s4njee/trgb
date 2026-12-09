use std::env;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const MIN_POINTS: usize = 2;
pub const MAX_POINTS: usize = 8;
pub const MIN_TEMP_C: f64 = 30.0;
pub const MAX_TEMP_C: f64 = 100.0;
pub const MIN_POINT_GAP_C: f64 = 1.0;
pub const MIN_POLL_MS: u64 = 20;
pub const MAX_POLL_MS: u64 = 1000;
pub const MAX_RISE_TAU_S: f64 = 5.0;
pub const MAX_FALL_TAU_S: f64 = 10.0;
pub const MAX_CPU_USAGE_BOOST_PCT: u8 = 100;

fn is_zero(value: &u8) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub curve: Curve,
    pub response: Response,
    pub alarm: Alarm,
    pub headers: Headers,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: VERSION,
            curve: Curve::default(),
            response: Response::default(),
            alarm: Alarm::default(),
            headers: Headers::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Curve {
    pub preset: Preset,
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Quiet,
    Balanced,
    Aggressive,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f64; 2]", into = "[f64; 2]")]
pub struct Point {
    pub tctl_c: f64,
    pub heat: f64,
}

impl Point {
    pub const fn new(tctl_c: f64, heat: f64) -> Self {
        Self { tctl_c, heat }
    }
}

impl From<[f64; 2]> for Point {
    fn from([tctl_c, heat]: [f64; 2]) -> Self {
        Self::new(tctl_c, heat)
    }
}

impl From<Point> for [f64; 2] {
    fn from(point: Point) -> Self {
        [point.tctl_c, point.heat]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Response {
    pub poll_ms: u64,
    pub rise_tau_s: f64,
    pub fall_tau_s: f64,
    /// Extra heat (% of the full colour scale) at 100% aggregate CPU usage.
    #[serde(skip_serializing_if = "is_zero")]
    pub cpu_usage_boost_pct: u8,
    /// Blend from the curve colour to deep purple between 94 and 95 °C.
    #[serde(skip_serializing_if = "is_false")]
    pub indigo_at_limit: bool,
}

impl Default for Response {
    fn default() -> Self {
        Self {
            poll_ms: 100,
            rise_tau_s: 0.25,
            fall_tau_s: 1.0,
            cpu_usage_boost_pct: 0,
            indigo_at_limit: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Alarm {
    pub enabled: bool,
    pub flash_at_c: f64,
    pub hold_s: f64,
    pub clear_below_c: f64,
}

impl Default for Alarm {
    fn default() -> Self {
        Self {
            enabled: false,
            flash_at_c: 95.0,
            hold_s: 10.0,
            clear_below_c: 92.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Headers {
    pub jrainbow1: bool,
    pub jrainbow2: bool,
    pub jrgb1: bool,
    pub jrgb2: bool,
    pub onboard: bool,
}

impl Default for Headers {
    fn default() -> Self {
        Self {
            jrainbow1: true,
            jrainbow2: true,
            jrgb1: true,
            jrgb2: true,
            onboard: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationProblem {
    /// Dotted setting name, with zero-based row indices for curve points.
    pub field: String,
    pub message: &'static str,
}

impl fmt::Display for ValidationProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

#[derive(Debug)]
pub enum ConfigError {
    NoConfigDirectory,
    Io(io::Error),
    Parse(toml::de::Error),
    Encode(toml::ser::Error),
    Invalid(Vec<ValidationProblem>),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoConfigDirectory => f.write_str("Set an absolute XDG_CONFIG_HOME or HOME"),
            Self::Io(error) => error.fmt(f),
            Self::Parse(error) => error.fmt(f),
            Self::Encode(error) => error.fmt(f),
            Self::Invalid(problems) => {
                for (i, problem) in problems.iter().enumerate() {
                    if i != 0 {
                        f.write_str("\n")?;
                    }
                    problem.fmt(f)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse(error) => Some(error),
            Self::Encode(error) => Some(error),
            Self::NoConfigDirectory | Self::Invalid(_) => None,
        }
    }
}

impl From<io::Error> for ConfigError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Config {
    pub fn default_path() -> Result<PathBuf, ConfigError> {
        default_path_from(
            env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
            env::var_os("HOME").map(PathBuf::from),
        )
    }

    /// Load and validate a configuration. An absent file uses the defaults.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let data = match fs::read_to_string(path) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.into()),
        };
        let config: Self = toml::from_str(&data).map_err(ConfigError::Parse)?;
        config.validate().map_err(ConfigError::Invalid)?;
        Ok(config)
    }

    /// Validate and atomically replace the file. Saving from the GUI rewrites
    /// the TOML, so comments and custom formatting are not preserved.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        self.validate().map_err(ConfigError::Invalid)?;
        let data = toml::to_string_pretty(self).map_err(ConfigError::Encode)?;
        let path = path.as_ref();
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;

        let mut temp = tempfile::Builder::new()
            .prefix(".trgb-config-")
            .tempfile_in(parent)?;
        temp.write_all(data.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), Vec<ValidationProblem>> {
        let mut problems = Vec::new();
        let mut report = |field: &str, message| {
            problems.push(ValidationProblem {
                field: field.to_owned(),
                message,
            });
        };

        if self.version != VERSION {
            report("version", "Only configuration version 1 is supported");
        }
        if !(MIN_POINTS..=MAX_POINTS).contains(&self.curve.points.len()) {
            report("curve.points", "Use 2 to 8 points");
        }

        for (i, point) in self.curve.points.iter().enumerate() {
            if !(MIN_TEMP_C..=MAX_TEMP_C).contains(&point.tctl_c) {
                report(
                    &format!("curve.points[{i}].tctl_c"),
                    "Use a temperature from 30 to 100 °C",
                );
            }
            if !(0.0..=1.0).contains(&point.heat) {
                report(
                    &format!("curve.points[{i}].heat"),
                    "Use a heat value from 0 to 1",
                );
            }
            if let Some(previous) = i.checked_sub(1).map(|j| self.curve.points[j])
                && previous.tctl_c.is_finite()
                && point.tctl_c.is_finite()
            {
                let gap = point.tctl_c - previous.tctl_c;
                if gap < 0.0 {
                    report(
                        &format!("curve.points[{i}].tctl_c"),
                        "Sort points by increasing temperature",
                    );
                } else if gap < MIN_POINT_GAP_C {
                    report(
                        &format!("curve.points[{i}].tctl_c"),
                        "Leave at least 1 °C between points",
                    );
                }
            }
        }

        let response = &self.response;
        if !(MIN_POLL_MS..=MAX_POLL_MS).contains(&response.poll_ms) {
            report("response.poll_ms", "Use a poll interval from 20 to 1000 ms");
        }
        if !(0.0..=MAX_RISE_TAU_S).contains(&response.rise_tau_s) {
            report("response.rise_tau_s", "Use a rise time from 0 to 5 s");
        }
        if !(0.0..=MAX_FALL_TAU_S).contains(&response.fall_tau_s) {
            report("response.fall_tau_s", "Use a fall time from 0 to 10 s");
        }
        if response.cpu_usage_boost_pct > MAX_CPU_USAGE_BOOST_PCT {
            report(
                "response.cpu_usage_boost_pct",
                "Use a CPU usage boost from 0 to 100%",
            );
        }

        let alarm = &self.alarm;
        if !alarm.flash_at_c.is_finite() {
            report("alarm.flash_at_c", "Use a finite temperature");
        }
        if !alarm.clear_below_c.is_finite() {
            report("alarm.clear_below_c", "Use a finite temperature");
        }
        if !alarm.hold_s.is_finite() || alarm.hold_s < 0.0 {
            report("alarm.hold_s", "Use a finite hold time of at least 0 s");
        }
        if alarm.flash_at_c.is_finite()
            && alarm.clear_below_c.is_finite()
            && alarm.clear_below_c >= alarm.flash_at_c
        {
            report(
                "alarm.clear_below_c",
                "Set the clear temperature below the flash temperature",
            );
        }

        let headers = &self.headers;
        if ![
            headers.jrainbow1,
            headers.jrainbow2,
            headers.jrgb1,
            headers.jrgb2,
            headers.onboard,
        ]
        .into_iter()
        .any(|enabled| enabled)
        {
            report("headers", "Select at least one header or the on-board LEDs");
        }

        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }
}

fn default_path_from(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Result<PathBuf, ConfigError> {
    xdg.filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|path| path.is_absolute())
                .map(|path| path.join(".config"))
        })
        .map(|path| path.join("trgb/config.toml"))
        .ok_or(ConfigError::NoConfigDirectory)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn documented_config_matches_defaults() {
        let documented = r#"
version = 1
[curve]
preset = "balanced"
points = [[70.0, 0.0], [79.0, 0.5], [88.0, 1.0]]
[response]
poll_ms = 100
rise_tau_s = 0.25
fall_tau_s = 1.0
[alarm]
enabled = false
flash_at_c = 95.0
hold_s = 10.0
clear_below_c = 92.0
[headers]
jrainbow1 = true
jrainbow2 = true
jrgb1 = true
jrgb2 = true
onboard = true
"#;
        let parsed: Config = toml::from_str(documented).unwrap();
        assert_eq!(parsed, Config::default());
        assert_eq!(parsed.validate(), Ok(()));
    }

    #[test]
    fn hand_edited_file_round_trips_and_save_replaces_its_inode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = r#"
# This comment belongs to the user.
version = 1
[curve]
preset = "custom"
points = [[38, 0], [77.5, 0.625], [91, 1]] # mix of integers and floats
[response]
poll_ms = 250
[alarm]
enabled = false
[headers]
jrgb2 = false
"#;
        fs::write(&path, original).unwrap();
        let mut old_reader = fs::File::open(&path).unwrap();
        let mut config = Config::load(&path).unwrap();
        assert_eq!(config.curve.preset, Preset::Custom);
        assert_eq!(config.curve.points[1], Point::new(77.5, 0.625));
        assert_eq!(config.response.poll_ms, 250);
        assert_eq!(config.response.fall_tau_s, 1.0);
        assert!(!config.alarm.enabled);
        assert!(!config.headers.jrgb2);
        assert!(config.headers.jrgb1);

        config.response.poll_ms = 200;
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);

        let mut old_bytes = String::new();
        old_reader.read_to_string(&mut old_bytes).unwrap();
        assert_eq!(old_bytes, original);
    }

    #[test]
    fn missing_file_returns_defaults_and_save_creates_parents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings/trgb/config.toml");
        let config = Config::default();
        assert_eq!(Config::load(&path).unwrap(), config);
        assert!(!path.exists());
        config.save(&path).unwrap();
        assert!(path.is_file());
        assert_eq!(Config::load(&path).unwrap(), config);
    }

    #[test]
    fn failed_save_preserves_existing_file_and_removes_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = b"# keep this file\nversion = 1\n";
        fs::write(&path, original).unwrap();
        let invalid = Config {
            version: 0,
            ..Config::default()
        };
        assert!(matches!(invalid.save(&path), Err(ConfigError::Invalid(_))));
        assert_eq!(fs::read(&path).unwrap(), original);

        let target_dir = dir.path().join("a-directory");
        fs::create_dir(&target_dir).unwrap();
        assert!(matches!(
            Config::default().save(&target_dir),
            Err(ConfigError::Io(_))
        ));
        assert!(target_dir.is_dir());
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }

    #[test]
    fn malformed_unsupported_and_unknown_settings_are_not_treated_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for data in ["version = [", "[response]\npool_ms = 100\n"] {
            fs::write(&path, data).unwrap();
            assert!(matches!(Config::load(&path), Err(ConfigError::Parse(_))));
        }
        fs::write(&path, "version = 2").unwrap();
        assert!(matches!(
            Config::load(&path),
            Err(ConfigError::Invalid(problems)) if problems[0].field == "version"
        ));
    }

    #[test]
    fn validation_aggregates_problems_with_row_and_field_identifiers() {
        let config = Config {
            version: 2,
            curve: Curve {
                preset: Preset::Custom,
                points: vec![
                    Point::new(113.0, 0.0),
                    Point::new(40.0, -0.1),
                    Point::new(40.5, f64::NAN),
                    Point::new(f64::INFINITY, 1.0),
                ],
            },
            response: Response {
                poll_ms: 19,
                rise_tau_s: 5.01,
                fall_tau_s: f64::NAN,
                cpu_usage_boost_pct: 101,
                indigo_at_limit: false,
            },
            alarm: Alarm {
                enabled: true,
                flash_at_c: 95.0,
                hold_s: -0.1,
                clear_below_c: 95.0,
            },
            headers: Headers {
                jrainbow1: false,
                jrainbow2: false,
                jrgb1: false,
                jrgb2: false,
                onboard: false,
            },
        };
        let problems = config.validate().unwrap_err();
        let fields: Vec<_> = problems
            .iter()
            .map(|problem| problem.field.as_str())
            .collect();
        assert_eq!(
            fields,
            [
                "version",
                "curve.points[0].tctl_c",
                "curve.points[1].heat",
                "curve.points[1].tctl_c",
                "curve.points[2].heat",
                "curve.points[2].tctl_c",
                "curve.points[3].tctl_c",
                "response.poll_ms",
                "response.rise_tau_s",
                "response.fall_tau_s",
                "response.cpu_usage_boost_pct",
                "alarm.hold_s",
                "alarm.clear_below_c",
                "headers",
            ]
        );
        assert!(problems.iter().all(|problem| !problem.message.is_empty()));
    }

    #[test]
    fn validates_minimum_and_maximum_point_counts_and_inclusive_limits() {
        let mut config = Config {
            curve: Curve {
                preset: Preset::Custom,
                points: vec![Point::new(30.0, 0.0), Point::new(31.0, 1.0)],
            },
            response: Response {
                poll_ms: 20,
                rise_tau_s: 0.0,
                fall_tau_s: 0.0,
                cpu_usage_boost_pct: 0,
                indigo_at_limit: false,
            },
            ..Config::default()
        };
        assert_eq!(config.validate(), Ok(()));
        config.response = Response {
            poll_ms: 1000,
            rise_tau_s: 5.0,
            fall_tau_s: 10.0,
            cpu_usage_boost_pct: 100,
            indigo_at_limit: true,
        };
        config.curve.points = (0..8)
            .map(|i| Point::new(30.0 + f64::from(i) * 10.0, 0.0))
            .collect();
        assert_eq!(config.validate(), Ok(()));
        config.curve.points.insert(1, Point::new(35.0, 0.0));
        assert!(matches!(config.validate(), Err(problems) if problems[0].field == "curve.points"));
        config.curve.points.clear();
        assert!(matches!(config.validate(), Err(problems) if problems[0].field == "curve.points"));
    }

    #[test]
    fn respects_absolute_xdg_path_with_home_fallback() {
        let home = PathBuf::from("/home/example");
        let xdg = PathBuf::from("/custom/settings");
        assert_eq!(
            default_path_from(Some(xdg), Some(home.clone())).unwrap(),
            Path::new("/custom/settings/trgb/config.toml"),
        );
        for invalid in [None, Some(PathBuf::new()), Some(PathBuf::from("relative"))] {
            assert_eq!(
                default_path_from(invalid, Some(home.clone())).unwrap(),
                Path::new("/home/example/.config/trgb/config.toml"),
            );
        }
        assert!(matches!(
            default_path_from(None, None),
            Err(ConfigError::NoConfigDirectory)
        ));
    }
}

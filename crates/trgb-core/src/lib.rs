//! Shared models and hardware interfaces for trgb.

pub mod alarm;
pub mod colour;
pub mod config;
pub mod cpu_usage;
pub mod curve;
pub mod device;
pub mod engine;
pub mod filter;
#[cfg(target_os = "macos")]
mod macos;
pub mod mystic185;
pub mod protocol;
pub mod runtime;
#[cfg(target_os = "linux")]
pub mod sensor;
#[cfg(target_os = "macos")]
#[path = "sensor_macos.rs"]
pub mod sensor;

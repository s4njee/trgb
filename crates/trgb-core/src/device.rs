//! Backends for the supported MSI Mystic Light HID feature report.

use std::io;

use crate::mystic185::{BoardLayout, Report, SAVE_OFFSET};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::MysticDevice;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::MysticDevice;

fn validate_write(layout: &BoardLayout, original: &Report, report: &mut Report) -> io::Result<()> {
    report[SAVE_OFFSET] = 0;
    for (i, (&byte, &base_byte)) in report.iter().zip(original).enumerate() {
        if byte != base_byte && i != SAVE_OFFSET && !layout.can_change_byte(i) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unexpected byte changed in Mystic Light report",
            ));
        }
    }
    Ok(())
}

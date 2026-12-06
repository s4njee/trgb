//! Linux k10temp Tctl discovery and sampling.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

#[derive(Debug)]
pub struct TctlSensor {
    file: File,
}

impl TctlSensor {
    pub fn discover() -> io::Result<Self> {
        Self::discover_in(Path::new("/sys/class/hwmon"))
    }

    fn discover_in(hwmon: &Path) -> io::Result<Self> {
        for entry in fs::read_dir(hwmon)?.flatten() {
            let dir = entry.path();
            if fs::read_to_string(dir.join("name")).is_ok_and(|name| name.trim() == "k10temp") {
                match File::open(dir.join("temp1_input")) {
                    Ok(file) => return Ok(Self { file }),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "k10temp Tctl sensor not found",
        ))
    }

    pub fn read_celsius(&self) -> io::Result<f64> {
        let mut data = [0; 32];
        let n = loop {
            match self.file.read_at(&mut data, 0) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => break result?,
            }
        };
        let millidegrees = str::from_utf8(&data[..n])
            .ok()
            .and_then(|text| text.trim().parse::<i32>().ok())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid k10temp Tctl sample")
            })?;
        Ok(f64::from(millidegrees) / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_k10temp_name_and_rereads_the_held_fd_from_offset_zero() {
        let root = tempfile::tempdir().unwrap();
        let decoy = root.path().join("hwmon0");
        fs::create_dir(&decoy).unwrap();
        fs::write(decoy.join("name"), "amdgpu\n").unwrap();
        fs::write(decoy.join("temp1_input"), "42000\n").unwrap();

        let sensor_dir = root.path().join("hwmon17");
        fs::create_dir(&sensor_dir).unwrap();
        fs::write(sensor_dir.join("name"), "k10temp\n").unwrap();
        let reading = sensor_dir.join("temp1_input");
        fs::write(&reading, "76250\n").unwrap();
        let sensor = TctlSensor::discover_in(root.path()).unwrap();
        assert_eq!(sensor.read_celsius().unwrap(), 76.25);
        assert_eq!(sensor.read_celsius().unwrap(), 76.25);
        fs::write(&reading, "80000\n").unwrap();
        assert_eq!(sensor.read_celsius().unwrap(), 80.0);
        fs::write(&reading, "80?\n").unwrap();
        assert_eq!(
            sensor.read_celsius().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

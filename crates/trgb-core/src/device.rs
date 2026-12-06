//! Linux hidraw discovery and feature I/O for the supported Mystic Light controller.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::path::{Path, PathBuf};

use crate::mystic185::{BoardLayout, MSI_VENDOR_ID, REPORT_ID, REPORT_LEN, Report, SAVE_OFFSET};

const USB_BUS: u32 = 0x0003;

#[repr(C)]
#[derive(Default)]
struct HidrawDevInfo {
    bus: u32,
    vendor: i16,
    product: i16,
}

nix::ioctl_read!(get_info, b'H', 0x03, HidrawDevInfo);
nix::ioctl_readwrite_buf!(set_feature, b'H', 0x06, u8);
nix::ioctl_readwrite_buf!(get_feature, b'H', 0x07, u8);

#[derive(Debug)]
pub struct MysticDevice {
    file: File,
    node: PathBuf,
    layout: &'static BoardLayout,
    original: Report,
}

impl AsFd for MysticDevice {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

impl MysticDevice {
    pub fn discover() -> io::Result<Self> {
        let (node, layout) = find_node(Path::new("/sys/class/hidraw"), Path::new("/dev"))?;
        let file = OpenOptions::new().read(true).write(true).open(&node)?;
        let mut info = HidrawDevInfo::default();

        // SAFETY: the file remains open and info matches struct hidraw_devinfo.
        unsafe { get_info(file.as_raw_fd(), &mut info) }?;
        if info.bus != USB_BUS
            || info.vendor as u16 != MSI_VENDOR_ID
            || info.product as u16 != layout.product_id
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "hidraw device changed during discovery",
            ));
        }

        let original = read_report(&file)?;
        Ok(Self {
            file,
            node,
            layout,
            original,
        })
    }

    pub fn node(&self) -> &Path {
        &self.node
    }

    pub fn layout(&self) -> &'static BoardLayout {
        self.layout
    }

    pub fn original_report(&self) -> &Report {
        &self.original
    }

    pub fn get_report(&self) -> io::Result<Report> {
        read_report(&self.file)
    }

    pub fn set_report(&self, report: &Report) -> io::Result<()> {
        let mut report = *report;
        validate_write(self.layout, &self.original, &mut report)?;

        // SAFETY: the file remains open and the report lives through the call.
        let n = unsafe { set_feature(self.file.as_raw_fd(), &mut report) }?;
        if n != REPORT_LEN as i32 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "short Mystic Light feature write",
            ));
        }
        Ok(())
    }

    pub fn restore(&self) -> io::Result<()> {
        self.set_report(&self.original)
    }
}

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

fn read_report(file: &File) -> io::Result<Report> {
    let mut report = [0; REPORT_LEN];
    report[0] = REPORT_ID;

    // SAFETY: the file remains open and report is a live buffer of REPORT_LEN bytes.
    let n = unsafe { get_feature(file.as_raw_fd(), &mut report) }?;
    if n != REPORT_LEN as i32 || report[0] != REPORT_ID {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "wrong Mystic Light feature report ID or length",
        ));
    }
    Ok(report)
}

fn board_from_uevent(uevent: &str) -> Option<&'static BoardLayout> {
    let id = uevent
        .lines()
        .find_map(|line| line.strip_prefix("HID_ID="))?;
    let (bus, remainder) = id.split_once(':')?;
    let (vendor, product) = remainder.split_once(':')?;
    if u32::from_str_radix(bus, 16).ok()? != USB_BUS
        || u16::from_str_radix(vendor, 16).ok()? != MSI_VENDOR_ID
    {
        return None;
    }
    BoardLayout::for_product(u16::from_str_radix(product, 16).ok()?)
}

fn find_node(hidraw: &Path, dev: &Path) -> io::Result<(PathBuf, &'static BoardLayout)> {
    for entry in fs::read_dir(hidraw)?.flatten() {
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|name| name.strip_prefix("hidraw"))
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        if let Ok(uevent) = fs::read_to_string(entry.path().join("device/uevent"))
            && let Some(layout) = board_from_uevent(&uevent)
        {
            return Ok((dev.join(name), layout));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "MSI Mystic Light 1462:7d78 not found",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_or_malformed_hid_ids() {
        for id in [
            "0005:00001462:00007D78",
            "0003:00001463:00007D78",
            "0003:00001462:00007D79",
            "0003:00001462:00007D780",
            "0003:00001462",
        ] {
            assert!(board_from_uevent(&format!("HID_ID={id}\n")).is_none());
        }
        assert_eq!(
            board_from_uevent("HID_ID=0003:00001462:00007d78\n")
                .unwrap()
                .product_id,
            0x7D78
        );
    }

    #[test]
    fn discovery_uses_hid_id_rather_than_a_fixed_node_number() {
        let dir = tempfile::tempdir().unwrap();
        for (node, id) in [
            ("hidraw2", "0003:00001462:00007D79"),
            ("hidraw12", "0003:00001462:00007D78"),
        ] {
            let device = dir.path().join(node).join("device");
            fs::create_dir_all(&device).unwrap();
            fs::write(
                device.join("uevent"),
                format!("DRIVER=hid-generic\nHID_ID={id}\n"),
            )
            .unwrap();
        }
        let (node, layout) = find_node(dir.path(), Path::new("/dev")).unwrap();
        assert_eq!(node, Path::new("/dev/hidraw12"));
        assert_eq!(layout.product_id, 0x7D78);
    }

    #[test]
    fn proposed_writes_cannot_change_report_id_or_unowned_zone_bytes() {
        let layout = BoardLayout::for_product(0x7D78).unwrap();
        let mut original = [0; REPORT_LEN];
        original[0] = REPORT_ID;
        original[SAVE_OFFSET] = 1;

        let mut changed = original;
        changed[1] = 1;
        assert!(validate_write(layout, &original, &mut changed).is_ok());
        assert_eq!(changed[SAVE_OFFSET], 0);

        for illegal in [0, 5, 11, 53, 64, 183] {
            let mut changed = original;
            changed[illegal] ^= 1;
            assert_eq!(
                validate_write(layout, &original, &mut changed)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}

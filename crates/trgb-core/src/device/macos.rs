//! Synchronous IOKit feature reports. No exclusive grab or firmware save.

use std::ffi::{CStr, c_void};
use std::io;
use std::ptr::{self, NonNull};

use super::validate_write;
use crate::mystic185::{BoardLayout, MSI_VENDOR_ID, REPORT_ID, REPORT_LEN, Report};

type CfRef = *const c_void;
const UTF8: u32 = 0x0800_0100;
const CF_SINT_32: isize = 3;
const FEATURE: u32 = 2;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: CfRef);
    fn CFGetTypeID(value: CfRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithCString(allocator: CfRef, text: *const i8, encoding: u32) -> CfRef;
    fn CFEqual(a: CfRef, b: CfRef) -> u8;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(value: CfRef, kind: isize, result: *mut c_void) -> u8;
    fn CFSetGetCount(set: CfRef) -> isize;
    fn CFSetGetValues(set: CfRef, values: *mut CfRef);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDManagerCreate(allocator: CfRef, options: u32) -> CfRef;
    fn IOHIDManagerSetDeviceMatching(manager: CfRef, matching: CfRef);
    fn IOHIDManagerCopyDevices(manager: CfRef) -> CfRef;
    fn IOHIDDeviceGetProperty(device: CfRef, key: CfRef) -> CfRef;
    fn IOHIDDeviceGetService(device: CfRef) -> u32;
    fn IOHIDDeviceCreate(allocator: CfRef, service: u32) -> CfRef;
    fn IOHIDDeviceOpen(device: CfRef, options: u32) -> i32;
    fn IOHIDDeviceClose(device: CfRef, options: u32) -> i32;
    fn IOHIDDeviceGetReport(
        device: CfRef,
        kind: u32,
        report_id: isize,
        bytes: *mut u8,
        len: *mut isize,
    ) -> i32;
    fn IOHIDDeviceSetReport(
        device: CfRef,
        kind: u32,
        report_id: isize,
        bytes: *const u8,
        len: isize,
    ) -> i32;
}

#[derive(Debug)]
struct OwnedCf(NonNull<c_void>);

impl OwnedCf {
    // Only for references returned by a Create or Copy function.
    fn owned(raw: CfRef) -> Option<Self> {
        NonNull::new(raw.cast_mut()).map(Self)
    }

    fn raw(&self) -> CfRef {
        self.0.as_ptr()
    }

    fn string(value: &CStr) -> io::Result<Self> {
        // SAFETY: value is a terminated UTF-8 literal in every call.
        Self::owned(unsafe { CFStringCreateWithCString(ptr::null(), value.as_ptr(), UTF8) })
            .ok_or_else(|| io::Error::other("cannot allocate HID property name"))
    }
}

impl Drop for OwnedCf {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns exactly one reference.
        unsafe { CFRelease(self.raw()) };
    }
}

#[derive(Debug)]
pub struct MysticDevice {
    device: OwnedCf,
    layout: &'static BoardLayout,
    original: Report,
}

impl MysticDevice {
    pub fn discover() -> io::Result<Self> {
        // SAFETY: the manager and device set are owned CF objects. The
        // enumerated devices stay borrowed from the set until it is dropped.
        let manager = OwnedCf::owned(unsafe { IOHIDManagerCreate(ptr::null(), 0) })
            .ok_or_else(|| io::Error::other("cannot create HID manager"))?;
        unsafe { IOHIDManagerSetDeviceMatching(manager.raw(), ptr::null()) };
        let Some(devices) = OwnedCf::owned(unsafe { IOHIDManagerCopyDevices(manager.raw()) })
        else {
            return Err(not_found());
        };
        let mut values = vec![ptr::null(); unsafe { CFSetGetCount(devices.raw()) } as usize];
        if !values.is_empty() {
            // SAFETY: values contains one pointer slot for each member.
            unsafe { CFSetGetValues(devices.raw(), values.as_mut_ptr()) };
        }
        let vendor = OwnedCf::string(c"VendorID")?;
        let product = OwnedCf::string(c"ProductID")?;
        let transport = OwnedCf::string(c"Transport")?;
        let usb = OwnedCf::string(c"USB")?;
        let mut last_error = not_found();
        for device in values.into_iter().filter(|device| !device.is_null()) {
            if number_property(device, &vendor) != Some(MSI_VENDOR_ID)
                || !string_property_equals(device, &transport, &usb)
            {
                continue;
            }
            let Some(layout) = number_property(device, &product).and_then(BoardLayout::for_product)
            else {
                continue;
            };
            // SAFETY: the enumerated device is alive. IOHIDDeviceCreate
            // returns a separate owned reference for this connection.
            let service = unsafe { IOHIDDeviceGetService(device) };
            let Some(device) = OwnedCf::owned(unsafe { IOHIDDeviceCreate(ptr::null(), service) })
            else {
                continue;
            };
            if let Err(error) = status("open", unsafe { IOHIDDeviceOpen(device.raw(), 0) }) {
                last_error = error;
                continue;
            }
            let mut found = Self {
                device,
                layout,
                original: [0; REPORT_LEN],
            };
            match found.get_report() {
                Ok(report) => {
                    found.original = report;
                    return Ok(found);
                }
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    pub fn layout(&self) -> &'static BoardLayout {
        self.layout
    }

    pub fn original_report(&self) -> &Report {
        &self.original
    }

    pub fn get_report(&self) -> io::Result<Report> {
        let mut report = [0; REPORT_LEN];
        report[0] = REPORT_ID;
        let mut len = REPORT_LEN as isize;
        // SAFETY: device is open and the buffer is valid for the indicated
        // size. A numbered feature report includes its ID in the buffer.
        status("read feature report", unsafe {
            IOHIDDeviceGetReport(
                self.device.raw(),
                FEATURE,
                isize::from(REPORT_ID),
                report.as_mut_ptr(),
                &mut len,
            )
        })?;
        if len != REPORT_LEN as isize || report[0] != REPORT_ID {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "wrong Mystic Light feature report ID or length",
            ));
        }
        Ok(report)
    }

    pub fn set_report(&self, report: &Report) -> io::Result<()> {
        let mut bytes = *report;
        validate_write(self.layout, &self.original, &mut bytes)?;
        // SAFETY: checked board, report ID/length and writable bytes, and
        // IOHIDDeviceSetReport consumes the buffer synchronously.
        status("write feature report", unsafe {
            IOHIDDeviceSetReport(
                self.device.raw(),
                FEATURE,
                isize::from(REPORT_ID),
                bytes.as_ptr(),
                REPORT_LEN as isize,
            )
        })
    }

    pub fn restore(&self) -> io::Result<()> {
        self.set_report(&self.original)
    }
}

impl Drop for MysticDevice {
    fn drop(&mut self) {
        // SAFETY: a MysticDevice is only created after a successful open.
        unsafe { IOHIDDeviceClose(self.device.raw(), 0) };
    }
}

fn number_property(device: CfRef, key: &OwnedCf) -> Option<u16> {
    // SAFETY: device and key are live. Only a CFNumber is read into the i32.
    unsafe {
        let property = IOHIDDeviceGetProperty(device, key.raw());
        let mut number = 0i32;
        if property.is_null()
            || CFGetTypeID(property) != CFNumberGetTypeID()
            || CFNumberGetValue(property, CF_SINT_32, (&mut number as *mut i32).cast()) == 0
        {
            return None;
        }
        u16::try_from(number).ok()
    }
}

fn string_property_equals(device: CfRef, key: &OwnedCf, expected: &OwnedCf) -> bool {
    // SAFETY: property is borrowed from the live device.
    unsafe {
        let property = IOHIDDeviceGetProperty(device, key.raw());
        !property.is_null()
            && CFGetTypeID(property) == CFStringGetTypeID()
            && CFEqual(property, expected.raw()) != 0
    }
}

fn status(action: &str, code: i32) -> io::Result<()> {
    if code == 0 {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "IOKit could not {action} (0x{:08x})",
        code as u32
    )))
}

fn not_found() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "supported USB MSI Mystic Light controller not found",
    )
}

//! Read Ryzen package temperature through the AppleSMC-compatible service.

use std::{ffi::c_void, io, mem::size_of};

const CALL_SMC: u32 = 2;
const READ_BYTES: u8 = 5;
const READ_KEY_INFO: u8 = 9;

#[repr(C)]
#[derive(Default)]
struct KeyInfo {
    size: u32,
    data_type: u32,
    attributes: u8,
    _reserved: [u8; 3],
}

#[repr(C)]
#[derive(Default)]
struct SmcCall {
    key: u32,
    version: [u8; 6],
    _alignment: [u8; 2],
    power_limits: [u32; 4],
    key_info: KeyInfo,
    result: u8,
    status: u8,
    command: u8,
    _reserved: u8,
    argument: u32,
    bytes: [u8; 32],
}

const _: () = {
    assert!(size_of::<SmcCall>() == 80);
    assert!(std::mem::offset_of!(SmcCall, key_info) == 28);
    assert!(std::mem::offset_of!(SmcCall, result) == 40);
    assert!(std::mem::offset_of!(SmcCall, bytes) == 48);
};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const i8) -> *mut c_void;
    fn IOServiceGetMatchingService(port: u32, matching: *mut c_void) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, conn: *mut u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOServiceClose(conn: u32) -> i32;
    fn IOConnectCallStructMethod(
        conn: u32,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> i32;
}

#[derive(Debug)]
struct SmcConnection(u32);

impl SmcConnection {
    fn open() -> io::Result<Self> {
        // SAFETY: the matching dictionary is consumed by IOKit.
        let matching = unsafe { IOServiceMatching(c"AppleSMC".as_ptr()) };
        if matching.is_null() {
            return Err(io::Error::other("AppleSMC matching allocation failed"));
        }
        let service = unsafe { IOServiceGetMatchingService(0, matching) };
        if service == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "AppleSMC service unavailable",
            ));
        }
        let mut conn = 0;
        // SAFETY: service is live and conn is a valid out parameter.
        let result = unsafe {
            let result = IOServiceOpen(service, crate::macos::current_task(), 0, &mut conn);
            IOObjectRelease(service);
            result
        };
        if result != 0 || conn == 0 {
            return Err(io::Error::other(format!(
                "cannot open AppleSMC (0x{:08x})",
                result as u32
            )));
        }
        Ok(Self(conn))
    }

    fn call(&self, request: &SmcCall) -> io::Result<SmcCall> {
        let mut response = SmcCall::default();
        let mut size = size_of::<SmcCall>();
        // SAFETY: repr(C) matches the 80-byte AppleSMC call ABI, and both
        // input and output storage live through the synchronous call.
        let result = unsafe {
            IOConnectCallStructMethod(
                self.0,
                CALL_SMC,
                (request as *const SmcCall).cast(),
                size,
                (&mut response as *mut SmcCall).cast(),
                &mut size,
            )
        };
        if result != 0 || size != size_of::<SmcCall>() || response.result != 0 {
            return Err(io::Error::other(format!(
                "AppleSMC read failed (IOKit 0x{:08x}, SMC 0x{:02x})",
                result as u32, response.result
            )));
        }
        Ok(response)
    }
}

impl Drop for SmcConnection {
    fn drop(&mut self) {
        // SAFETY: this connection is owned and closed once.
        unsafe { IOServiceClose(self.0) };
    }
}

#[derive(Debug)]
pub struct TctlSensor {
    smc: SmcConnection,
    key: u32,
}

impl TctlSensor {
    pub fn discover() -> io::Result<Self> {
        let smc = SmcConnection::open()?;
        // SMCAMDProcessor publishes its package reading under both keys.
        for code in [*b"TC0E", *b"TC0P"] {
            let key = u32::from_be_bytes(code);
            let Ok(info) = smc.call(&SmcCall {
                key,
                command: READ_KEY_INFO,
                ..Default::default()
            }) else {
                continue;
            };
            if info.key_info.size == 2
                && info.key_info.data_type == u32::from_be_bytes(*b"sp78")
                && read_celsius(&smc, key).is_ok()
            {
                return Ok(Self { smc, key });
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no valid SMCAMDProcessor package temperature (TC0E or TC0P)",
        ))
    }

    pub fn read_celsius(&self) -> io::Result<f64> {
        read_celsius(&self.smc, self.key)
    }
}

fn read_celsius(smc: &SmcConnection, key: u32) -> io::Result<f64> {
    let value = smc.call(&SmcCall {
        key,
        command: READ_BYTES,
        key_info: KeyInfo {
            size: 2,
            ..Default::default()
        },
        ..Default::default()
    })?;
    let temp = f64::from(i16::from_be_bytes([value.bytes[0], value.bytes[1]])) / 256.0;
    if !(1.0..=120.0).contains(&temp) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid AppleSMC package temperature",
        ));
    }
    Ok(temp)
}

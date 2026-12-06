use trgb_core::device::MysticDevice;
use trgb_core::mystic185::{REPORT_ID, REPORT_LEN};
use trgb_core::sensor::TctlSensor;

#[test]
#[ignore = "requires read access to k10temp and the MS-7D78 board"]
fn reads_the_real_temperature_and_feature_report_without_writing() {
    let sensor = TctlSensor::discover().unwrap();
    let tctl = sensor.read_celsius().unwrap();
    assert!(tctl.is_finite());
    let controller = MysticDevice::discover().unwrap();
    let report = controller.get_report().unwrap();
    assert_eq!(report[0], REPORT_ID);
    assert_eq!(report.len(), REPORT_LEN);
    eprintln!(
        "Tctl {tctl:.3} °C, {}: {}-byte report {:#04X}",
        controller.node().display(),
        report.len(),
        report[0]
    );
}

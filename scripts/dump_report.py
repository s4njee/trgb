#!/usr/bin/env python3
"""Read, but never write, a supported Mystic Light feature report on Linux."""

import fcntl
from pathlib import Path

HID_IDS = {"hid_id=0003:00001462:00007d78", "hid_id=0003:00001462:00007d67"}
REPORT_ID = 0x52
REPORT_LEN = 185

# _IOC(_IOC_READ | _IOC_WRITE, 'H', 0x07, REPORT_LEN) on Linux x86-64.
HIDIOCGFEATURE = (3 << 30) | (REPORT_LEN << 16) | (ord("H") << 8) | 0x07


def read_report():
    for entry in sorted(Path("/sys/class/hidraw").glob("hidraw*")):
        try:
            uevent = (entry / "device/uevent").read_text().lower().splitlines()
        except FileNotFoundError:
            continue
        if not HID_IDS.intersection(uevent):
            continue

        report = bytearray(REPORT_LEN)
        report[0] = REPORT_ID
        with (Path("/dev") / entry.name).open("rb", buffering=0) as device:
            size = fcntl.ioctl(device, HIDIOCGFEATURE, report, True)
        if size != REPORT_LEN or report[0] != REPORT_ID:
            raise ValueError(f"Unexpected feature report length or ID (length {size}, ID {report[0]:#04x})")
        return report
    raise FileNotFoundError("no supported MSI Mystic Light controller was found")


if __name__ == "__main__":
    try:
        data = read_report()
        for offset in range(0, REPORT_LEN, 16):
            print(f"{offset:03d}: {data[offset:offset + 16].hex(' ')}")
    except (OSError, ValueError) as error:
        raise SystemExit(f"dump_report: {error}") from None

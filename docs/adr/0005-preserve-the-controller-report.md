# ADR 0005 — Preserve the controller’s feature report

**Status:** Accepted

**Date:** 2026-12-06

## Context

The supported Mystic Light controller sends all zones in one 185-byte HID feature report. The temperature gauge should change only colours and effects for the selected zones, without saving transient state to flash or overwriting settings unrelated to trgb.

## Decision

Verify the USB device identity and read feature report `0x52` before writing. Use the original report as the template for every write, changing only effect and colour bytes on selected zones. Always force byte 184 to zero. On a clean exit restore the original report with the save flag still clear. On reconnect take a fresh snapshot for the newly opened device.

## Consequences

Unselected zones and bytes such as speed and brightness remain at their captured values. Turning off a zone in trgb restores that zone’s captured state. This is a volatile controller session and assumes no other program writes to the controller at the same time.

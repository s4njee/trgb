# ADR 0004 — Local configuration and daemon socket

**Status:** Accepted

**Date:** 2026-12-06

## Context

The temperature gauge must keep running without a desktop window. The editor needs live telemetry and a way to apply changes without opening the controller itself.

## Decision

The daemon exclusively manages HID. The GUI and daemon share one TOML config, written by atomic replacement. They exchange newline-delimited JSON over an owner-only Unix socket under `XDG_RUNTIME_DIR`. A separate file lock prevents a second daemon from replacing the active socket. The daemon polls clients without blocking, caps concurrent connections at four, and drops clients whose writes would block.

The daemon serves its active config on demand and includes its revision in status, so the editor can tell saved settings from settings actually accepted by the daemon. The preview command never edits the TOML and expires automatically.

## Consequences

The GUI can close while the gauge continues to run. Invalid reloads keep the previous settings. Status traffic is only produced when a client subscribes.

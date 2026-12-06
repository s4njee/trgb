# ADR 0001 — Pin Blackbird’s GUI dependencies

**Status:** Accepted

**Date:** 2026-12-06

## Context

trgb uses Blackbird as its reference for building a Rust desktop app with GPUI and mkit. GPUI is a prerelease dependency and mkit is pinned to a Git revision, so independent upgrades can produce API or type incompatibilities.

## Decision

- Pin `gpui-pre` and `gpui-pre-platform` to `=0.3.5`, with `wayland`, `x11` and `font-kit` enabled on `gpui-pre-platform`.
- Pin mkit to Blackbird’s revision `7d4511a3ae6948ce02e08ed507cc84eab6f2b1ad` with default features disabled.
- Keep these pins in the workspace manifest and activate them in `trgb-app` when the GUI shell is built in T3.1.
- Use Rust 1.98.0 as both trgb’s toolchain and its initial minimum supported version. This matches Blackbird’s pinned build toolchain. Blackbird declares a lower minimum of 1.92, which trgb does not claim to support.

## Consequences

The GUI dependencies can be upgraded alongside Blackbird. The core and daemon do not build or link the GUI stack. The initial lockfile contains only the scaffold crates until T3.1 or another story adds external dependencies.

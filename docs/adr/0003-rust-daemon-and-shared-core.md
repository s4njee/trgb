# ADR 0003 — Rust daemon and shared core

**Status:** Accepted (T2.6 replay parity and resource verification passed)

**Date:** 2026-12-06

## Context

The C prototype validates the controller protocol and tracks temperature with low overhead. The desktop editor also needs curve evaluation and colour mapping. Maintaining those rules separately would let the preview and the LEDs drift apart.

## Decision

Implement the Rust daemon and desktop app on top of `trgb-core`. Give the daemon a synchronous tick engine with an explicit clock input and no GUI or async dependency. Both binaries use the same curve and colour functions. Keep the real temperature filter and alarm running during an LED preview, and let a real alarm override the preview.

## Consequences

Core behaviour can be tested without a controller or a desktop. Moving to Rust depends on demonstrating trace parity and meeting the resource budget in T2.6. Until then, the C prototype remains a working fallback.

# ADR 0002 — Draw the temperature plot with GPUI canvas

**Status:** Accepted

**Date:** 2026-12-06

The temperature curve is not a normalized tone curve. Both end temperatures can
move, heat is clamped beyond them, and real alarm thresholds and live telemetry
must share the same temperature axis. The mkit tone-curve editor cannot express
those rules without changing its interaction model.

Use a GPUI canvas and `PathBuilder` for chart geometry and normal elements for
the labels and accessible knob targets. Use the shared core for interpolation
and RGB in both the plot and hardware output. Cache the plot view independently
of the inspector so unrelated status updates do not rebuild it.

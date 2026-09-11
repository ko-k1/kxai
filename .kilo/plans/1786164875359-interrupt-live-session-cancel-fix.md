# Plan: Fix interrupt notification race during remote observation

## Problem

When a user interrupts a remotely-observed live chat session, a "Attached to live session from another TUI." notification can appear between the two esc presses. This happens because:

1. First esc arms the interrupt (`arm_interrupt()` sets `interrupt_arm_at`)
2. The remote session finishes naturally before the second esc
3. `finish_pending_response()` clears `agent_busy`
4. `monitor_focused_live_chat()` queues a new observation
5. New observation attaches → notification appears
6. User presses esc again → interrupts the new observation

The root cause: `arm_interrupt()` does not set `live_observation_interrupted`, so `monitor_focused_live_chat()` cannot distinguish between "user is about to interrupt" and "normal idle state".

## Fix

### 1. Set suppression flag when interrupt is armed

In `apps/tui/src/model/chat/events.rs`, modify `arm_interrupt()` to set `live_observation_interrupted = true` when `remote_observation` is true. This prevents `monitor_focused_live_chat()` from queuing a new observation while the user is in the interrupt sequence.

### 2. Clear expired suppression in monitor

In `apps/tui/src/app/chat.rs`, modify `monitor_focused_live_chat()` to clear `live_observation_interrupted` when the interrupt arm has expired (`is_interrupt_armed()` is false). This ensures that if the user arms accidentally and the observation finishes naturally, normal observation can resume after the 2-second window.

## Files to modify

- `apps/tui/src/model/chat/events.rs` — `arm_interrupt()`: set `live_observation_interrupted = true` for remote observations
- `apps/tui/src/app/chat.rs` — `monitor_focused_live_chat()`: clear `live_observation_interrupted` when interrupt arm has expired

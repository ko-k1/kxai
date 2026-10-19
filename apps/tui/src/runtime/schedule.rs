//! Frame scheduling, input batching, and render metrics for the TUI loop.
//!
//! WHY: time-based decisions (maintenance/probe/frame deadlines, event
//! coalescing) are pure logic over `Instant`; isolating them from terminal
//! lifecycle keeps them unit-testable without a terminal and shrinks
//! `runtime.rs` toward just the event loop.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{Event, MouseEventKind};

use super::DIAGNOSTIC_LOG_INTERVAL;

pub(crate) const MAINTENANCE_INTERVAL: Duration = Duration::from_millis(100);
const MIN_TERMINAL_POLL_WAIT: Duration = Duration::from_millis(1);
const EVENT_BATCH_BUDGET: Duration = Duration::from_millis(2);
const MAX_EVENT_BATCH: usize = 256;
/// Draw-time samples kept per diagnostic interval for the p99.
///
/// WHY: bounded so a stalled log interval cannot grow the buffer; 4096 covers
/// a 5-second interval at 240 fps with room to spare.
const MAX_DRAW_SAMPLES: usize = 4096;

pub(crate) struct FrameSchedule {
    fps: u16,
    pub(crate) frame_interval: Duration,
    next_maintenance: Instant,
    next_probe: Instant,
    pub(crate) next_frame: Instant,
    pub(crate) render_pending: bool,
    high_frequency: bool,
}

impl FrameSchedule {
    pub(crate) fn new(now: Instant, fps: u16) -> Self {
        Self {
            fps,
            frame_interval: frame_interval(fps),
            next_maintenance: now,
            next_probe: now,
            next_frame: now,
            render_pending: true,
            high_frequency: false,
        }
    }

    pub(crate) fn maintenance_due(&self, now: Instant) -> bool {
        now >= self.next_maintenance
    }

    pub(crate) fn maintenance_processed(&mut self, now: Instant) {
        self.next_maintenance =
            advance_anchored_deadline(self.next_maintenance, MAINTENANCE_INTERVAL, now);
    }

    pub(crate) fn set_high_frequency(&mut self, active: bool, now: Instant) {
        if active && !self.high_frequency {
            self.next_probe = now;
        }
        self.high_frequency = active;
    }

    pub(crate) fn probe_due(&self, now: Instant) -> bool {
        self.high_frequency && now >= self.next_probe
    }

    pub(crate) fn probe_processed(&mut self, now: Instant) {
        self.next_probe = advance_anchored_deadline(self.next_probe, self.frame_interval, now);
    }

    pub(crate) fn request_render(&mut self) -> bool {
        let coalesced = self.render_pending;
        self.render_pending = true;
        coalesced
    }

    pub(crate) fn request_immediate_render(&mut self, now: Instant) -> bool {
        let coalesced = self.render_pending;
        self.render_pending = true;
        self.next_frame = now;
        coalesced
    }

    pub(crate) fn frame_due(&self, now: Instant) -> bool {
        self.render_pending && now >= self.next_frame
    }

    pub(crate) fn frame_rendered(&mut self, now: Instant) -> u64 {
        let missed = now.saturating_duration_since(self.next_frame).as_nanos()
            / self.frame_interval.as_nanos();
        self.render_pending = false;
        self.next_frame = advance_anchored_deadline(self.next_frame, self.frame_interval, now);
        missed.try_into().unwrap_or(u64::MAX)
    }

    pub(crate) fn reconfigure(&mut self, fps: u16, now: Instant) {
        if self.fps == fps {
            return;
        }
        self.fps = fps;
        self.frame_interval = frame_interval(fps);
        self.next_probe = now;
        self.next_frame = now;
        self.render_pending = true;
    }

    pub(crate) fn wait_timeout(&self, now: Instant) -> Duration {
        let mut deadline = self.next_maintenance;
        if self.high_frequency {
            deadline = deadline.min(self.next_probe);
        }
        if self.render_pending {
            deadline = deadline.min(self.next_frame);
        }
        clamp_terminal_poll_wait(deadline.saturating_duration_since(now))
    }
}

pub(crate) fn frame_interval(fps: u16) -> Duration {
    Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(fps.max(1))))
}

fn advance_anchored_deadline(deadline: Instant, interval: Duration, now: Instant) -> Instant {
    let intervals = now
        .saturating_duration_since(deadline)
        .as_nanos()
        .checked_div(interval.as_nanos())
        .unwrap_or(0)
        .saturating_add(1);
    u32::try_from(intervals).map_or(now + interval, |intervals| {
        deadline + interval.saturating_mul(intervals)
    })
}

pub(crate) fn clamp_terminal_poll_wait(wait: Duration) -> Duration {
    if !wait.is_zero() && wait < MIN_TERMINAL_POLL_WAIT {
        MIN_TERMINAL_POLL_WAIT
    } else {
        wait
    }
}

#[derive(Default)]
pub(crate) struct EventBatch {
    pub(crate) events: Vec<Event>,
    pub(crate) coalesced_events: u64,
    pub(crate) total_events: usize,
}

impl EventBatch {
    pub(crate) fn push(&mut self, event: Event) {
        self.total_events = self.total_events.saturating_add(1);
        let replaceable = matches!(
            event,
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Moved
        ) || matches!(event, Event::Resize(_, _));
        let replaces_last = replaceable
            && self.events.last().is_some_and(|previous| {
                matches!(
                    (previous, &event),
                    (Event::Mouse(left), Event::Mouse(right))
                        if left.kind == MouseEventKind::Moved
                            && right.kind == MouseEventKind::Moved
                ) || matches!(
                    (previous, &event),
                    (Event::Resize(_, _), Event::Resize(_, _))
                )
            });
        if replaces_last {
            if let Some(last) = self.events.last_mut() {
                *last = event;
                self.coalesced_events = self.coalesced_events.saturating_add(1);
            }
        } else {
            self.events.push(event);
        }
    }
}

pub(crate) fn read_event_batch(first: Event) -> io::Result<EventBatch> {
    let started = Instant::now();
    let mut batch = EventBatch::default();
    batch.push(first);
    while batch.total_events < MAX_EVENT_BATCH
        && started.elapsed() < EVENT_BATCH_BUDGET
        && crossterm::event::poll(Duration::ZERO)?
    {
        batch.push(crossterm::event::read()?);
    }
    Ok(batch)
}

pub(crate) struct RenderMetrics {
    started: Instant,
    rendered_frames: u64,
    coalesced_frames: u64,
    coalesced_events: u64,
    late_frames: u64,
    total_draw_time: Duration,
    max_draw_time: Duration,
    draw_samples: Vec<Duration>,
    largest_input_batch: usize,
}

impl RenderMetrics {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            started: now,
            rendered_frames: 0,
            coalesced_frames: 0,
            coalesced_events: 0,
            late_frames: 0,
            total_draw_time: Duration::ZERO,
            max_draw_time: Duration::ZERO,
            draw_samples: Vec::new(),
            largest_input_batch: 0,
        }
    }

    pub(crate) fn request(&mut self, coalesced: bool) {
        self.coalesced_frames += u64::from(coalesced);
    }

    pub(crate) fn input_batch(&mut self, size: usize, coalesced_events: u64) {
        self.largest_input_batch = self.largest_input_batch.max(size);
        self.coalesced_events = self.coalesced_events.saturating_add(coalesced_events);
    }

    pub(crate) fn frame(&mut self, draw_time: Duration, missed: u64) {
        self.rendered_frames = self.rendered_frames.saturating_add(1);
        self.late_frames = self.late_frames.saturating_add(missed);
        self.total_draw_time = self.total_draw_time.saturating_add(draw_time);
        self.max_draw_time = self.max_draw_time.max(draw_time);
        if self.draw_samples.len() < MAX_DRAW_SAMPLES {
            self.draw_samples.push(draw_time);
        }
    }

    pub(crate) fn log_if_due(&mut self, now: Instant) {
        if now.saturating_duration_since(self.started) < DIAGNOSTIC_LOG_INTERVAL {
            return;
        }
        let average_draw_us = if self.rendered_frames == 0 {
            0
        } else {
            self.total_draw_time.as_micros() / u128::from(self.rendered_frames)
        };
        tracing::debug!(
            rendered_frames = self.rendered_frames,
            coalesced_frames = self.coalesced_frames,
            coalesced_events = self.coalesced_events,
            late_frames = self.late_frames,
            average_draw_us,
            p99_draw_us = percentile(&mut self.draw_samples, 99).as_micros(),
            max_draw_us = self.max_draw_time.as_micros(),
            largest_input_batch = self.largest_input_batch,
            "TUI render metrics"
        );
        *self = Self::new(now);
    }
}

/// The `pct`th percentile (nearest rank) of `samples`, reordering them.
fn percentile(samples: &mut [Duration], pct: usize) -> Duration {
    if samples.is_empty() {
        return Duration::ZERO;
    }
    let rank = (samples.len() * pct.min(100)).div_ceil(100).max(1) - 1;
    *samples.select_nth_unstable(rank).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_uses_nearest_rank() {
        let ms = Duration::from_millis;
        let mut samples = (1..=100).rev().map(ms).collect::<Vec<_>>();
        assert_eq!(percentile(&mut samples, 99), ms(99));
        assert_eq!(percentile(&mut samples, 50), ms(50));
        assert_eq!(percentile(&mut [ms(7)], 99), ms(7));
        assert_eq!(percentile(&mut [], 99), Duration::ZERO);
    }

    #[test]
    fn draw_samples_stay_bounded() {
        let mut metrics = RenderMetrics::new(Instant::now());
        for _ in 0..MAX_DRAW_SAMPLES + 10 {
            metrics.frame(Duration::from_millis(1), 0);
        }
        assert_eq!(metrics.draw_samples.len(), MAX_DRAW_SAMPLES);
        assert_eq!(metrics.rendered_frames, MAX_DRAW_SAMPLES as u64 + 10);
    }
}

//! Rendering sequencer: repeats patterns with fractional-second delays,
//! optional transition fills (dark / solid color / pattern), and list-level loops.

use crate::filler::{create_filler, FillerEvent, FrameContext, FrameFiller, PatternKind};
use crate::framebuffer::{FrameBuffer, MatrixMapper, Rgb};
use std::time::Duration;

/// Repeat policy for an individual step or an entire `PatternSequence`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatCount {
    Times(usize),
    Infinite,
}

/// Fill shown before advancing from one sequence step to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransitionFill {
    pub pattern: PatternKind,
    pub duration: Duration,
}

impl TransitionFill {
    pub fn color(color: Rgb, duration: Duration) -> Self {
        Self {
            pattern: PatternKind::Solid(color),
            duration,
        }
    }
}

/// A single timed entry inside a `PatternSequence`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequenceStep {
    pub pattern: PatternKind,
    pub duration: Duration,
    pub repeat: RepeatCount,
    pub delay: Duration,
    pub transition_fill: Option<TransitionFill>,
}

impl SequenceStep {
    /// Convenience constructor for a single pattern running indefinitely.
    pub fn infinite(pattern: PatternKind) -> Self {
        Self {
            pattern,
            duration: Duration::MAX,
            repeat: RepeatCount::Infinite,
            delay: Duration::ZERO,
            transition_fill: None,
        }
    }
}

/// Ordered playlist of `SequenceStep` entries with a list-level loop policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternSequence {
    pub steps: Vec<SequenceStep>,
    pub loop_mode: RepeatCount,
}

impl PatternSequence {
    pub fn single_infinite(pattern: PatternKind) -> Self {
        Self {
            steps: vec![SequenceStep::infinite(pattern)],
            loop_mode: RepeatCount::Infinite,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Playing,
    Delay,
    Transition,
    Finished,
}

/// Stateful runner that drives `Box<dyn FrameFiller>` across a `PatternSequence`.
pub struct PatternSequencer {
    sequence: PatternSequence,
    mapper: MatrixMapper,
    step_idx: usize,
    step_repeats_done: usize,
    loops_done: usize,
    phase: Phase,
    phase_elapsed: Duration,
    active_filler: Box<dyn FrameFiller>,
    transition_filler: Option<Box<dyn FrameFiller>>,
}

impl PatternSequencer {
    pub fn new(sequence: PatternSequence, mapper: MatrixMapper) -> Self {
        let initial_phase = if sequence.steps.is_empty() {
            Phase::Finished
        } else {
            Phase::Playing
        };
        let initial_kind = sequence
            .steps
            .first()
            .map(|s| s.pattern)
            .unwrap_or(PatternKind::Solid(Rgb::BLACK));
        let active_filler = create_filler(initial_kind, mapper.clone());

        Self {
            sequence,
            mapper,
            step_idx: 0,
            step_repeats_done: 0,
            loops_done: 0,
            phase: initial_phase,
            phase_elapsed: Duration::ZERO,
            active_filler,
            transition_filler: None,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.phase == Phase::Finished
    }

    pub fn active_pattern(&self) -> PatternKind {
        self.sequence
            .steps
            .get(self.step_idx)
            .map(|s| s.pattern)
            .unwrap_or(PatternKind::Solid(Rgb::BLACK))
    }

    pub fn active_name(&self) -> &str {
        match self.phase {
            Phase::Transition => self
                .transition_filler
                .as_ref()
                .map(|f| f.name())
                .unwrap_or("transition"),
            Phase::Delay => "delay",
            Phase::Finished => "finished",
            Phase::Playing => self.active_filler.name(),
        }
    }

    pub fn captures_arrows(&self) -> bool {
        self.phase == Phase::Playing && self.active_filler.captures_arrows()
    }

    pub fn handle_event(&mut self, event: FillerEvent) {
        if self.phase == Phase::Playing {
            self.active_filler.handle_event(event);
        }
    }

    pub fn should_quit(&self) -> bool {
        self.active_filler.should_quit()
    }

    /// Replaces the sequence immediately with a single infinite pattern (used by live cycling).
    pub fn switch_pattern(&mut self, kind: PatternKind) {
        self.sequence = PatternSequence::single_infinite(kind);
        self.step_idx = 0;
        self.step_repeats_done = 0;
        self.loops_done = 0;
        self.phase = Phase::Playing;
        self.phase_elapsed = Duration::ZERO;
        self.active_filler = create_filler(kind, self.mapper.clone());
        self.transition_filler = None;
    }

    fn current_step(&self) -> Option<&SequenceStep> {
        self.sequence.steps.get(self.step_idx)
    }

    fn start_step(&mut self, idx: usize) {
        self.step_idx = idx;
        self.step_repeats_done = 0;
        self.phase = Phase::Playing;
        self.phase_elapsed = Duration::ZERO;
        let kind = self.sequence.steps[idx].pattern;
        self.active_filler = create_filler(kind, self.mapper.clone());
        self.transition_filler = None;
    }

    fn advance_to_next_step(&mut self) {
        if self.step_idx + 1 < self.sequence.steps.len() {
            self.start_step(self.step_idx + 1);
            return;
        }

        self.loops_done += 1;
        match self.sequence.loop_mode {
            RepeatCount::Infinite => self.start_step(0),
            RepeatCount::Times(n) if self.loops_done < n => self.start_step(0),
            RepeatCount::Times(_) => {
                self.phase = Phase::Finished;
                self.phase_elapsed = Duration::ZERO;
                self.transition_filler = None;
            }
        }
    }

    fn advance_state(&mut self, dt: Duration) {
        if self.phase == Phase::Finished {
            return;
        }

        self.phase_elapsed = self.phase_elapsed.saturating_add(dt);

        loop {
            match self.phase {
                Phase::Playing => {
                    let Some(step) = self.current_step() else {
                        self.phase = Phase::Finished;
                        return;
                    };
                    if self.phase_elapsed < step.duration {
                        return;
                    }
                    let duration = step.duration;
                    let delay = step.delay;
                    let repeat = step.repeat;
                    let transition = step.transition_fill;
                    self.phase_elapsed = self.phase_elapsed.saturating_sub(duration);
                    self.step_repeats_done += 1;

                    let more_repeats = match repeat {
                        RepeatCount::Infinite => true,
                        RepeatCount::Times(n) => self.step_repeats_done < n,
                    };

                    if more_repeats {
                        if !delay.is_zero() {
                            self.phase = Phase::Delay;
                        } else {
                            // Restart immediately on next repeat
                            continue;
                        }
                    } else if let Some(tf) = transition {
                        if !tf.duration.is_zero() {
                            self.transition_filler =
                                Some(create_filler(tf.pattern, self.mapper.clone()));
                            self.phase = Phase::Transition;
                        } else {
                            self.advance_to_next_step();
                        }
                    } else {
                        self.advance_to_next_step();
                    }
                }
                Phase::Delay => {
                    let Some(step) = self.current_step() else {
                        self.phase = Phase::Finished;
                        return;
                    };
                    if self.phase_elapsed < step.delay {
                        return;
                    }
                    self.phase_elapsed = self.phase_elapsed.saturating_sub(step.delay);
                    self.phase = Phase::Playing;
                }
                Phase::Transition => {
                    let Some(tf) = self.current_step().and_then(|s| s.transition_fill) else {
                        self.advance_to_next_step();
                        continue;
                    };
                    if self.phase_elapsed < tf.duration {
                        return;
                    }
                    self.phase_elapsed = self.phase_elapsed.saturating_sub(tf.duration);
                    self.advance_to_next_step();
                }
                Phase::Finished => return,
            }
        }
    }

    pub fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext) {
        self.advance_state(ctx.dt);
        match self.phase {
            Phase::Playing => self.active_filler.fill(fb, ctx),
            Phase::Delay => {} // Hold last rendered frame during inter-repeat delay
            Phase::Transition => {
                if let Some(tf) = &mut self.transition_filler {
                    tf.fill(fb, ctx);
                } else {
                    fb.clear(Rgb::BLACK);
                }
            }
            Phase::Finished => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framebuffer::MatrixConfig;

    fn tick(seq: &mut PatternSequencer, fb: &mut FrameBuffer, ms: u64, frame: u32) {
        let dt = Duration::from_millis(ms);
        let ctx = FrameContext {
            frame_index: frame,
            elapsed: dt * frame,
            dt,
            brightness: 255,
        };
        seq.fill(fb, &ctx);
    }

    #[test]
    fn repeats_with_fractional_delay_and_transition_fill() {
        let cfg = MatrixConfig {
            width: 4,
            height: 2,
            num_channels: 1,
            leds_per_channel: 8,
            ..MatrixConfig::default()
        };
        let mapper = MatrixMapper::from_config(&cfg);
        let seq_def = PatternSequence {
            steps: vec![
                SequenceStep {
                    pattern: PatternKind::Solid(Rgb::RED),
                    duration: Duration::from_secs_f64(0.5),
                    repeat: RepeatCount::Times(2),
                    delay: Duration::from_secs_f64(0.25),
                    transition_fill: Some(TransitionFill::color(
                        Rgb::BLUE,
                        Duration::from_secs_f64(0.25),
                    )),
                },
                SequenceStep {
                    pattern: PatternKind::Solid(Rgb::GREEN),
                    duration: Duration::from_secs_f64(0.5),
                    repeat: RepeatCount::Times(1),
                    delay: Duration::ZERO,
                    transition_fill: None,
                },
            ],
            loop_mode: RepeatCount::Times(1),
        };

        let mut seq = PatternSequencer::new(seq_def, mapper);
        let mut fb = FrameBuffer::new(4, 2);

        // Repeat 1 playing (red)
        tick(&mut seq, &mut fb, 100, 0);
        assert_eq!(fb.get(0, 0), Rgb::RED);
        assert_eq!(seq.active_name(), "solid");

        // Enter delay after 0.5s
        tick(&mut seq, &mut fb, 400, 1);
        assert_eq!(seq.active_name(), "delay");

        // Finish 0.25s delay -> repeat 2 playing (red)
        tick(&mut seq, &mut fb, 250, 2);
        assert_eq!(fb.get(0, 0), Rgb::RED);

        // Finish repeat 2 (0.5s) -> transition fill (blue)
        tick(&mut seq, &mut fb, 500, 3);
        assert_eq!(fb.get(0, 0), Rgb::BLUE);

        // Finish transition (0.25s) -> step 2 (green)
        tick(&mut seq, &mut fb, 250, 4);
        assert_eq!(fb.get(0, 0), Rgb::GREEN);

        // Finish step 2 (0.5s) -> finished (once)
        tick(&mut seq, &mut fb, 500, 5);
        assert!(seq.is_finished());
    }

    #[test]
    fn sequence_loops_n_times() {
        let cfg = MatrixConfig {
            width: 2,
            height: 1,
            num_channels: 1,
            leds_per_channel: 2,
            ..MatrixConfig::default()
        };
        let mapper = MatrixMapper::from_config(&cfg);
        let seq_def = PatternSequence {
            steps: vec![SequenceStep {
                pattern: PatternKind::Solid(Rgb::RED),
                duration: Duration::from_millis(100),
                repeat: RepeatCount::Times(1),
                delay: Duration::ZERO,
                transition_fill: None,
            }],
            loop_mode: RepeatCount::Times(3),
        };
        let mut seq = PatternSequencer::new(seq_def, mapper);
        let mut fb = FrameBuffer::new(2, 1);

        tick(&mut seq, &mut fb, 50, 0);
        assert!(!seq.is_finished());
        tick(&mut seq, &mut fb, 100, 1); // finishes loop 1 -> loop 2
        assert!(!seq.is_finished());
        tick(&mut seq, &mut fb, 100, 2); // finishes loop 2 -> loop 3
        assert!(!seq.is_finished());
        tick(&mut seq, &mut fb, 100, 3); // finishes loop 3 -> done
        assert!(seq.is_finished());
    }
}

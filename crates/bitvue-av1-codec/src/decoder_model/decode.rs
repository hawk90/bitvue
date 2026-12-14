//! The decode process of the decoder model (spec Annex E.5.2): frame buffers, when a free one is
//! available, how long a frame takes to decode and whether it is decoded and shown in time. In
//! resource availability mode it also produces the removal times.

use super::{FrameRecord, ViolationKind};
use bitvue_engine::FrameType;

/// `BUFFER_POOL_MAX_SIZE` (spec 3)
const BUFFER_POOL_MAX_SIZE: usize = 10;
/// Times are computed in floating point; closer than this is "at the same time".
const EPSILON: f64 = 1e-9;

/// Where a DFG's removal time comes from.
pub(super) enum Removal<'a> {
    /// Decoding schedule mode: `Removal[ i ]` from the smoothing buffer, one per DFG.
    Schedule(&'a [f64]),
    /// Resource availability mode: the earliest time a frame buffer is free
    /// (`time_next_buffer_is_free`); the first DFG is removed at this time (`decoder_buffer_delay
    /// ÷ 90 000`).
    Resource { first_removal: f64 },
}

pub(super) struct DecodeConfig<'a> {
    /// `MaxDecodeRate` of the operating point's level, luma samples per second
    pub(super) max_decode_rate: f64,
    /// `initial_display_delay_minus_1[ op ] + 1`: frames in the pool before presentation starts
    pub(super) initial_display_delay: usize,
    /// `PresentationTime[ j ] - InitialPresentationDelay` of the j-th shown frame, seconds; `None`
    /// when the stream does not give enough to compute presentation times
    pub(super) presentation: Option<&'a [f64]>,
}

pub(super) struct DecodeOutcome {
    /// `Removal[ i ]` of every DFG
    pub(super) removal: Vec<f64>,
    /// Each conformance failure with the index of the frame (in `FrameRecord` order) it is found at
    pub(super) violations: Vec<(ViolationKind, usize)>,
}

struct Pool {
    decoder_ref_count: [u32; BUFFER_POOL_MAX_SIZE],
    player_ref_count: [u32; BUFFER_POOL_MAX_SIZE],
    presentation_times: [f64; BUFFER_POOL_MAX_SIZE],
    /// `VBI`: the buffer each reference slot points to
    vbi: [Option<usize>; 8],
    /// `RefFrameType`
    ref_frame_type: [Option<FrameType>; 8],
}

impl Pool {
    fn new() -> Self {
        Self {
            decoder_ref_count: [0; BUFFER_POOL_MAX_SIZE],
            player_ref_count: [0; BUFFER_POOL_MAX_SIZE],
            presentation_times: [-1.0; BUFFER_POOL_MAX_SIZE],
            vbi: [None; 8],
            ref_frame_type: [None; 8],
        }
    }

    fn free_buffer(&mut self, idx: usize) {
        self.decoder_ref_count[idx] = 0;
        self.player_ref_count[idx] = 0;
        self.presentation_times[idx] = -1.0;
    }

    /// `get_free_buffer`
    fn get_free_buffer(&self) -> Option<usize> {
        (0..BUFFER_POOL_MAX_SIZE)
            .find(|&i| self.decoder_ref_count[i] == 0 && self.player_ref_count[i] == 0)
    }

    /// `update_ref_buffers`, which also records the frame type of every slot it refreshes
    /// (`RefFrameType`, spec 7.20)
    fn update_ref_buffers(&mut self, idx: usize, refresh_frame_flags: u8, frame_type: FrameType) {
        for i in 0..8 {
            if refresh_frame_flags & (1 << i) != 0 {
                if let Some(old) = self.vbi[i] {
                    self.decoder_ref_count[old] -= 1;
                }
                self.vbi[i] = Some(idx);
                self.decoder_ref_count[idx] += 1;
                self.ref_frame_type[i] = Some(frame_type);
            }
        }
    }

    /// `start_decode_at_removal_time`: buffers whose frame has been presented by `removal` and is
    /// no longer referenced go back to the pool.
    fn start_decode_at_removal_time(&mut self, removal: f64) {
        for i in 0..BUFFER_POOL_MAX_SIZE {
            if self.player_ref_count[i] > 0 && self.presentation_times[i] <= removal + EPSILON {
                self.player_ref_count[i] = 0;
                if self.decoder_ref_count[i] == 0 {
                    self.free_buffer(i);
                }
            }
        }
    }

    /// `frames_in_buffer_pool`
    fn frames_in_buffer_pool(&self) -> usize {
        (0..BUFFER_POOL_MAX_SIZE)
            .filter(|&i| self.decoder_ref_count[i] != 0 || self.player_ref_count[i] != 0)
            .count()
    }

    /// `time_next_buffer_is_free` (without its first-DFG case): `time` when a buffer is free, or
    /// else when the first buffer that is only held for presentation is presented. `None` when
    /// every buffer is held as a reference.
    fn time_next_buffer_is_free(&self, time: f64) -> Option<f64> {
        let mut buffer_free_time: Option<f64> = None;
        for k in 0..BUFFER_POOL_MAX_SIZE {
            if self.decoder_ref_count[k] == 0 {
                if self.player_ref_count[k] == 0 {
                    return Some(time);
                }
                if buffer_free_time.is_none_or(|t| self.presentation_times[k] < t) {
                    buffer_free_time = Some(self.presentation_times[k]);
                }
            }
        }
        buffer_free_time
    }
}

/// `decode_process()`: runs the frames in decoding order.
pub(super) fn decode_process(
    frames: &[FrameRecord],
    config: &DecodeConfig,
    removal_source: &Removal,
) -> DecodeOutcome {
    let mut run = DecodeRun {
        config,
        pool: Pool::new(),
        outcome: DecodeOutcome {
            removal: Vec::new(),
            violations: Vec::new(),
        },
        time: 0.0,
        dfg_num: 0,
        shown_num: 0,
        initial_presentation_delay: None,
    };
    for (index, frame) in frames.iter().enumerate() {
        let shown = frame.show_frame || frame.show_existing_frame;
        let shown_num = run.shown_num;
        run.shown_num += usize::from(shown);
        let display_idx = if frame.show_existing_frame {
            run.show_existing(index, frame)
        } else {
            run.decode(index, frame, shown_num, removal_source)
        };
        if shown {
            run.present(index, display_idx, shown_num);
        }
    }
    run.outcome
}

/// The state `decode_process()` carries from frame to frame.
struct DecodeRun<'c> {
    config: &'c DecodeConfig<'c>,
    pool: Pool,
    outcome: DecodeOutcome,
    /// `time`: when the decoder is done with the last frame, seconds
    time: f64,
    /// `DfgNum` of the next decoded frame
    dfg_num: usize,
    /// `ShownFrameNum` of the next shown frame
    shown_num: usize,
    /// `InitialPresentationDelay`, once the pool has held `initial_display_delay` frames
    initial_presentation_delay: Option<f64>,
}

impl DecodeRun<'_> {
    /// `PresentationTime[ shown_num ]`, known once the initial presentation delay is.
    fn presentation_time(&self, shown_num: usize) -> Option<f64> {
        Some(self.initial_presentation_delay? + *self.config.presentation?.get(shown_num)?)
    }

    /// When the next DFG is removed: from the schedule, or (resource availability mode) as soon
    /// as a frame buffer is free, which is also recorded as its removal time.
    fn removal_time(&mut self, removal_source: &Removal) -> f64 {
        match removal_source {
            Removal::Schedule(removal) => removal[self.dfg_num],
            Removal::Resource { first_removal } => {
                if self.dfg_num == 0 {
                    self.time = *first_removal;
                }
                let removal = self
                    .pool
                    .time_next_buffer_is_free(self.time)
                    .unwrap_or(self.time)
                    .max(self.time);
                self.outcome.removal.push(removal);
                removal
            }
        }
    }

    /// A frame that is decoded: removed at its time, given a free buffer, decoded and stored in
    /// the slots it refreshes. Returns the buffer it is in (`None` when the pool had none).
    fn decode(
        &mut self,
        index: usize,
        frame: &FrameRecord,
        shown_num: usize,
        removal_source: &Removal,
    ) -> Option<usize> {
        let removal = self.removal_time(removal_source);
        self.dfg_num += 1;
        self.pool.start_decode_at_removal_time(removal);
        self.time = removal;
        if frame.show_frame
            && self
                .presentation_time(shown_num)
                .is_some_and(|presentation| self.time > presentation + EPSILON)
        {
            self.outcome
                .violations
                .push((ViolationKind::DecodeBufferAvailableLate, index));
        }
        let cfbi = self.pool.get_free_buffer();
        if cfbi.is_none() {
            self.outcome
                .violations
                .push((ViolationKind::DecodeFrameBufUnavailable, index));
        }
        self.time += frame.luma_samples as f64 / self.config.max_decode_rate;
        if let Some(cfbi) = cfbi {
            self.pool
                .update_ref_buffers(cfbi, frame.refresh_frame_flags, frame.frame_type);
            if self.initial_presentation_delay.is_none()
                && self.pool.frames_in_buffer_pool() >= self.config.initial_display_delay
            {
                self.initial_presentation_delay = Some(self.time);
            }
        }
        cfbi
    }

    /// A `show_existing_frame` header: the buffer its slot points to, which a repeated key frame
    /// puts in every slot.
    fn show_existing(&mut self, index: usize, frame: &FrameRecord) -> Option<usize> {
        let slot = usize::from(frame.frame_to_show_map_idx & 7);
        let display_idx = self.pool.vbi[slot];
        match display_idx {
            None => self
                .outcome
                .violations
                .push((ViolationKind::DecodeExistingFrameBufEmpty, index)),
            Some(idx) => {
                if self.pool.ref_frame_type[slot] == Some(FrameType::Key) {
                    self.pool.update_ref_buffers(idx, 0xFF, FrameType::Key);
                }
            }
        }
        display_idx
    }

    /// A shown frame once presentation has started: late if the decoder is not done by its
    /// presentation time; its buffer is held for the player until then.
    fn present(&mut self, index: usize, display_idx: Option<usize>, shown_num: usize) {
        let (Some(delay), Some(presentation)) = (
            self.initial_presentation_delay,
            self.presentation_time(shown_num),
        ) else {
            return;
        };
        if delay == 0.0 {
            return;
        }
        if self.time > presentation + EPSILON {
            self.outcome
                .violations
                .push((ViolationKind::DisplayFrameLate, index));
        }
        if let Some(idx) = display_idx {
            self.pool.presentation_times[idx] = presentation;
            self.pool.player_ref_count[idx] += 1;
        }
    }
}

#[cfg(test)]
#[path = "decode_test.rs"]
mod decode_test;

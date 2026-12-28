//! `PlaylistStore` trait and in-memory implementation supporting both procedural
//! step playlists (`< 1 KB`) and pre-rendered `RGB24` raw frame clips.

use crate::filler::PatternKind;
use crate::framebuffer::Rgb;
use crate::sequencer::{PatternSequence, RepeatCount, SequenceStep, TransitionFill};
use std::collections::BTreeMap;
use std::time::Duration;

/// Playback item order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackOrder {
    #[default]
    Sequential,
    Shuffle,
}

impl PlaybackOrder {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "sequential" | "seq" => Ok(Self::Sequential),
            "shuffle" | "random" => Ok(Self::Shuffle),
            other => Err(format!(
                "invalid playback order '{other}' (expected: sequential | shuffle)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sequential => "sequential",
            Self::Shuffle => "shuffle",
        }
    }
}

/// Origin of a stored playlist entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistSource {
    Builtin,
    Uploaded,
}

impl PlaylistSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Uploaded => "uploaded",
        }
    }
}

/// Stored step specification (JSON-friendly, converted into `PatternSequence` on playback).
#[derive(Clone, Debug, PartialEq)]
pub struct StoredStep {
    pub pattern: String,
    pub color: Option<[u8; 3]>,
    pub duration_secs: f64,
    pub repeat: RepeatCount,
    pub delay_secs: f64,
    pub fill_color: Option<[u8; 3]>,
    pub fill_duration_secs: f64,
}

impl StoredStep {
    pub fn to_sequence_step(&self) -> Result<SequenceStep, String> {
        let mut pattern = PatternKind::parse(&self.pattern)?;
        if let (PatternKind::Solid(_), Some([r, g, b])) = (pattern, self.color) {
            pattern = PatternKind::Solid(Rgb::new(r, g, b));
        }
        let duration = if self.duration_secs.is_finite() && self.duration_secs >= 0.0 {
            Duration::from_secs_f64(self.duration_secs)
        } else {
            return Err("step duration_secs must be finite and >= 0".into());
        };
        let delay = if self.delay_secs.is_finite() && self.delay_secs >= 0.0 {
            Duration::from_secs_f64(self.delay_secs)
        } else {
            return Err("step delay_secs must be finite and >= 0".into());
        };
        let fill_dur = if self.fill_duration_secs.is_finite() && self.fill_duration_secs >= 0.0 {
            Duration::from_secs_f64(self.fill_duration_secs)
        } else {
            Duration::from_secs_f64(0.25)
        };
        let transition_fill = self
            .fill_color
            .map(|[r, g, b]| TransitionFill::color(Rgb::new(r, g, b), fill_dur));

        Ok(SequenceStep {
            pattern,
            duration,
            repeat: self.repeat,
            delay,
            transition_fill,
        })
    }
}

/// Stored playlist payload.
#[derive(Clone, Debug)]
pub enum PlaylistData {
    Procedural {
        steps: Vec<StoredStep>,
    },
    RawClip {
        fps: u64,
        width: usize,
        height: usize,
        /// Contiguous `RGB24` frame data: `frame_count * width * height * 3` bytes.
        rgb_bytes: Vec<u8>,
    },
}

impl PlaylistData {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Procedural { .. } => "procedural",
            Self::RawClip { .. } => "raw_clip",
        }
    }

    pub fn byte_size(&self) -> usize {
        match self {
            Self::Procedural { steps } => steps.len() * std::mem::size_of::<StoredStep>(),
            Self::RawClip { rgb_bytes, .. } => rgb_bytes.len(),
        }
    }

    pub fn frame_count(&self) -> Option<usize> {
        match self {
            Self::Procedural { .. } => None,
            Self::RawClip {
                width,
                height,
                rgb_bytes,
                ..
            } => {
                let frame_len = width.saturating_mul(*height).saturating_mul(3);
                if frame_len == 0 {
                    Some(0)
                } else {
                    Some(rgb_bytes.len() / frame_len)
                }
            }
        }
    }

    pub fn duration_secs(&self) -> f64 {
        match self {
            Self::Procedural { steps } => steps
                .iter()
                .map(|s| {
                    let reps = match s.repeat {
                        RepeatCount::Times(n) => n as f64,
                        RepeatCount::Infinite => 1.0,
                    };
                    (s.duration_secs + s.delay_secs) * reps
                })
                .sum(),
            Self::RawClip { fps, .. } => {
                let frames = self.frame_count().unwrap_or(0) as f64;
                if *fps == 0 {
                    0.0
                } else {
                    frames / (*fps as f64)
                }
            }
        }
    }

    /// Builds a `PatternSequence` for procedural playlists with optional shuffle order.
    pub fn to_pattern_sequence(
        &self,
        order: PlaybackOrder,
        loop_mode: RepeatCount,
        seed: u64,
    ) -> Result<PatternSequence, String> {
        let Self::Procedural { steps } = self else {
            return Err("not a procedural playlist".into());
        };
        let mut seq_steps: Vec<SequenceStep> = steps
            .iter()
            .map(StoredStep::to_sequence_step)
            .collect::<Result<_, _>>()?;
        if order == PlaybackOrder::Shuffle && seq_steps.len() > 1 {
            shuffle_slice(&mut seq_steps, seed);
        }
        Ok(PatternSequence {
            steps: seq_steps,
            loop_mode,
        })
    }
}

/// Complete playlist record stored in `PlaylistStore`.
#[derive(Clone, Debug)]
pub struct PlaylistEntry {
    pub id: String,
    pub name: String,
    pub source: PlaylistSource,
    pub data: PlaylistData,
}

/// Storage error returned by `PlaylistStore::insert`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistError {
    TooLarge { requested: usize, available: usize },
    NotFound,
    Invalid(String),
}

/// Pluggable playlist storage backend (memory now, optional disk spillover later).
pub trait PlaylistStore: Send + Sync {
    fn list(&self) -> Vec<&PlaylistEntry>;
    fn get(&self, id: &str) -> Option<&PlaylistEntry>;
    fn insert(&mut self, name: String, data: PlaylistData) -> Result<PlaylistEntry, PlaylistError>;
    fn remove(&mut self, id: &str) -> Result<PlaylistEntry, PlaylistError>;
    fn bytes_used(&self) -> usize;
    fn max_bytes(&self) -> usize;
}

/// Simple in-memory `PlaylistStore` with built-in starter playlists and strict byte cap.
pub struct InMemoryPlaylistStore {
    entries: BTreeMap<String, PlaylistEntry>,
    max_bytes: usize,
    bytes_used: usize,
    next_id: u64,
}

impl InMemoryPlaylistStore {
    pub fn new(max_bytes: usize) -> Self {
        let mut store = Self {
            entries: BTreeMap::new(),
            max_bytes,
            bytes_used: 0,
            next_id: 1,
        };
        store.seed_builtins();
        store
    }

    fn seed_builtins(&mut self) {
        let builtins = [
            (
                "builtin-showcase",
                "Built-in Showcase",
                vec![
                    StoredStep {
                        pattern: "rainbow".into(),
                        color: None,
                        duration_secs: 5.0,
                        repeat: RepeatCount::Times(1),
                        delay_secs: 0.0,
                        fill_color: Some([0, 0, 0]),
                        fill_duration_secs: 0.25,
                    },
                    StoredStep {
                        pattern: "chaser".into(),
                        color: None,
                        duration_secs: 4.0,
                        repeat: RepeatCount::Times(1),
                        delay_secs: 0.0,
                        fill_color: Some([0, 0, 0]),
                        fill_duration_secs: 0.25,
                    },
                    StoredStep {
                        pattern: "gradient".into(),
                        color: None,
                        duration_secs: 5.0,
                        repeat: RepeatCount::Times(1),
                        delay_secs: 0.0,
                        fill_color: None,
                        fill_duration_secs: 0.0,
                    },
                ],
            ),
            (
                "builtin-rainbow",
                "Rainbow Loop",
                vec![StoredStep {
                    pattern: "rainbow".into(),
                    color: None,
                    duration_secs: 10.0,
                    repeat: RepeatCount::Times(1),
                    delay_secs: 0.0,
                    fill_color: None,
                    fill_duration_secs: 0.0,
                }],
            ),
        ];

        for (id, name, steps) in builtins {
            let entry = PlaylistEntry {
                id: id.into(),
                name: name.into(),
                source: PlaylistSource::Builtin,
                data: PlaylistData::Procedural { steps },
            };
            self.entries.insert(id.into(), entry);
        }
    }
}

impl PlaylistStore for InMemoryPlaylistStore {
    fn list(&self) -> Vec<&PlaylistEntry> {
        self.entries.values().collect()
    }

    fn get(&self, id: &str) -> Option<&PlaylistEntry> {
        self.entries.get(id)
    }

    fn insert(&mut self, name: String, data: PlaylistData) -> Result<PlaylistEntry, PlaylistError> {
        match &data {
            PlaylistData::Procedural { steps } => {
                if steps.is_empty() {
                    return Err(PlaylistError::Invalid(
                        "procedural playlist must contain at least one step".into(),
                    ));
                }
                for step in steps {
                    step.to_sequence_step().map_err(PlaylistError::Invalid)?;
                }
            }
            PlaylistData::RawClip {
                fps,
                width,
                height,
                rgb_bytes,
            } => {
                if *fps == 0 || *width == 0 || *height == 0 {
                    return Err(PlaylistError::Invalid(
                        "raw_clip requires fps, width, and height > 0".into(),
                    ));
                }
                let frame_len = width.saturating_mul(*height).saturating_mul(3);
                if rgb_bytes.is_empty() || rgb_bytes.len() % frame_len != 0 {
                    return Err(PlaylistError::Invalid(format!(
                        "raw_clip byte length ({}) must be a non-zero multiple of frame size ({frame_len})",
                        rgb_bytes.len()
                    )));
                }
            }
        }

        let size = data.byte_size();
        if self.bytes_used.saturating_add(size) > self.max_bytes {
            return Err(PlaylistError::TooLarge {
                requested: size,
                available: self.max_bytes.saturating_sub(self.bytes_used),
            });
        }

        let id = format!("pl-{}", self.next_id);
        self.next_id += 1;
        let entry = PlaylistEntry {
            id: id.clone(),
            name,
            source: PlaylistSource::Uploaded,
            data,
        };
        self.bytes_used += size;
        self.entries.insert(id, entry.clone());
        Ok(entry)
    }

    fn remove(&mut self, id: &str) -> Result<PlaylistEntry, PlaylistError> {
        let Some(existing) = self.entries.get(id) else {
            return Err(PlaylistError::NotFound);
        };
        if existing.source == PlaylistSource::Builtin {
            return Err(PlaylistError::Invalid(
                "cannot delete built-in playlist".into(),
            ));
        }
        let removed = self.entries.remove(id).unwrap();
        self.bytes_used = self.bytes_used.saturating_sub(removed.data.byte_size());
        Ok(removed)
    }

    fn bytes_used(&self) -> usize {
        self.bytes_used
    }

    fn max_bytes(&self) -> usize {
        self.max_bytes
    }
}

/// Deterministic Fisher-Yates shuffle using SplitMix64 PRNG.
fn shuffle_slice<T>(slice: &mut [T], mut state: u64) {
    if state == 0 {
        state = 0x9E37_79B9_7F4A_7C15;
    }
    for i in (1..slice.len()).rev() {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let j = (z as usize) % (i + 1);
        slice.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_max_playlist_bytes_and_reclaims_on_delete() {
        let mut store = InMemoryPlaylistStore::new(24);
        // 2x2 RGB24 = 12 bytes per frame
        let ok = store
            .insert(
                "clip1".into(),
                PlaylistData::RawClip {
                    fps: 50,
                    width: 2,
                    height: 2,
                    rgb_bytes: vec![0u8; 24],
                },
            )
            .unwrap();
        assert_eq!(store.bytes_used(), 24);

        let err = store.insert(
            "clip2".into(),
            PlaylistData::RawClip {
                fps: 50,
                width: 2,
                height: 2,
                rgb_bytes: vec![0u8; 12],
            },
        );
        assert!(matches!(err, Err(PlaylistError::TooLarge { .. })));

        store.remove(&ok.id).unwrap();
        assert_eq!(store.bytes_used(), 0);
    }

    #[test]
    fn rejects_invalid_builtin_delete_and_bad_clip_len() {
        let mut store = InMemoryPlaylistStore::new(1024);
        assert!(matches!(
            store.remove("builtin-showcase"),
            Err(PlaylistError::Invalid(_))
        ));
        assert!(matches!(
            store.insert(
                "bad".into(),
                PlaylistData::RawClip {
                    fps: 50,
                    width: 2,
                    height: 2,
                    rgb_bytes: vec![0u8; 7],
                },
            ),
            Err(PlaylistError::Invalid(_))
        ));
    }
}

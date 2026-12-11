//! Aggregate evidence for one dedicated Discord rule. No payloads or addresses are retained.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Traffic {
    pub tcp_open: u64,
    pub tcp_completed: u64,
    pub failures: u64,
    pub sent: Activity,
    pub received: Activity,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Activity {
    pub tcp_bytes: u64,
    pub udp_packets: u64,
    pub voice_packets: u64,
    pub tcp_age: Option<u64>,
    pub udp_age: Option<u64>,
    pub voice_age: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Direction {
    bytes: AtomicU64,
    packets: AtomicU64,
    voice: AtomicU64,
    last_tcp: AtomicU64,
    last_udp: AtomicU64,
    last_voice: AtomicU64,
}

impl Direction {
    fn read(&self, now: u64) -> Activity {
        let age = |stamp: &AtomicU64| {
            let time = stamp.load(Relaxed);
            (time != 0).then(|| now.saturating_sub(time))
        };
        Activity {
            tcp_bytes: self.bytes.load(Relaxed),
            udp_packets: self.packets.load(Relaxed),
            voice_packets: self.voice.load(Relaxed),
            tcp_age: age(&self.last_tcp),
            udp_age: age(&self.last_udp),
            voice_age: age(&self.last_voice),
        }
    }

    pub fn tcp(&self, n: usize, now: u64) {
        if n > 0 {
            self.last_tcp.store(now, Relaxed);
            self.bytes.fetch_add(n as u64, Relaxed);
        }
    }

    pub fn udp(&self, is_voice: bool, now: u64) {
        self.last_udp.store(now, Relaxed);
        self.packets.fetch_add(1, Relaxed);
        if is_voice {
            self.last_voice.store(now, Relaxed);
            self.voice.fetch_add(1, Relaxed);
        }
    }
}

pub(crate) struct Counters {
    start: Instant,
    pub sent: Direction,
    pub received: Direction,
    pub open: AtomicU64,
    pub completed: AtomicU64,
    pub failed: AtomicU64,
}
impl Counters {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            sent: Direction::default(),
            received: Direction::default(),
            open: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            failed: AtomicU64::new(0),
        }
    }
    pub fn now(&self) -> u64 {
        self.start.elapsed().as_secs() + 1
    }
    pub fn read(&self) -> Traffic {
        let now = self.now();
        Traffic {
            tcp_open: self.open.load(Relaxed),
            tcp_completed: self.completed.load(Relaxed),
            failures: self.failed.load(Relaxed),
            sent: self.sent.read(now),
            received: self.received.read(now),
        }
    }
}

// Discord uses RTP v2, payload type 120 for Opus. A single matching pair of
// bytes isn't evidence. Require coherent sequence and timestamp progression
// from the same source. Track a small fixed number of simultaneous speakers.
#[derive(Clone, Copy, Default)]
struct Stream {
    ssrc: u32,
    sequence: u16,
    timestamp: u32,
    seen: u64,
}

#[derive(Default)]
pub(crate) struct VoiceDetector {
    streams: [Stream; 16],
}

impl VoiceDetector {
    pub fn observe(&mut self, data: &[u8], now: u64) -> bool {
        if data.len() < 13
            || data[0] >> 6 != 2
            || data[1] & 0x7f != 120
            || data.len() <= 12 + 4 * (data[0] & 15) as usize
        {
            return false;
        }
        let current = Stream {
            ssrc: u32::from_be_bytes(data[8..12].try_into().unwrap()),
            sequence: u16::from_be_bytes([data[2], data[3]]),
            timestamp: u32::from_be_bytes(data[4..8].try_into().unwrap()),
            seen: now,
        };
        let index = self
            .streams
            .iter()
            .position(|s| s.seen != 0 && s.ssrc == current.ssrc)
            .unwrap_or_else(|| {
                self.streams
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, s)| s.seen)
                    .unwrap()
                    .0
            });
        let last = std::mem::replace(&mut self.streams[index], current);
        last.seen != 0
            && last.ssrc == current.ssrc
            && now.saturating_sub(last.seen) <= 3
            && (1..=64).contains(&current.sequence.wrapping_sub(last.sequence))
            && (1..=144000).contains(&current.timestamp.wrapping_sub(last.timestamp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_series_of_plausible_audio_frames_counts() {
        let mut detector = VoiceDetector::default();
        assert!(!detector.observe(&[0; 74], 1));
        assert!(!detector.observe(&[0x80, 0x78], 1));
        let mut frame = [0; 28];
        frame[0] = 0x90;
        frame[1] = 0xf8;
        frame[2..4].copy_from_slice(&u16::MAX.to_be_bytes());
        assert!(!detector.observe(&frame, 1));
        assert!(!detector.observe(&frame, 1));
        frame[2..4].fill(0);
        frame[4..8].copy_from_slice(&960u32.to_be_bytes());
        assert!(detector.observe(&frame, 1));
        frame[11] = 1;
        assert!(!detector.observe(&frame, 2));
        frame[3] = 1;
        frame[4..8].copy_from_slice(&1920u32.to_be_bytes());
        assert!(!detector.observe(&frame, 10));
        frame[1] = 0x65;
        assert!(!detector.observe(&frame, 10));
    }
}

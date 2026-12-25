//! Nothing / CMF wire protocol over the Bluetooth SPP (RFCOMM) control channel.
//!
//! Frame layout (little-endian command, CRC appended little-endian):
//!   [0x55, 0x60, 0x01, cmdLo, cmdHi, payloadLen, 0x00, seq, ...payload, crcLo, crcHi]
//!
//! CRC is CRC-16/MODBUS (reflected, init 0xFFFF, poly 0xA001) over every byte before the CRC.

use std::sync::atomic::{AtomicU8, Ordering};
use windows_core::GUID;

/// The SPP service UUID exposed by Nothing / CMF earbuds for control traffic.
pub const SPP_SERVICE_UUID: GUID = GUID::from_u128(0xaeac4a03_dff5_498f_843a_34487cf133eb);

// --- Command IDs (16-bit) ---
pub const CMD_SET_ANC: u16 = 0xF00F;
pub const CMD_READ_ANC: u16 = 0xC01E;
pub const CMD_READ_BATTERY: u16 = 0xC007;
#[allow(dead_code)]
pub const CMD_READ_FIRMWARE: u16 = 0xC042;
pub const CMD_SET_LATENCY: u16 = 0xF040;
pub const CMD_READ_LATENCY: u16 = 0xC041;
pub const CMD_SET_ENHANCED_BASS: u16 = 0xF051;
pub const CMD_READ_ENHANCED_BASS: u16 = 0xC04E;

// --- Response / Push Command IDs ---
pub const RESP_BATTERY: u16 = 0x4007;
pub const PUSH_BATTERY: u16 = 0xE001;
pub const RESP_ANC: u16 = 0x401E;
pub const PUSH_ANC: u16 = 0xE003;
pub const RESP_ENHANCED_BASS: u16 = 0x404E;
pub const RESP_LATENCY: u16 = 0x4041;
pub const RESP_LATENCY_ALT: u16 = 0x4040;

pub const MAX_BASS_LEVEL: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AncMode {
    Off = 0x05,
    Transparency = 0x07,
    AncHigh = 0x01,
    AncMid = 0x02,
    AncLow = 0x03,
    AncAdaptive = 0x04,
}

impl AncMode {
    pub fn from_u8(val: u8) -> Option<Self> {
        match val {
            0x05 => Some(Self::Off),
            0x07 => Some(Self::Transparency),
            0x01 => Some(Self::AncHigh),
            0x02 => Some(Self::AncMid),
            0x03 => Some(Self::AncLow),
            0x04 => Some(Self::AncAdaptive),
            _ => None,
        }
    }

    pub fn is_anc_on(self) -> bool {
        matches!(self, Self::AncHigh | Self::AncMid | Self::AncLow)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BatteryState {
    pub left_pct: Option<u8>,
    pub right_pct: Option<u8>,
    pub case_pct: Option<u8>,
    pub left_charging: bool,
    pub right_charging: bool,
    pub case_charging: bool,
}

static SEQ: AtomicU8 = AtomicU8::new(0);

fn next_seq() -> u8 {
    loop {
        let cur = SEQ.load(Ordering::Relaxed);
        let next = if cur >= 249 { 1 } else { cur + 1 };
        if SEQ
            .compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return next;
        }
    }
}

/// CRC-16/MODBUS (reflected, init 0xFFFF, poly 0xA001).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

/// Build a complete framed packet (header + payload + CRC-16).
pub fn build(cmd: u16, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8 + payload.len() + 2);
    frame.extend_from_slice(&[
        0x55,
        0x60,
        0x01,
        (cmd & 0xFF) as u8,
        ((cmd >> 8) & 0xFF) as u8,
        payload.len() as u8,
        0x00,
        next_seq(),
    ]);
    frame.extend_from_slice(payload);
    let crc = crc16(&frame);
    frame.push((crc & 0xFF) as u8);
    frame.push(((crc >> 8) & 0xFF) as u8);
    frame
}

// --- Convenience packet builders ---

pub fn set_anc(mode: AncMode) -> Vec<u8> {
    build(CMD_SET_ANC, &[0x01, mode as u8, 0x00])
}

pub fn read_battery() -> Vec<u8> {
    build(CMD_READ_BATTERY, &[])
}

pub fn read_anc() -> Vec<u8> {
    build(CMD_READ_ANC, &[])
}

#[allow(dead_code)]
pub fn read_firmware() -> Vec<u8> {
    build(CMD_READ_FIRMWARE, &[])
}

pub fn set_latency(on: bool) -> Vec<u8> {
    build(CMD_SET_LATENCY, &[if on { 0x01 } else { 0x02 }, 0x00])
}

pub fn read_latency() -> Vec<u8> {
    build(CMD_READ_LATENCY, &[])
}

pub fn read_enhanced_bass() -> Vec<u8> {
    build(CMD_READ_ENHANCED_BASS, &[])
}

pub fn set_enhanced_bass(enabled: bool, level: u8) -> Vec<u8> {
    let clamped = level.min(6);
    build(
        CMD_SET_ENHANCED_BASS,
        &[u8::from(enabled), clamped * 2],
    )
}

// --- Response parsers ---

pub fn get_command(frame: &[u8]) -> u16 {
    if frame.len() >= 5 {
        u16::from(frame[3]) | (u16::from(frame[4]) << 8)
    } else {
        0
    }
}

pub fn parse_anc(frame: &[u8]) -> Option<AncMode> {
    if frame.len() >= 14 {
        AncMode::from_u8(frame[12])
    } else {
        None
    }
}

pub fn parse_battery(frame: &[u8]) -> BatteryState {
    let mut state = BatteryState::default();
    if frame.len() < 9 {
        return state;
    }
    let count = usize::from(frame[8]);
    for i in 0..count {
        let id_idx = 9 + i * 2;
        let val_idx = 10 + i * 2;
        if val_idx >= frame.len() {
            break;
        }
        let pct = frame[val_idx] & 0x7F;
        let charging = (frame[val_idx] & 0x80) != 0;
        match frame[id_idx] {
            0x02 => {
                state.left_pct = Some(pct);
                state.left_charging = charging;
            }
            0x03 => {
                state.right_pct = Some(pct);
                state.right_charging = charging;
            }
            0x04 => {
                state.case_pct = Some(pct);
                state.case_charging = charging;
            }
            _ => {}
        }
    }
    state
}

pub fn parse_enhanced_bass(frame: &[u8]) -> Option<(bool, u8)> {
    if frame.len() >= 10 {
        let enabled = frame[8] != 0;
        let level = (frame[9] / 2).min(MAX_BASS_LEVEL);
        Some((enabled, level))
    } else {
        None
    }
}

/// Parses low-latency mode response (cmd 0x4041).
/// Validates payload length so empty responses (like 0x4040) never read the CRC byte as ON.
pub fn parse_latency(frame: &[u8]) -> Option<bool> {
    if frame.len() < 9 {
        return None;
    }
    let payload_len = usize::from(frame[5]) | (usize::from(frame[6]) << 8);
    if payload_len < 1 || frame.len() < 8 + payload_len {
        return None;
    }
    match frame[8] {
        0x01 => Some(true),
        0x02 | 0x00 => Some(false),
        _ => None,
    }
}

/// Stream frame accumulator for 0x55 0x60 ... frames.
#[derive(Default)]
pub struct FrameDecoder {
    acc: Vec<u8>,
}

impl FrameDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        self.acc.extend_from_slice(chunk);
        let mut frames = Vec::new();
        loop {
            let start = self.acc.windows(2).position(|w| w[0] == 0x55 && w[1] == 0x60);
            let Some(pos) = start else {
                if self.acc.len() > 512 {
                    self.acc.clear();
                }
                break;
            };
            if pos > 0 {
                self.acc.drain(..pos);
            }
            if self.acc.len() < 8 {
                break;
            }
            let payload_len = usize::from(self.acc[5]);
            let total = 8 + payload_len + 2;
            if self.acc.len() < total {
                break;
            }
            let frame: Vec<u8> = self.acc.drain(..total).collect();
            frames.push(frame);
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc16_modbus_known_vector() {
        assert_eq!(crc16(b"123456789"), 0x4B37);
    }

    #[test]
    fn build_and_decode_roundtrip() {
        let pkt = build(CMD_SET_LATENCY, &[0x01, 0x00]);
        assert_eq!(pkt[0], 0x55);
        assert_eq!(pkt[1], 0x60);
        assert_eq!(pkt[2], 0x01);
        assert_eq!(get_command(&pkt), CMD_SET_LATENCY);
        assert_eq!(pkt[5], 2);
        let expected_crc = crc16(&pkt[..pkt.len() - 2]);
        let got_crc = u16::from(pkt[pkt.len() - 2]) | (u16::from(pkt[pkt.len() - 1]) << 8);
        assert_eq!(got_crc, expected_crc);

        let mut dec = FrameDecoder::default();
        let mut garbage = vec![0xAA, 0xBB, 0x55, 0x00];
        garbage.extend_from_slice(&pkt[..5]);
        assert!(dec.push(&garbage).is_empty());
        let out = dec.push(&pkt[5..]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0], pkt);
    }

    #[test]
    fn parse_battery_reads_all_units() {
        let frame = [
            0x55, 0x60, 0x01, 0x07, 0x40, 0x07, 0x00, 0x01, 0x03, // count = 3
            0x02, 85, // left 85%
            0x03, 90 | 0x80, // right 90% charging
            0x04, 60, // case 60%
            0x00, 0x00,
        ];
        let b = parse_battery(&frame);
        assert_eq!(b.left_pct, Some(85));
        assert!(!b.left_charging);
        assert_eq!(b.right_pct, Some(90));
        assert!(b.right_charging);
        assert_eq!(b.case_pct, Some(60));
        assert!(!b.case_charging);
    }

    #[test]
    fn parse_latency_ignores_empty_payload() {
        // Simulated 0x4040 response with payload_len=0 and CRC starting with 0xFF
        let empty = [0x55, 0x60, 0x01, 0x40, 0x40, 0x00, 0x00, 0x01, 0xFF, 0x12];
        assert_eq!(parse_latency(&empty), None);

        let on = [0x55, 0x60, 0x01, 0x41, 0x40, 0x01, 0x00, 0x02, 0x01, 0x00, 0x00];
        assert_eq!(parse_latency(&on), Some(true));

        let off = [0x55, 0x60, 0x01, 0x41, 0x40, 0x01, 0x00, 0x03, 0x02, 0x00, 0x00];
        assert_eq!(parse_latency(&off), Some(false));
    }

    #[test]
    fn parse_anc_and_bass() {
        let mut anc_frame = vec![0u8; 15];
        anc_frame[0..5].copy_from_slice(&[0x55, 0x60, 0x01, 0x1E, 0x40]);
        anc_frame[12] = AncMode::Transparency as u8;
        assert_eq!(parse_anc(&anc_frame), Some(AncMode::Transparency));

        let bass_frame = [0x55, 0x60, 0x01, 0x4E, 0x40, 0x02, 0x00, 0x01, 0x01, 0x06, 0x00, 0x00];
        assert_eq!(parse_enhanced_bass(&bass_frame), Some((true, 3)));
    }
}

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::hid::{enumerate, HidDeviceInfo, HidSession};
use crate::model::{ConnectionStatus, EQ_CUSTOM, EQ_FLAT, EQ_GAME, EQ_MOVIE, EQ_MUSIC};

pub const RAZER_VID: u16 = 0x1532;
pub const PID_YS_TECH: u16 = 0x0550;
pub const PID_MACRONIX: u16 = 0x0552;
pub const PID_2021_UNSUPPORTED: u16 = 0x0536;
pub const PID_CHROMA_UNSUPPORTED: u16 = 0x0574;

pub const VENDOR_USAGE_PAGE: u16 = 0xFF00;
pub const REPORT_ID_YS_TECH: u8 = 0x02;
pub const REPORT_ID_MACRONIX: u8 = 0x01;
pub const REPORT_LENGTH: usize = 64;

pub const CMD_VERSION: u8 = 0x02;
pub const CMD_EQ_PRESET: u8 = 0x13;
pub const CMD_GAMING_MODE: u8 = 0x14;
pub const CMD_CUSTOM_EQ: u8 = 0x15;
pub const CMD_LINK_EVENT: u8 = 0x20;
pub const CMD_BATTERY: u8 = 0x21;
pub const CMD_DO_NOT_DISTURB: u8 = 0x27;
pub const CMD_CABLE: u8 = 0x2A;
pub const CMD_STANDBY: u8 = 0x2C;

const RACE_GET_BATTERY_VOLTAGE: u8 = 0x31;

pub const EQ_BAND_LABELS: [&str; 10] = [
    "31 Hz", "63 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz", "16 kHz",
];

pub const VALID_STANDBY_MINUTES: [i32; 6] = [0, 5, 15, 30, 45, 60];

const VOLTAGE_CURVE: [i32; 11] = [3300, 3680, 3750, 3790, 3830, 3870, 3910, 3960, 4020, 4080, 4150];

static SEQUENCE: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Debug)]
pub struct HeadsetProtocolSnapshot {
    pub battery_percent: i32,
    pub is_charging: bool,
    pub millivolts: Option<i32>,
    pub firmware_version: String,
    pub eq_preset: u8,
    pub custom_eq_bands: [i32; 10],
    pub standby_minutes: i32,
    pub gaming_mode: bool,
    pub do_not_disturb: bool,
    pub dongle_pid: u16,
    pub dongle_description: String,
}

#[derive(Clone, Debug)]
pub struct BatteryQuickReading {
    pub battery_percent: i32,
    pub is_charging: bool,
    pub millivolts: Option<i32>,
    pub dongle_pid: u16,
    pub dongle_description: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsolicitedHeadsetEvent {
    pub command_id: u8,
    pub value: u8,
}

pub fn is_valid_eq_preset(val: u8) -> bool {
    matches!(val, EQ_FLAT | EQ_GAME | EQ_MUSIC | EQ_MOVIE | EQ_CUSTOM)
}

pub fn dongle_description(pid: u16) -> String {
    match pid {
        PID_YS_TECH => "Razer Barracuda X (2022) — 2.4 GHz YS-Tech Alıcı (0550)".into(),
        PID_MACRONIX => "Razer Barracuda X (2022) — 2.4 GHz Macronix Alıcı (0552)".into(),
        PID_2021_UNSUPPORTED => "Razer Barracuda X (2021) — Desteklenmeyen Alıcı (0536)".into(),
        PID_CHROMA_UNSUPPORTED => "Razer Barracuda X Chroma — Desteklenmeyen Alıcı (0574)".into(),
        _ => format!("Razer USB Alıcı (0x{:04X})", pid),
    }
}

pub fn report_id(pid: u16) -> u8 {
    if pid == PID_MACRONIX {
        REPORT_ID_MACRONIX
    } else {
        REPORT_ID_YS_TECH
    }
}

pub fn find_control_interfaces() -> Vec<HidDeviceInfo> {
    let mut list: Vec<HidDeviceInfo> = enumerate(Some(RAZER_VID), Some(&[PID_YS_TECH, PID_MACRONIX]))
        .into_iter()
        .filter(|i| {
            i.usage_page == VENDOR_USAGE_PAGE && i.input_report_len > 0 && i.output_report_len > 0
        })
        .collect();
    list.sort_by_key(|i| {
        if i.input_report_len == REPORT_LENGTH && i.output_report_len == REPORT_LENGTH {
            0
        } else {
            1
        }
    });
    list
}

pub fn find_unsupported_known_dongle() -> Option<u16> {
    enumerate(Some(RAZER_VID), Some(&[PID_2021_UNSUPPORTED, PID_CHROMA_UNSUPPORTED]))
        .first()
        .map(|d| d.product_id)
}

pub fn crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if (crc & 0x8000) != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn build_ystech_frame(race_payload: &[u8], report_len: usize) -> Vec<u8> {
    let mut frame = vec![0u8; report_len];
    frame[0] = REPORT_ID_YS_TECH;
    frame[1] = 0x80;
    frame[2] = race_payload.len() as u8;
    let n = race_payload.len().min(report_len.saturating_sub(5));
    frame[5..5 + n].copy_from_slice(&race_payload[..n]);
    let crc = crc16_xmodem(&frame);
    frame[3] = (crc & 0xFF) as u8;
    frame[4] = (crc >> 8) as u8;
    frame
}

pub fn build_macronix_frame(race_payload: &[u8], report_len: usize) -> Vec<u8> {
    let mut frame = vec![0u8; report_len];
    frame[0] = REPORT_ID_MACRONIX;
    frame[1] = 0x80;
    frame[2] = race_payload.len() as u8;
    let n = race_payload.len().min(report_len.saturating_sub(3));
    frame[3..3 + n].copy_from_slice(&race_payload[..n]);
    frame
}

pub fn extract_chunk(report: &[u8], report_id: u8) -> Vec<u8> {
    if report_id == REPORT_ID_YS_TECH && report.len() >= 2 && report[0] == REPORT_ID_YS_TECH {
        let len = (report[1] as usize).min(report.len() - 2);
        if len == 0 {
            return Vec::new();
        }
        return report[2..2 + len].to_vec();
    }
    if report_id == REPORT_ID_MACRONIX
        && report.len() >= 3
        && report[0] == REPORT_ID_MACRONIX
        && report[1] == 0x80
    {
        let len = (report[2] as usize).min(report.len() - 3);
        if len == 0 {
            return Vec::new();
        }
        return report[3..3 + len].to_vec();
    }
    Vec::new()
}

#[derive(Default)]
pub struct FrameAssembler {
    buf: Vec<u8>,
}

impl FrameAssembler {
    pub fn new() -> Self {
        Self { buf: Vec::with_capacity(128) }
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    pub fn feed(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(data);
        let mut frames = Vec::new();
        loop {
            let Some(start) = find_header(&self.buf) else {
                if self.buf.last() == Some(&0x50) {
                    self.buf.clear();
                    self.buf.push(0x50);
                } else {
                    self.buf.clear();
                }
                return frames;
            };
            if start > 0 {
                self.buf.drain(0..start);
            }
            if self.buf.len() < 10 {
                return frames;
            }
            let payload_len = self.buf[8] as usize | ((self.buf[9] as usize) << 8);
            let total_len = 10 + payload_len;
            if total_len > 512 {
                self.buf.drain(0..2);
                continue;
            }
            if self.buf.len() < total_len {
                return frames;
            }
            let frame = self.buf[..total_len].to_vec();
            self.buf.drain(0..total_len);
            frames.push(frame);
        }
    }
}

fn find_header(buf: &[u8]) -> Option<usize> {
    if buf.len() < 2 {
        return None;
    }
    (0..buf.len() - 1).find(|&i| buf[i] == 0x50 && buf[i + 1] == 0x49)
}

pub fn parse_unsolicited_event(frame: &[u8]) -> Option<UnsolicitedHeadsetEvent> {
    if frame.len() >= 14
        && frame[0] == 0x50
        && frame[1] == 0x49
        && frame[2] == 0x08
        && frame[11] == 0x02
    {
        Some(UnsolicitedHeadsetEvent {
            command_id: frame[10],
            value: frame[13],
        })
    } else {
        None
    }
}

pub fn voltage_to_percent(mv: i32) -> i32 {
    if mv <= VOLTAGE_CURVE[0] {
        return 0;
    }
    for i in 1..VOLTAGE_CURVE.len() {
        if mv < VOLTAGE_CURVE[i] {
            return (i as i32 - 1) * 10
                + (mv - VOLTAGE_CURVE[i - 1]) * 10 / (VOLTAGE_CURVE[i] - VOLTAGE_CURVE[i - 1]);
        }
    }
    100
}

pub fn validate_setting(cmd: u8, values: &[u8]) -> Result<(), String> {
    if cmd == CMD_CUSTOM_EQ {
        if values.len() != 10 || values.iter().any(|&v| v > 10) {
            return Err("Özel EQ 10 bant ve 0-10 aralığında olmalıdır.".into());
        }
        return Ok(());
    }
    if values.len() != 1 {
        return Err(format!("Komut 0x{:02X} tek bayt değer bekler.", cmd));
    }
    let val = values[0];
    let ok = match cmd {
        CMD_EQ_PRESET => is_valid_eq_preset(val),
        CMD_GAMING_MODE => val == 0 || val == 1,
        CMD_DO_NOT_DISTURB => val == 0 || val == 1,
        CMD_STANDBY => VALID_STANDBY_MINUTES.contains(&(val as i32)),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("Komut 0x{:02X} için geçersiz değer: 0x{:02X}.", cmd, val))
    }
}

fn next_sequence() -> u8 {
    let prev = SEQUENCE.fetch_add(1, Ordering::SeqCst) % 127;
    prev + 1
}

fn execute_in_remote_mode<T>(
    mut action: impl FnMut(&mut HidSession, &mut FrameAssembler, u8) -> Option<T>,
) -> (Option<T>, ConnectionStatus, Option<HidDeviceInfo>) {
    let mut failure = ConnectionStatus::DongleNotFound;
    let mut matched: Option<HidDeviceInfo> = None;

    let candidates = find_control_interfaces();
    if candidates.is_empty() {
        let status = if find_unsupported_known_dongle().is_some() {
            ConnectionStatus::UnsupportedDongle
        } else {
            ConnectionStatus::DongleNotFound
        };
        return (None, status, None);
    }

    for info in candidates {
        matched = Some(info.clone());
        let rid = report_id(info.product_id);
        let mut session = match HidSession::open(info.clone(), false) {
            Ok(s) => s,
            Err(_) => {
                failure = ConnectionStatus::DisconnectedOrOff;
                continue;
            }
        };
        session.flush();
        let mut assembler = FrameAssembler::new();

        if rid == REPORT_ID_MACRONIX {
            try_macronix_handshake(&session);
        }

        let remote_reply = send_remote_mode(&session, &mut assembler, rid, true);
        match remote_reply {
            Some(reply) if reply.len() >= 13 && reply[12] == 0x00 => {}
            _ => {
                failure = ConnectionStatus::DisconnectedOrOff;
                continue;
            }
        }

        let result = action(&mut session, &mut assembler, rid);
        let _ = send_remote_mode(&session, &mut assembler, rid, false);
        drop(session);

        if result.is_some() {
            failure = ConnectionStatus::Connected;
            return (result, failure, matched);
        }
        failure = ConnectionStatus::DisconnectedOrOff;
    }

    (None, failure, matched)
}

pub fn read_full_snapshot() -> (
    Option<HeadsetProtocolSnapshot>,
    ConnectionStatus,
    Option<HidDeviceInfo>,
) {
    execute_in_remote_mode(|session, assembler, rid| {
        let bat_bytes = get_customer_data(session, assembler, rid, CMD_BATTERY);
        let cable_bytes = get_customer_data(session, assembler, rid, CMD_CABLE);
        let mv = read_battery_voltage(session, assembler, rid);

        let percent = if let Some(b) = bat_bytes.as_ref().filter(|b| !b.is_empty() && b[0] <= 100)
        {
            b[0] as i32
        } else if let Some(v) = mv {
            voltage_to_percent(v)
        } else {
            return None;
        };

        let charging = cable_bytes
            .as_ref()
            .map(|b| !b.is_empty() && b[0] == 0x01)
            .unwrap_or(false);

        let ver_bytes = get_customer_data(session, assembler, rid, CMD_VERSION);
        let version = match ver_bytes.as_ref() {
            Some(v) if v.len() >= 4 => format!("{}.{}.{}.{}", v[0], v[1], v[2], v[3]),
            _ => "--".into(),
        };

        let eq_bytes = get_customer_data(session, assembler, rid, CMD_EQ_PRESET);
        let preset = match eq_bytes.as_ref() {
            Some(b) if !b.is_empty() && is_valid_eq_preset(b[0]) => b[0],
            _ => EQ_FLAT,
        };

        let custom_bytes = get_customer_data(session, assembler, rid, CMD_CUSTOM_EQ);
        let mut bands = [5i32; 10];
        if let Some(b) = custom_bytes.as_ref().filter(|b| b.len() >= 10) {
            for i in 0..10 {
                bands[i] = (b[i] as i32).clamp(0, 10);
            }
        }

        let standby_bytes = get_customer_data(session, assembler, rid, CMD_STANDBY);
        let standby = match standby_bytes.as_ref() {
            Some(b) if !b.is_empty() && VALID_STANDBY_MINUTES.contains(&(b[0] as i32)) => {
                b[0] as i32
            }
            _ => 15,
        };

        let gaming_bytes = get_customer_data(session, assembler, rid, CMD_GAMING_MODE);
        let gaming = gaming_bytes
            .as_ref()
            .map(|b| !b.is_empty() && b[0] == 0x01)
            .unwrap_or(false);

        let dnd_bytes = get_customer_data(session, assembler, rid, CMD_DO_NOT_DISTURB);
        let dnd = dnd_bytes
            .as_ref()
            .map(|b| !b.is_empty() && b[0] == 0x01)
            .unwrap_or(false);

        Some(HeadsetProtocolSnapshot {
            battery_percent: percent,
            is_charging: charging,
            millivolts: mv,
            firmware_version: version,
            eq_preset: preset,
            custom_eq_bands: bands,
            standby_minutes: standby,
            gaming_mode: gaming,
            do_not_disturb: dnd,
            dongle_pid: session.info.product_id,
            dongle_description: dongle_description(session.info.product_id),
        })
    })
}

pub fn read_battery_quick() -> (
    Option<BatteryQuickReading>,
    ConnectionStatus,
    Option<HidDeviceInfo>,
) {
    execute_in_remote_mode(|session, assembler, rid| {
        let bat_bytes = get_customer_data(session, assembler, rid, CMD_BATTERY);
        let cable_bytes = get_customer_data(session, assembler, rid, CMD_CABLE);
        let mut mv = None;

        let percent = if let Some(b) = bat_bytes.as_ref().filter(|b| !b.is_empty() && b[0] <= 100)
        {
            b[0] as i32
        } else {
            let v = read_battery_voltage(session, assembler, rid)?;
            mv = Some(v);
            voltage_to_percent(v)
        };

        let charging = cable_bytes
            .as_ref()
            .map(|b| !b.is_empty() && b[0] == 0x01)
            .unwrap_or(false);

        Some(BatteryQuickReading {
            battery_percent: percent,
            is_charging: charging,
            millivolts: mv,
            dongle_pid: session.info.product_id,
            dongle_description: dongle_description(session.info.product_id),
        })
    })
}

pub fn write_settings(changes: &[(u8, Vec<u8>)]) -> (Result<bool, String>, ConnectionStatus) {
    for (cmd, values) in changes {
        if let Err(e) = validate_setting(*cmd, values) {
            return (Err(e), ConnectionStatus::DongleNotFound);
        }
    }

    let (result, failure, _) = execute_in_remote_mode(|session, assembler, rid| {
        for (cmd, values) in changes {
            if !set_customer_data(session, assembler, rid, *cmd, values) {
                return Some(false);
            }
        }
        Some(true)
    });

    match result {
        Some(ok) => (Ok(ok), failure),
        None => (Err(String::new()), failure),
    }
}

fn try_macronix_handshake(session: &HidSession) {
    let req = [REPORT_ID_MACRONIX, 0x40];
    if !session.write(&req, 500) {
        return;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        let remaining = 500u32.saturating_sub(start.elapsed().as_millis() as u32).max(1);
        let Some(r) = session.read(remaining) else {
            break;
        };
        if r.len() >= 4 && r[0] == REPORT_ID_MACRONIX && r[1] == 0x40 {
            return;
        }
    }
}

fn send_command_raw(session: &HidSession, rid: u8, race_payload: &[u8]) -> bool {
    let out_len = if session.info.output_report_len > 0 {
        session.info.output_report_len
    } else {
        REPORT_LENGTH
    };
    if rid == REPORT_ID_MACRONIX {
        let frame = build_macronix_frame(race_payload, out_len);
        return session.write(&frame, 800);
    }
    let ys_frame = build_ystech_frame(race_payload, out_len);
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        if !session.write(&ys_frame, 800) {
            return false;
        }
        let Some(ack) = session.get_input_report(REPORT_ID_YS_TECH) else {
            return false;
        };
        if ack.len() < 2 {
            return false;
        }
        if ack[1] == b'O' {
            return true;
        }
        if ack[1] != b'F' {
            return false;
        }
    }
    false
}

fn send_race(
    session: &HidSession,
    assembler: &mut FrameAssembler,
    rid: u8,
    group: u8,
    body: &[u8],
    matcher: impl Fn(&[u8], u8) -> bool,
    timeout_ms: u64,
) -> Option<Vec<u8>> {
    let seq = next_sequence();
    let mut race = Vec::with_capacity(4 + body.len());
    race.extend_from_slice(&[0x50, 0x41, group, seq]);
    race.extend_from_slice(body);

    if !send_command_raw(session, rid, &race) {
        return None;
    }

    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(timeout_ms) {
        let remaining = timeout_ms.saturating_sub(start.elapsed().as_millis() as u64).max(1) as u32;
        let Some(report) = session.read(remaining) else {
            continue;
        };
        let chunk = extract_chunk(&report, rid);
        if chunk.is_empty() {
            continue;
        }
        for frame in assembler.feed(&chunk) {
            if frame.len() >= 12 && matcher(&frame, seq) {
                return Some(frame);
            }
        }
    }
    None
}

fn send_remote_mode(
    session: &HidSession,
    assembler: &mut FrameAssembler,
    rid: u8,
    enable: bool,
) -> Option<Vec<u8>> {
    let body = [0x02, 0xE1, if enable { 0x01 } else { 0x00 }];
    send_race(
        session,
        assembler,
        rid,
        0x0E,
        &body,
        |f, seq| f.len() >= 13 && f[10] == 0x0E && f[11] == (0x80 | (seq & 0x7F)),
        800,
    )
}

fn get_customer_data(
    session: &HidSession,
    assembler: &mut FrameAssembler,
    rid: u8,
    cmd: u8,
) -> Option<Vec<u8>> {
    let body = [0x03, cmd, 0x00, 0x00];
    let frame = send_race(
        session,
        assembler,
        rid,
        0x08,
        &body,
        |f, _| f.len() >= 13 && f[2] == 0x08 && f[10] == cmd && f[11] == 0x01,
        1500,
    )?;
    if frame.len() < 13 {
        return None;
    }
    let val_len = frame[12] as usize;
    if frame.len() < 13 + val_len {
        return None;
    }
    Some(frame[13..13 + val_len].to_vec())
}

fn set_customer_data(
    session: &HidSession,
    assembler: &mut FrameAssembler,
    rid: u8,
    cmd: u8,
    values: &[u8],
) -> bool {
    let set_cmd = cmd | 0x80;
    let mut body = Vec::with_capacity(4 + values.len());
    body.push((3 + values.len()) as u8);
    body.push(set_cmd);
    body.push(0x00);
    body.push(values.len() as u8);
    body.extend_from_slice(values);

    let _ = send_race(
        session,
        assembler,
        rid,
        0x08,
        &body,
        |f, _| f.len() >= 12 && f[2] == 0x08 && f[10] == set_cmd,
        1500,
    );

    match get_customer_data(session, assembler, rid, cmd) {
        Some(readback) => readback == values,
        None => false,
    }
}

fn read_battery_voltage(
    session: &HidSession,
    assembler: &mut FrameAssembler,
    rid: u8,
) -> Option<i32> {
    let body = [0x01, 0x00, RACE_GET_BATTERY_VOLTAGE];
    let frame = send_race(
        session,
        assembler,
        rid,
        0x06,
        &body,
        |f, seq| f.len() >= 15 && f[10] == 0x06 && f[11] == (0x80 | (seq & 0x7F)),
        600,
    )?;
    if frame.len() < 15 || frame[12] != 0x00 {
        return None;
    }
    let mv = frame[13] as i32 | ((frame[14] as i32) << 8);
    if (2500..=4500).contains(&mv) {
        Some(mv)
    } else {
        None
    }
}

fn from_hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Unit tests mirroring the old C# --selftest checks (CRC, frame parsing, split packets, validation, voltage curve).
pub fn run_self_test() -> Result<(), String> {
    let crc = crc16_xmodem(b"123456789");
    if crc != 0x31C3 {
        return Err(format!("CRC-16/XMODEM hatası: 0x{:04X} != 0x31C3", crc));
    }

    let ack = from_hex("504901C05931290103000E8400");
    let reply = from_hex("504908FAB8CE1701040021010126");
    let mut combined = Vec::new();
    combined.push(REPORT_ID_YS_TECH);
    combined.push((ack.len() + reply.len()) as u8);
    combined.extend_from_slice(&ack);
    combined.extend_from_slice(&reply);

    let mut asm = FrameAssembler::new();
    let frames = asm.feed(&extract_chunk(&combined, REPORT_ID_YS_TECH));
    if frames.len() != 2 || frames[0] != ack || frames[1] != reply {
        return Err("YS-Tech çoklu çerçeve ayrıştırma hatası.".into());
    }
    if parse_unsolicited_event(&frames[0]).is_some()
        || parse_unsolicited_event(&frames[1]).is_some()
    {
        return Err("Yanıt paketi yanlışlıkla olay olarak işaretlendi.".into());
    }

    let plugged = from_hex("021C504908FC042D6700040021020135504908FD042D670004002A020101");
    let ev_frames = FrameAssembler::new().feed(&extract_chunk(&plugged, REPORT_ID_YS_TECH));
    let events: Vec<UnsolicitedHeadsetEvent> =
        ev_frames.iter().filter_map(|f| parse_unsolicited_event(f)).collect();
    if events.len() != 2
        || events[0] != (UnsolicitedHeadsetEvent { command_id: CMD_BATTERY, value: 0x35 })
        || events[1] != (UnsolicitedHeadsetEvent { command_id: CMD_CABLE, value: 0x01 })
    {
        return Err("Unsolicited olay ayrıştırma hatası.".into());
    }

    let link = from_hex("504908F70D326900040020020100");
    let mut m1 = vec![REPORT_ID_MACRONIX, 0x80, 6];
    m1.extend_from_slice(&link[..6]);
    let mut m2 = vec![REPORT_ID_MACRONIX, 0x80, 8];
    m2.extend_from_slice(&link[6..14]);
    let mut m_asm = FrameAssembler::new();
    if !m_asm.feed(&extract_chunk(&m1, REPORT_ID_MACRONIX)).is_empty() {
        return Err("Bölünmüş Macronix paketi erken tamamlandı.".into());
    }
    let m_frames = m_asm.feed(&extract_chunk(&m2, REPORT_ID_MACRONIX));
    if m_frames.len() != 1
        || parse_unsolicited_event(&m_frames[0])
            != Some(UnsolicitedHeadsetEvent { command_id: CMD_LINK_EVENT, value: 0 })
    {
        return Err("Bölünmüş Macronix paketi birleştirme hatası.".into());
    }

    let bad_cases: [(u8, Vec<u8>); 5] = [
        (CMD_STANDBY, vec![7]),
        (CMD_EQ_PRESET, vec![1]),
        (CMD_GAMING_MODE, vec![2]),
        (CMD_CUSTOM_EQ, vec![5, 5, 5, 5, 5, 5, 5, 5, 5]),
        (CMD_CUSTOM_EQ, vec![11, 5, 5, 5, 5, 5, 5, 5, 5, 5]),
    ];
    for (cmd, vals) in bad_cases {
        if validate_setting(cmd, &vals).is_ok() {
            return Err(format!("Geçersiz ayar reddedilmedi: 0x{:02X}", cmd));
        }
    }

    let p3300 = voltage_to_percent(3300);
    let p4150 = voltage_to_percent(4150);
    let p3975 = voltage_to_percent(3975);
    if p3300 != 0 || p4150 != 100 || !(65..=78).contains(&p3975) {
        return Err("Voltaj-yüzde dönüşüm hatası.".into());
    }

    Ok(())
}

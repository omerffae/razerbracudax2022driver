use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;

use crate::events::AppEvent;
use crate::hid::HidSession;
use crate::model::{ConnectionStatus, HeadsetState, EQ_CUSTOM};
use crate::protocol::{
    self, BatteryQuickReading, CMD_BATTERY, CMD_CABLE, CMD_CUSTOM_EQ, CMD_DO_NOT_DISTURB,
    CMD_EQ_PRESET, CMD_GAMING_MODE, CMD_LINK_EVENT, CMD_STANDBY, VALID_STANDBY_MINUTES,
};

pub enum HeadsetCmd {
    Refresh { full: bool },
    ApplyEqPreset(u8),
    ApplyCustomEq([i32; 10], bool),
    ApplyStandby(i32),
    ApplyGaming(bool),
    ApplyDnd(bool),
    SetPollInterval(u32),
    DeviceChanged,
    Shutdown,
}

struct Shared {
    state: HeadsetState,
    has_loaded_settings: bool,
    ever_connected: bool,
}

struct FullUpdate {
    firmware_version: String,
    eq_preset: u8,
    custom_eq_bands: [i32; 10],
    standby_minutes: i32,
    gaming_mode: bool,
    do_not_disturb: bool,
}

fn send_state(shared: &Mutex<Shared>, tx: &Sender<AppEvent>) {
    if let Ok(s) = shared.lock() {
        let _ = tx.send(AppEvent::Headset(s.state.clone()));
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_online(
    shared: &Mutex<Shared>,
    tx: &Sender<AppEvent>,
    battery_percent: i32,
    is_charging: bool,
    millivolts: Option<i32>,
    dongle_pid: u16,
    dongle_description: String,
    full: Option<FullUpdate>,
) {
    let mut history_event: Option<&'static str> = None;
    {
        let mut s = match shared.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let was_online = s.state.connection_status.is_online();
        let prev_charging = s.state.is_charging;
        let prev_bat = s.state.battery_percent;
        let now = Utc::now();

        s.state.connection_status = if is_charging {
            ConnectionStatus::Charging
        } else {
            ConnectionStatus::Connected
        };
        s.state.battery_percent = Some(battery_percent);
        s.state.is_charging = is_charging;
        if millivolts.is_some() {
            s.state.millivolts = millivolts;
        }
        s.state.dongle_pid = Some(dongle_pid);
        s.state.dongle_description = dongle_description;
        s.state.last_seen_utc = Some(now);
        if !was_online || s.state.connected_since_utc.is_none() {
            s.state.connected_since_utc = Some(now);
        }

        if let Some(f) = full {
            s.state.firmware_version = f.firmware_version;
            s.state.eq_preset = f.eq_preset;
            s.state.custom_eq_bands = f.custom_eq_bands;
            s.state.standby_minutes = f.standby_minutes;
            s.state.gaming_mode = f.gaming_mode;
            s.state.do_not_disturb = f.do_not_disturb;
        }

        s.state.status_message = Some(if is_charging {
            "2.4 GHz bağlı — USB-C ile şarj oluyor".into()
        } else {
            "2.4 GHz kablosuz bağlantı aktif".into()
        });

        s.ever_connected = true;

        if !was_online {
            history_event = Some("Bağlandı");
        } else if !prev_charging && is_charging {
            history_event = Some("Şarj Başladı");
        } else if prev_charging && !is_charging {
            history_event = Some("Şarj Bitti");
        } else if prev_bat != Some(battery_percent) {
            history_event = Some(if is_charging { "Şarj" } else { "Deşarj" });
        }

        let snap = s.state.clone();
        drop(s);
        let _ = tx.send(AppEvent::Headset(snap));
    }

    if let Some(ev) = history_event {
        let _ = tx.send(AppEvent::BatteryEvent {
            percent: battery_percent,
            is_charging,
            event_type: ev.to_string(),
            millivolts,
        });
    }
}

fn handle_offline(
    shared: &Mutex<Shared>,
    tx: &Sender<AppEvent>,
    status: ConnectionStatus,
    dongle_pid: Option<u16>,
    explicit_link_down: bool,
) {
    let mut history_event: Option<&'static str> = None;
    let mut last_bat: Option<i32> = None;
    let mut last_mv: Option<i32> = None;
    {
        let mut s = match shared.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let was_online = s.state.connection_status.is_online();
        last_bat = s.state.battery_percent;
        last_mv = s.state.millivolts;
        let now = Utc::now();

        if status == ConnectionStatus::DongleNotFound {
            s.state.connection_status = ConnectionStatus::DongleNotFound;
            s.state.dongle_pid = None;
            s.state.dongle_description = "2.4 GHz USB Alıcı Algılanmadı".into();
            s.state.status_message = Some("USB-C / USB-A 2.4 GHz alıcıyı bilgisayara takın".into());
            s.has_loaded_settings = false;
        } else if status == ConnectionStatus::UnsupportedDongle {
            let other = protocol::find_unsupported_known_dongle();
            s.state.connection_status = ConnectionStatus::UnsupportedDongle;
            s.state.dongle_pid = other;
            s.state.dongle_description = match other {
                Some(pid) => protocol::dongle_description(pid),
                None => "Desteklenmeyen Razer Alıcı".into(),
            };
            s.state.status_message =
                Some("Yalnızca Razer Barracuda X (2022) 0550/0552 alıcıları desteklenir".into());
            s.has_loaded_settings = false;
        } else {
            if let Some(pid) = dongle_pid {
                s.state.dongle_pid = Some(pid);
                s.state.dongle_description = protocol::dongle_description(pid);
            }
            let recent = s
                .state
                .last_seen_utc
                .map(|t| (now - t).num_minutes() < 45)
                .unwrap_or(false);
            let treat_as_sleep = (was_online || s.ever_connected) && (explicit_link_down || recent);
            s.state.connection_status = if treat_as_sleep {
                ConnectionStatus::Sleeping
            } else {
                ConnectionStatus::DisconnectedOrOff
            };
            s.state.is_charging = false;
            s.state.status_message = Some(if treat_as_sleep {
                "2.4 GHz alıcı hazır — Kulaklık uyku modunda veya kapatıldı".into()
            } else {
                "2.4 GHz alıcı takılı — Kulaklık kapalı, Bluetooth modunda veya menzil dışında".into()
            });
        }

        if was_online {
            history_event = Some(if s.state.connection_status == ConnectionStatus::Sleeping {
                "Uyku / Bağlantı Kesildi"
            } else {
                "Bağlantı Kesildi"
            });
        }

        let snap = s.state.clone();
        drop(s);
        let _ = tx.send(AppEvent::Headset(snap));
    }

    if let (Some(ev), Some(bat)) = (history_event, last_bat) {
        let _ = tx.send(AppEvent::BatteryEvent {
            percent: bat,
            is_charging: false,
            event_type: ev.to_string(),
            millivolts: last_mv,
        });
    }
}

fn poll_once(shared: &Mutex<Shared>, tx: &Sender<AppEvent>, full: bool) {
    if full {
        let (snap, fail, dongle) = protocol::read_full_snapshot();
        if let Some(s) = snap {
            apply_online(
                shared,
                tx,
                s.battery_percent,
                s.is_charging,
                s.millivolts,
                s.dongle_pid,
                s.dongle_description,
                Some(FullUpdate {
                    firmware_version: s.firmware_version,
                    eq_preset: s.eq_preset,
                    custom_eq_bands: s.custom_eq_bands,
                    standby_minutes: s.standby_minutes,
                    gaming_mode: s.gaming_mode,
                    do_not_disturb: s.do_not_disturb,
                }),
            );
            if let Ok(mut g) = shared.lock() {
                g.has_loaded_settings = true;
            }
            return;
        }
        handle_offline(shared, tx, fail, dongle.map(|d| d.product_id), false);
    } else {
        let (quick, fail, dongle) = protocol::read_battery_quick();
        if let Some(BatteryQuickReading {
            battery_percent,
            is_charging,
            millivolts,
            dongle_pid,
            dongle_description,
        }) = quick
        {
            apply_online(
                shared,
                tx,
                battery_percent,
                is_charging,
                millivolts,
                dongle_pid,
                dongle_description,
                None,
            );
            return;
        }
        handle_offline(shared, tx, fail, dongle.map(|d| d.product_id), false);
    }
}

fn send_footer(tx: &Sender<AppEvent>, msg: impl Into<String>) {
    let _ = tx.send(AppEvent::Footer(msg.into()));
}

fn write_changes(
    shared: &Mutex<Shared>,
    tx: &Sender<AppEvent>,
    changes: &[(u8, Vec<u8>)],
    on_success: impl FnOnce(&mut HeadsetState),
    ok_message: &str,
    fail_message: &str,
) {
    let (result, status) = protocol::write_settings(changes);
    match result {
        Ok(true) => {
            if let Ok(mut s) = shared.lock() {
                on_success(&mut s.state);
                s.state.last_seen_utc = Some(Utc::now());
                s.state.status_message = Some(ok_message.to_string());
                let snap = s.state.clone();
                drop(s);
                let _ = tx.send(AppEvent::Headset(snap));
            }
            send_footer(tx, ok_message);
        }
        Ok(false) => {
            send_footer(tx, fail_message);
        }
        Err(e) => {
            if e.is_empty() {
                handle_offline(shared, tx, status, None, false);
                send_footer(
                    tx,
                    if status == ConnectionStatus::DongleNotFound {
                        "2.4 GHz USB alıcı bulunamadı."
                    } else {
                        "Kulaklık yanıt vermiyor (kapalı veya uyku modunda)."
                    },
                );
            } else {
                send_footer(tx, format!("Yazma hatası: {}", e));
            }
        }
    }
}

fn handle_command(
    cmd: HeadsetCmd,
    shared: &Mutex<Shared>,
    tx: &Sender<AppEvent>,
    poll_interval: &mut u32,
) -> bool {
    match cmd {
        HeadsetCmd::Refresh { full } => {
            poll_once(shared, tx, full);
        }
        HeadsetCmd::ApplyEqPreset(preset) => {
            write_changes(
                shared,
                tx,
                &[(CMD_EQ_PRESET, vec![preset])],
                |st| st.eq_preset = preset,
                "EQ profili kulaklığa uygulandı.",
                "EQ profili uygulanamadı. Kulaklığın açık ve bağlı olduğundan emin olun.",
            );
        }
        HeadsetCmd::ApplyCustomEq(bands, switch_to_custom) => {
            let raw: Vec<u8> = bands.iter().map(|&b| b.clamp(0, 10) as u8).collect();
            let mut changes = vec![(CMD_CUSTOM_EQ, raw.clone())];
            if switch_to_custom {
                changes.push((CMD_EQ_PRESET, vec![EQ_CUSTOM]));
            }
            write_changes(
                shared,
                tx,
                &changes,
                |st| {
                    for i in 0..10 {
                        st.custom_eq_bands[i] = raw[i] as i32;
                    }
                    if switch_to_custom {
                        st.eq_preset = EQ_CUSTOM;
                    }
                },
                "Özel 10-bant EQ kulaklığa kaydedildi.",
                "Özel EQ kulaklığa yazılamadı.",
            );
        }
        HeadsetCmd::ApplyStandby(minutes) => {
            if !VALID_STANDBY_MINUTES.contains(&minutes) {
                send_footer(tx, "Desteklenmeyen otomatik kapanma süresi.");
                return false;
            }
            let ok_msg = if minutes == 0 {
                "Otomatik kapanma kapatıldı.".to_string()
            } else {
                format!("Otomatik kapanma {} dakika olarak ayarlandı.", minutes)
            };
            write_changes(
                shared,
                tx,
                &[(CMD_STANDBY, vec![minutes as u8])],
                |st| st.standby_minutes = minutes,
                &ok_msg,
                "Otomatik kapanma süresi kulaklığa yazılamadı.",
            );
        }
        HeadsetCmd::ApplyGaming(enabled) => {
            write_changes(
                shared,
                tx,
                &[(CMD_GAMING_MODE, vec![if enabled { 1 } else { 0 }])],
                |st| st.gaming_mode = enabled,
                if enabled {
                    "Düşük Gecikme (Oyun Modu) açıldı."
                } else {
                    "Düşük Gecikme (Oyun Modu) kapatıldı."
                },
                "Oyun modu ayarı kulaklığa yazılamadı.",
            );
        }
        HeadsetCmd::ApplyDnd(enabled) => {
            write_changes(
                shared,
                tx,
                &[(CMD_DO_NOT_DISTURB, vec![if enabled { 1 } else { 0 }])],
                |st| st.do_not_disturb = enabled,
                if enabled {
                    "Rahatsız Etme modu açıldı."
                } else {
                    "Rahatsız Etme modu kapatıldı."
                },
                "Rahatsız Etme ayarı kulaklığa yazılamadı.",
            );
        }
        HeadsetCmd::SetPollInterval(sec) => {
            *poll_interval = sec.clamp(5, 300);
        }
        HeadsetCmd::DeviceChanged => {
            if let Ok(mut s) = shared.lock() {
                s.has_loaded_settings = false;
            }
            std::thread::sleep(Duration::from_millis(900));
            poll_once(shared, tx, true);
        }
        HeadsetCmd::Shutdown => return true,
    }
    false
}

fn run_worker(
    shared: Arc<Mutex<Shared>>,
    tx: Sender<AppEvent>,
    cmd_rx: Receiver<HeadsetCmd>,
    mut poll_interval: u32,
) {
    poll_once(&shared, &tx, true);

    loop {
        let cur = shared
            .lock()
            .map(|s| s.state.connection_status)
            .unwrap_or(ConnectionStatus::DongleNotFound);
        let delay = if cur.is_online() { poll_interval } else { 5 };

        match cmd_rx.recv_timeout(Duration::from_secs(delay as u64)) {
            Ok(cmd) => {
                if handle_command(cmd, &shared, &tx, &mut poll_interval) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let loaded = shared.lock().map(|s| s.has_loaded_settings).unwrap_or(false);
                let full = !loaded || !cur.is_online();
                poll_once(&shared, &tx, full);
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn listener_loop(shared: Arc<Mutex<Shared>>, tx: Sender<AppEvent>, cmd_tx: Sender<HeadsetCmd>) {
    loop {
        let Some(info) = protocol::find_control_interfaces().into_iter().next() else {
            std::thread::sleep(Duration::from_secs(3));
            continue;
        };
        let rid = protocol::report_id(info.product_id);
        let mut assembler = protocol::FrameAssembler::new();
        let listener = match HidSession::open(info.clone(), true) {
            Ok(l) => l,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(2500));
                continue;
            }
        };

        loop {
            match listener.read_checked(5000) {
                Ok(Some(report)) => {
                    let chunk = protocol::extract_chunk(&report, rid);
                    if chunk.is_empty() {
                        continue;
                    }
                    for frame in assembler.feed(&chunk) {
                        if let Some(ev) = protocol::parse_unsolicited_event(&frame) {
                            let pid = info.product_id;
                            let desc = protocol::dongle_description(pid);
                            match ev.command_id {
                                CMD_BATTERY if ev.value <= 100 => {
                                    let (charging, mv) = shared
                                        .lock()
                                        .map(|s| (s.state.is_charging, s.state.millivolts))
                                        .unwrap_or((false, None));
                                    apply_online(
                                        &shared, &tx, ev.value as i32, charging, mv, pid,
                                        desc, None,
                                    );
                                }
                                CMD_CABLE => {
                                    let charging = ev.value == 0x01;
                                    let existing = shared.lock().ok().and_then(|s| {
                                        Some((s.state.battery_percent, s.state.millivolts))
                                    });
                                    match existing {
                                        Some((Some(pct), mv)) => apply_online(
                                            &shared, &tx, pct, charging, mv, pid, desc, None,
                                        ),
                                        _ => {
                                            let _ = cmd_tx.send(HeadsetCmd::Refresh { full: true });
                                        }
                                    }
                                }
                                CMD_LINK_EVENT => {
                                    if ev.value == 0x00 {
                                        handle_offline(
                                            &shared,
                                            &tx,
                                            ConnectionStatus::DisconnectedOrOff,
                                            Some(pid),
                                            true,
                                        );
                                    } else {
                                        if let Ok(mut s) = shared.lock() {
                                            s.has_loaded_settings = false;
                                        }
                                        let _ = cmd_tx.send(HeadsetCmd::Refresh { full: true });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(2500));
                    break;
                }
            }
        }
    }
}

pub fn spawn(event_tx: Sender<AppEvent>, poll_interval_seconds: u32) -> Sender<HeadsetCmd> {
    let (cmd_tx, cmd_rx) = channel();
    let shared = Arc::new(Mutex::new(Shared {
        state: HeadsetState::default(),
        has_loaded_settings: false,
        ever_connected: false,
    }));

    let worker_shared = shared.clone();
    let worker_tx = event_tx.clone();
    std::thread::Builder::new()
        .name("headset-worker".into())
        .spawn(move || run_worker(worker_shared, worker_tx, cmd_rx, poll_interval_seconds))
        .ok();

    let listener_shared = shared;
    let listener_tx = event_tx;
    let listener_cmd = cmd_tx.clone();
    std::thread::Builder::new()
        .name("headset-listener".into())
        .spawn(move || listener_loop(listener_shared, listener_tx, listener_cmd))
        .ok();

    cmd_tx
}

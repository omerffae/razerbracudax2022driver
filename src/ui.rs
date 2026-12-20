use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use chrono::Local;
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Margin, Pos2, Rect, RichText, Rounding, ScrollArea,
    Sense, Shape, Stroke, Vec2, ViewportCommand,
};

use crate::audio::AudioCmd;
use crate::events::{AppEvent, UpdateResult};
use crate::headset::HeadsetCmd;
use crate::hotkeys;
use crate::model::*;
use crate::protocol;
use crate::storage;
use crate::tray::{self, TrayModel};
use crate::{startup, updater};

pub struct UiChannels {
    pub start_minimized: bool,
    pub events: Receiver<AppEvent>,
    pub event_tx: Sender<AppEvent>,
    pub headset_tx: Sender<HeadsetCmd>,
    pub audio_tx: Sender<AudioCmd>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Equalizer,
    History,
    Settings,
}

#[derive(Clone, Copy)]
struct Palette {
    bg_primary: Color32,
    bg_sidebar: Color32,
    bg_card: Color32,
    bg_card_inner: Color32,
    bg_canvas: Color32,
    bg_footer: Color32,
    bg_input: Color32,
    bg_btn_secondary: Color32,
    bg_btn_hover: Color32,
    bg_nav_hover: Color32,
    bg_track: Color32,
    bg_ring_inner: Color32,
    border_subtle: Color32,
    border_control: Color32,
    border_inner: Color32,
    accent: Color32,
    nav_active_bg: Color32,
    primary_btn_text: Color32,
    slider_thumb_fill: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    text_muted: Color32,
    cyan: Color32,
    amber: Color32,
    danger: Color32,
    danger_soft: Color32,
    ceren: bool,
}

fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb(((hex >> 16) & 0xFF) as u8, ((hex >> 8) & 0xFF) as u8, (hex & 0xFF) as u8)
}

fn fade(color: Color32, t: f32) -> Color32 {
    let a = (color.a() as f32 * t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

impl Palette {
    fn razer() -> Self {
        Self {
            bg_primary: rgb(0x0A0D12),
            bg_sidebar: rgb(0x0E1219),
            bg_card: rgb(0x151B24),
            bg_card_inner: rgb(0x10161E),
            bg_canvas: rgb(0x0B0E14),
            bg_footer: rgb(0x0C1017),
            bg_input: rgb(0x10161E),
            bg_btn_secondary: rgb(0x1B2330),
            bg_btn_hover: rgb(0x273347),
            bg_nav_hover: rgb(0x18202B),
            bg_track: rgb(0x222C3A),
            bg_ring_inner: rgb(0x10161E),
            border_subtle: rgb(0x18202B),
            border_control: rgb(0x2A3546),
            border_inner: rgb(0x161D27),
            accent: rgb(0x44D62C),
            nav_active_bg: Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 34),
            primary_btn_text: rgb(0x061104),
            slider_thumb_fill: rgb(0xF8FAFC),
            text_primary: rgb(0xF1F5F9),
            text_secondary: rgb(0x94A3B8),
            text_muted: rgb(0x64748B),
            cyan: rgb(0x38BDF8),
            amber: rgb(0xF59E0B),
            danger: rgb(0xEF4444),
            danger_soft: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 44),
            ceren: false,
        }
    }

    fn ceren() -> Self {
        Self {
            bg_primary: rgb(0xFFF8FC),
            bg_sidebar: rgb(0xFDF0F6),
            bg_card: rgb(0xFFFFFF),
            bg_card_inner: rgb(0xFFF6FA),
            bg_canvas: rgb(0xFFFBFD),
            bg_footer: rgb(0xFDF0F6),
            bg_input: rgb(0xFFF9FC),
            bg_btn_secondary: rgb(0xFFF2F8),
            bg_btn_hover: rgb(0xFCE0ED),
            bg_nav_hover: rgb(0xFBE3EF),
            bg_track: rgb(0xF9DDE9),
            bg_ring_inner: rgb(0xFFF9FC),
            border_subtle: rgb(0xF7DCE8),
            border_control: rgb(0xF0BBD3),
            border_inner: rgb(0xF8DCE8),
            accent: rgb(0xEC4899),
            nav_active_bg: Color32::from_rgba_unmultiplied(0xEC, 0x48, 0x99, 32),
            primary_btn_text: rgb(0xFFFFFF),
            slider_thumb_fill: rgb(0xFFFFFF),
            text_primary: rgb(0x3B182C),
            text_secondary: rgb(0x7A4661),
            text_muted: rgb(0xA6708B),
            cyan: rgb(0x0284C7),
            amber: rgb(0xD97706),
            danger: rgb(0xE11D48),
            danger_soft: Color32::from_rgba_unmultiplied(0xE1, 0x1D, 0x48, 40),
            ceren: true,
        }
    }

    fn for_name(name: &str) -> Self {
        if name.eq_ignore_ascii_case("Ceren") {
            Palette::ceren()
        } else {
            Palette::razer()
        }
    }
}

struct App {
    events: Receiver<AppEvent>,
    event_tx: Sender<AppEvent>,
    headset_tx: Sender<HeadsetCmd>,
    audio_tx: Sender<AudioCmd>,

    settings: AppSettings,
    profiles: Vec<CustomEqProfileWire>,
    selected_profile: Option<usize>,
    new_profile_name: String,

    history: Vec<BatteryHistoryEntry>,
    history_filter_hours: i32,

    headset: HeadsetState,
    audio: AudioDeviceSnapshot,
    hw_muted: bool,
    mic_level: f64,
    out_level: f64,
    output_smoothed: [f64; 28],
    mic_smoothed: [f64; 24],

    tab: Tab,
    tab_anim: f32,
    editing_bands: [i32; 10],
    eq_dirty: bool,

    footer: String,
    last_sync_text: String,
    visible: bool,
    allow_close: bool,
    tray_hint_shown: bool,
    applied_theme: String,

    update: Option<UpdateResult>,
    update_status: String,
    update_status_color: Color32,
    update_busy: bool,
    update_progress: i32,

    recording_action: Option<HotkeyAction>,
    recorded_mods: u32,

    endpoints_out: Vec<AudioEndpointItem>,
    endpoints_in: Vec<AudioEndpointItem>,
    output_dev_idx: usize,
    input_dev_idx: usize,
    threshold_idx: usize,
    poll_idx: usize,
    write_busy_until: Option<Instant>,
}

fn fetch_endpoints(tx: &Sender<AudioCmd>, is_capture: bool) -> Vec<AudioEndpointItem> {
    let (rtx, rrx) = channel();
    if tx
        .send(AudioCmd::ListEndpoints {
            is_capture,
            reply: rtx,
        })
        .is_ok()
    {
        rrx.recv_timeout(Duration::from_millis(1500)).unwrap_or_default()
    } else {
        Vec::new()
    }
}

fn fetch_audio_snapshot(tx: &Sender<AudioCmd>) -> AudioDeviceSnapshot {
    let (rtx, rrx) = channel();
    if tx.send(AudioCmd::SyncReply { reply: rtx }).is_ok() {
        rrx.recv_timeout(Duration::from_millis(1500))
            .unwrap_or_default()
    } else {
        AudioDeviceSnapshot::default()
    }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, ch: UiChannels) -> Self {
        let UiChannels {
            start_minimized,
            events,
            event_tx,
            headset_tx,
            audio_tx,
        } = ch;
        let mut settings = storage::load_settings();
        settings.start_with_windows = startup::is_auto_start_enabled();
        let profiles = storage::load_eq_profiles();
        let history = storage::load_battery_history();

        let _ = audio_tx.send(AudioCmd::SetPreferred {
            out_id: settings.preferred_output_device_id.clone(),
            in_id: settings.preferred_input_device_id.clone(),
        });
        let endpoints_out = fetch_endpoints(&audio_tx, false);
        let endpoints_in = fetch_endpoints(&audio_tx, true);
        let audio = fetch_audio_snapshot(&audio_tx);

        // Forward worker events into the UI loop and wake egui even when the window is hidden.
        let (fwd_tx, fwd_rx) = channel();
        {
            let ctx = cc.egui_ctx.clone();
            std::thread::Builder::new()
                .name("ui-event-wake".into())
                .spawn(move || {
                    while let Ok(ev) = events.recv() {
                        if fwd_tx.send(ev).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                })
                .ok();
        }

        let thresholds = [10i32, 15, 20, 25, 30];
        let threshold_idx = thresholds
            .iter()
            .position(|&t| t == settings.low_battery_threshold)
            .unwrap_or(2);
        let intervals = [15u32, 30, 60, 120];
        let poll_idx = intervals
            .iter()
            .position(|&s| s == settings.poll_interval_seconds)
            .unwrap_or(1);
        let output_dev_idx = endpoints_out
            .iter()
            .position(|x| x.id.eq_ignore_ascii_case(&settings.preferred_output_device_id))
            .map(|i| i + 1)
            .unwrap_or(0);
        let input_dev_idx = endpoints_in
            .iter()
            .position(|x| x.id.eq_ignore_ascii_case(&settings.preferred_input_device_id))
            .map(|i| i + 1)
            .unwrap_or(0);

        let theme = Palette::for_name(&settings.theme_name);
        apply_style(&cc.egui_ctx, &theme);

        let tx = event_tx.clone();
        std::thread::spawn(move || {
            let res = updater::check_for_updates();
            let _ = tx.send(AppEvent::UpdateCheck(res));
        });

        let applied_theme = settings.theme_name.clone();

        Self {
            events: fwd_rx,
            event_tx,
            headset_tx,
            audio_tx,
            settings,
            profiles,
            selected_profile: None,
            new_profile_name: String::new(),
            history,
            history_filter_hours: 24,
            headset: HeadsetState::default(),
            audio,
            hw_muted: false,
            mic_level: 0.0,
            out_level: 0.0,
            output_smoothed: [0.0; 28],
            mic_smoothed: [0.0; 24],
            tab: Tab::Overview,
            tab_anim: 1.0,
            editing_bands: [5; 10],
            eq_dirty: false,
            footer: "Hazır.".into(),
            last_sync_text: format!("Son kontrol: {}", Local::now().format("%H:%M:%S")),
            visible: !start_minimized,
            allow_close: false,
            tray_hint_shown: false,
            applied_theme,
            update: None,
            update_status: format!("Uygulama Sürümü: v{} (GitHub kontrol ediliyor...)", updater::CURRENT_VERSION),
            update_status_color: theme.text_secondary,
            update_busy: false,
            update_progress: 0,
            recording_action: None,
            recorded_mods: 0,
            endpoints_out,
            endpoints_in,
            output_dev_idx,
            input_dev_idx,
            threshold_idx,
            poll_idx,
            write_busy_until: None,
        }
    }

    fn pal(&self) -> Palette {
        Palette::for_name(&self.settings.theme_name)
    }

    fn switch_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.cancel_hotkey_recording();
            self.tab = tab;
            self.tab_anim = 0.0;
        }
    }

    fn online(&self) -> bool {
        self.headset.connection_status.is_online()
    }

    fn status_texts(&self) -> (String, Color32, String) {
        let pal = self.pal();
        match self.headset.connection_status {
            ConnectionStatus::Connected => ("2.4 GHz Bağlı".into(), pal.accent, "Bağlı (2.4 GHz)".into()),
            ConnectionStatus::Charging => ("Şarj Oluyor".into(), pal.cyan, "Şarj Oluyor".into()),
            ConnectionStatus::Sleeping => ("Uyku Modunda".into(), pal.amber, "Uyku Modunda".into()),
            ConnectionStatus::DisconnectedOrOff => ("Kapalı / Bağlı Değil".into(), pal.danger, "Kapalı / Menzil Dışı".into()),
            ConnectionStatus::UnsupportedDongle => ("Desteklenmeyen Alıcı".into(), pal.amber, "Desteklenmeyen Model".into()),
            ConnectionStatus::DongleNotFound => ("USB Alıcı Yok".into(), rgb(0x94A3B8), "USB Alıcı Yok".into()),
        }
    }

    fn battery_color(&self, pal: &Palette) -> Color32 {
        let has = self.online() && self.headset.battery_percent.is_some();
        let pct = self.headset.battery_percent.unwrap_or(0);
        if self.headset.is_charging {
            pal.cyan
        } else if !has {
            rgb(0x94A3B8)
        } else if pct <= self.settings.low_battery_threshold {
            pal.danger
        } else if pct <= 35 {
            pal.amber
        } else {
            pal.accent
        }
    }

    fn sync_context(&self) {
        let online = self.online();
        let _ = self.audio_tx.send(AudioCmd::UpdateContext {
            enabled: self.settings.monitor_physical_mic_mute,
            headset_online: online && self.audio.input_available,
            software_muted: self.audio.input_muted,
            input_volume: self.audio.input_volume_percent,
            input_device_id: self.audio.input_device_id.clone(),
            output_device_id: self.audio.output_device_id.clone(),
        });
    }

    fn push_tray(&self) {
        let status_label = match self.headset.connection_status {
            ConnectionStatus::Connected => format!("%{} • Bağlı (2.4 GHz)", self.headset.battery_percent.unwrap_or(0)),
            ConnectionStatus::Charging => format!("%{} • Şarj Oluyor", self.headset.battery_percent.unwrap_or(0)),
            ConnectionStatus::Sleeping => "Uyku Modunda".into(),
            ConnectionStatus::DisconnectedOrOff => "Kapalı / Bağlı Değil".into(),
            ConnectionStatus::UnsupportedDongle => "Desteklenmeyen Alıcı".into(),
            ConnectionStatus::DongleNotFound => "USB Alıcı Takılı Değil".into(),
        };
        let mut tooltip = format!("Razer Barracuda X (2022)\n{}", status_label);
        if self.audio.output_available {
            tooltip.push_str(&format!(
                "\nSes: {}",
                if self.audio.output_muted {
                    "Sessiz".to_string()
                } else {
                    format!("%{}", self.audio.output_volume_percent)
                }
            ));
        }
        tray::update_model(TrayModel {
            battery_percent: if self.online() { self.headset.battery_percent } else { None },
            is_charging: self.headset.is_charging,
            status: self.headset.connection_status,
            low_threshold: self.settings.low_battery_threshold,
            ceren: self.settings.theme_name.eq_ignore_ascii_case("Ceren"),
            audio_out_muted: self.audio.output_muted,
            eq_preset: self.headset.eq_preset,
            online: self.online(),
            mic_hw_muted: self.hw_muted,
            mic_muted: self.audio.input_muted,
            low_notify_enabled: self.settings.low_battery_notifications_enabled,
            full_notify_enabled: self.settings.full_charge_notification_enabled,
            status_label,
            tooltip,
        });
    }

    fn save_settings(&self) {
        storage::save_settings(&self.settings);
    }

    fn refresh_endpoints(&mut self) {
        self.endpoints_out = fetch_endpoints(&self.audio_tx, false);
        self.endpoints_in = fetch_endpoints(&self.audio_tx, true);
        self.output_dev_idx = self
            .endpoints_out
            .iter()
            .position(|x| x.id.eq_ignore_ascii_case(&self.settings.preferred_output_device_id))
            .map(|i| i + 1)
            .unwrap_or(0);
        self.input_dev_idx = self
            .endpoints_in
            .iter()
            .position(|x| x.id.eq_ignore_ascii_case(&self.settings.preferred_input_device_id))
            .map(|i| i + 1)
            .unwrap_or(0);
    }

    fn toggle_mic(&mut self) {
        let _ = self.audio_tx.send(AudioCmd::ToggleInputMute);
        // Feedback is derived from the next audio snapshot / hardware state.
        let next_muted = !self.audio.input_muted;
        if next_muted {
            self.footer = "Mikrofon sessize alındı.".into();
        } else if self.hw_muted {
            self.footer =
                "Yazılım mikrofonu açıldı (Not: kulaklık arkasındaki fiziksel mute tuşu hâlâ kapalı).".into();
        } else {
            self.footer = "Mikrofon açıldı.".into();
        }
    }

    fn handle_hotkey(&mut self, action: HotkeyAction) {
        match action {
            HotkeyAction::VolumeUp => {
                let _ = self.audio_tx.send(AudioCmd::StepOutputVolume(5));
                self.footer = format!(
                    "Ses artırıldı: %{}",
                    (self.audio.output_volume_percent + 5).min(100)
                );
            }
            HotkeyAction::VolumeDown => {
                let _ = self.audio_tx.send(AudioCmd::StepOutputVolume(-5));
                self.footer = format!(
                    "Ses azaltıldı: %{}",
                    (self.audio.output_volume_percent - 5).max(0)
                );
            }
            HotkeyAction::OutputMute => {
                let _ = self.audio_tx.send(AudioCmd::ToggleOutputMute);
                self.footer = if self.audio.output_muted {
                    "Çıkış sesi açıldı.".into()
                } else {
                    "Çıkış sesi kapatıldı (Sessiz).".into()
                };
            }
            HotkeyAction::MicMute => self.toggle_mic(),
        }
    }

    fn apply_eq_preset(&mut self, preset: u8) {
        let _ = self.headset_tx.send(HeadsetCmd::ApplyEqPreset(preset));
        self.write_busy_until = Some(Instant::now() + Duration::from_millis(1500));
        self.footer = "EQ profili kulaklığa gönderiliyor...".into();
    }

    fn apply_standby(&mut self, minutes: i32) {
        let _ = self.headset_tx.send(HeadsetCmd::ApplyStandby(minutes));
        self.write_busy_until = Some(Instant::now() + Duration::from_millis(1500));
        self.footer = "Otomatik kapanma süresi kulaklığa gönderiliyor...".into();
    }

    fn apply_dnd(&mut self, enabled: bool) {
        let _ = self.headset_tx.send(HeadsetCmd::ApplyDnd(enabled));
        self.write_busy_until = Some(Instant::now() + Duration::from_millis(1500));
        self.footer = "Rahatsız Etme ayarı kulaklığa gönderiliyor...".into();
    }

    fn apply_custom_eq(&mut self) {
        let _ = self
            .headset_tx
            .send(HeadsetCmd::ApplyCustomEq(self.editing_bands, true));
        self.write_busy_until = Some(Instant::now() + Duration::from_millis(1800));
        self.footer = "10-bant özel EQ kulaklığa yazılıyor...".into();
    }

    fn refresh_all(&mut self) {
        self.eq_dirty = false;
        let _ = self.audio_tx.send(AudioCmd::Rebind);
        self.refresh_endpoints();
        let _ = self.headset_tx.send(HeadsetCmd::Refresh { full: true });
        self.check_updates(true);
        self.footer = "Kulaklık, ses cihazları ve GitHub güncellemeleri yenileniyor...".into();
        self.last_sync_text = format!("Son kontrol: {}", Local::now().format("%H:%M:%S"));
    }

    fn check_updates(&mut self, silent: bool) {
        let tx = self.event_tx.clone();
        self.update_status = format!(
            "Uygulama Sürümü: v{} (GitHub kontrol ediliyor...)",
            updater::CURRENT_VERSION
        );
        if !silent {
            self.footer = "GitHub (omerffae/razerbracudax2022driver) üzerinde yeni sürüm aranıyor...".into();
        }
        std::thread::spawn(move || {
            let res = updater::check_for_updates();
            let _ = tx.send(AppEvent::UpdateCheck(res));
        });
    }

    fn start_update(&mut self) {
        if self.update_busy {
            return;
        }
        let Some(update) = self.update.clone() else { return };
        self.update_busy = true;
        self.update_progress = 0;
        let tx = self.event_tx.clone();
        let upd = update.clone();
        std::thread::spawn(move || {
            let tx_prog = tx.clone();
            let mut progress = move |p: i32, s: String| {
                let _ = tx_prog.send(AppEvent::UpdateProgress(p, s));
            };
            match updater::download_and_stage_update(&upd, &mut progress) {
                Ok(msg) => {
                    let _ = tx.send(AppEvent::UpdateDone(Ok(msg)));
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::UpdateDone(Err(e)));
                }
            }
        });
    }

    fn restore_from_tray(&mut self, ctx: &egui::Context) {
        self.visible = true;
        restore_window();
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.visible = false;
        park_window();
        ctx.request_repaint();
        if !self.tray_hint_shown {
            self.tray_hint_shown = true;
            tray::notify(
                "Razer Barracuda X Driver",
                "Uygulama sağ alt sistem tepsisinde çalışmaya devam ediyor.",
                1,
            );
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context, name: &str) {
        self.settings.theme_name = if name.eq_ignore_ascii_case("Ceren") {
            "Ceren".into()
        } else {
            "RazerDark".into()
        };
        self.save_settings();
        self.push_tray();
        self.footer = if self.settings.theme_name == "Ceren" {
            "Ceren Teması (Pembe & Beyaz) etkinleştirildi.".into()
        } else {
            "Razer Koyu Tema etkinleştirildi.".into()
        };
        let pal = self.pal();
        apply_style(ctx, &pal);
        self.update_status_color = if self.update_status.starts_with("Yeni sürüm") {
            pal.amber
        } else if self.update_status.contains("Güncel") {
            pal.accent
        } else {
            pal.text_muted
        };
    }

    // ------------------------- event pump -------------------------

    fn pump_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                AppEvent::Headset(state) => {
                    let prev_status = self.headset.connection_status;
                    if let Some(msg) = &state.status_message {
                        if prev_status != state.connection_status || self.headset.status_message != state.status_message {
                            self.footer = msg.clone();
                        }
                    }
                    let online = state.connection_status.is_online();
                    if online && !self.eq_dirty && state.custom_eq_bands != self.editing_bands {
                        self.editing_bands = state.custom_eq_bands;
                    }
                    if let Some(t) = state.last_seen_utc {
                        self.last_sync_text =
                            format!("Son senkronizasyon: {}", t.with_timezone(&Local).format("%H:%M:%S"));
                    } else {
                        self.last_sync_text = format!("Son kontrol: {}", Local::now().format("%H:%M:%S"));
                    }
                    if prev_status != state.connection_status {
                        let _ = self.audio_tx.send(AudioCmd::Rebind);
                        self.refresh_endpoints();
                    }
                    self.headset = state;
                    self.sync_context();
                    self.push_tray();
                }
                AppEvent::BatteryEvent {
                    percent,
                    is_charging,
                    event_type,
                    millivolts,
                } => {
                    storage::append_battery_event(
                        &mut self.history,
                        percent,
                        is_charging,
                        &event_type,
                        millivolts,
                        self.settings.auto_append_csv_log,
                    );
                }
                AppEvent::Audio(snap) => {
                    let hw = self.hw_muted;
                    let mic = self.mic_level;
                    let out = self.out_level;
                    self.audio = snap;
                    self.audio.hardware_mic_muted = hw;
                    self.audio.live_mic_level = mic;
                    self.audio.live_output_level = out;
                    self.sync_context();
                    self.push_tray();
                }
                AppEvent::Levels { hw_muted, mic, out } => {
                    let prev_hw = self.hw_muted;
                    self.hw_muted = hw_muted;
                    self.mic_level = mic;
                    self.out_level = out;
                    self.audio.hardware_mic_muted = hw_muted;
                    self.audio.live_mic_level = mic;
                    self.audio.live_output_level = out;
                    if prev_hw != hw_muted {
                        self.push_tray();
                        self.footer = if hw_muted {
                            "Kulaklık arkasındaki fiziksel mute tuşundan mikrofon kapatıldı.".into()
                        } else {
                            "Kulaklık arkasındaki fiziksel mute tuşundan mikrofon açıldı.".into()
                        };
                    }
                }
                AppEvent::Hotkey(action) => self.handle_hotkey(action),
                AppEvent::RecordingMods(mods) => {
                    self.recorded_mods = mods;
                }
                AppEvent::RecordingDone { modifiers, vk, display } => {
                    self.complete_hotkey_recording(modifiers, vk, display);
                }
                AppEvent::RecordingCancelled => {
                    self.cancel_hotkey_recording();
                }
                AppEvent::TrayShow => self.restore_from_tray(ctx),
                AppEvent::TrayRefresh => self.refresh_all(),
                AppEvent::TrayExit => {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                AppEvent::TrayToggleOutputMute => {
                    let _ = self.audio_tx.send(AudioCmd::ToggleOutputMute);
                }
                AppEvent::TrayToggleMicMute => self.toggle_mic(),
                AppEvent::TrayEqPreset(preset) => {
                    if self.online() {
                        self.apply_eq_preset(preset);
                    }
                }
                AppEvent::UpdateCheck(res) => {
                    let pal = self.pal();
                    if res.available {
                        self.update_status = format!(
                            "Yeni sürüm mevcut: v{} (Mevcut: v{})",
                            res.latest, res.current
                        );
                        self.update_status_color = pal.amber;
                        self.update = Some(res);
                    } else if let Some(err) = &res.error {
                        self.update_status =
                            format!("Uygulama Sürümü: v{} (Çevrimdışı / kontrol edilemedi)", res.current);
                        self.update_status_color = pal.text_muted;
                        let _ = err;
                        self.update = None;
                    } else {
                        self.update_status =
                            format!("Uygulama Sürümü: v{} • Güncel (GitHub)", res.current);
                        self.update_status_color = pal.accent;
                        self.update = None;
                    }
                }
                AppEvent::UpdateProgress(p, msg) => {
                    self.update_progress = p;
                    self.footer = msg;
                }
                AppEvent::UpdateDone(res) => match res {
                    Ok(msg) => {
                        self.footer = msg;
                        self.allow_close = true;
                        tray::shutdown();
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    Err(e) => {
                        self.update_busy = false;
                        self.footer = e;
                    }
                },
                AppEvent::Footer(msg) => self.footer = msg,
            }
        }
    }

    fn animate_visualizers(&mut self) {
        let out_level = if self.audio.output_muted { 0.0 } else { self.out_level };
        let mic_muted = self.audio.effective_mic_muted();
        let mic_level = if mic_muted { 0.0 } else { self.mic_level };
        let t = Instant::now().elapsed().as_secs_f64();
        smooth_bars(&mut self.output_smoothed, out_level, t);
        smooth_bars(&mut self.mic_smoothed, mic_level, t);
    }

    // ------------------------- hotkeys -------------------------

    fn start_recording(&mut self, action: HotkeyAction) {
        if self.recording_action == Some(action) {
            self.cancel_hotkey_recording();
            return;
        }
        self.recording_action = Some(action);
        self.recorded_mods = 0;
        hotkeys::begin_recording();
        self.footer =
            "Tuş kaydı aktif: Kombinasyonunuzu girin (ör. Ctrl + Alt + M). İptal için Esc.".into();
    }

    fn cancel_hotkey_recording(&mut self) {
        if self.recording_action.is_none() {
            return;
        }
        self.recording_action = None;
        self.recorded_mods = 0;
        hotkeys::cancel_recording();
        self.footer = "Tuş atama iptal edildi.".into();
    }

    fn save_and_register_hotkeys(&mut self, msg: &str) {
        self.save_settings();
        hotkeys::update_bindings(self.settings.global_hotkeys_enabled, self.settings.hotkeys.clone());
        self.footer = msg.into();
    }

    fn clear_hotkey(&mut self, action: HotkeyAction) {
        if self.recording_action == Some(action) {
            self.cancel_hotkey_recording();
        }
        hotkeys::clear_binding(&mut self.settings.hotkeys, action);
        self.save_and_register_hotkeys("Kısayol temizlendi.");
    }

    fn reset_hotkeys(&mut self) {
        self.cancel_hotkey_recording();
        self.settings.hotkeys = HotkeyBindingsConfig::default();
        self.save_and_register_hotkeys("Tüm kısayol tuşları varsayılanlara sıfırlandı.");
    }

    fn complete_hotkey_recording(&mut self, modifiers: u32, vk: u32, display: String) {
        let Some(target) = self.recording_action else { return };
        let new_binding = HotkeyBinding {
            modifiers,
            virtual_key: vk,
            display_text: display.clone(),
        };
        for other in HotkeyAction::ALL {
            if other == target {
                continue;
            }
            let existing = get_binding(&self.settings.hotkeys, other);
            if existing.is_assigned()
                && existing.modifiers == new_binding.modifiers
                && existing.virtual_key == new_binding.virtual_key
            {
                hotkeys::clear_binding(&mut self.settings.hotkeys, other);
            }
        }
        set_binding(&mut self.settings.hotkeys, target, new_binding);
        self.recording_action = None;
        self.recorded_mods = 0;
        self.save_and_register_hotkeys(&format!("Yeni kısayol atandı: {}", display));
    }

    fn select_profile(&mut self, idx: usize) {
        if let Some(p) = self.profiles.get(idx) {
            if p.bands.len() == 10 {
                for i in 0..10 {
                    self.editing_bands[i] = p.bands[i].clamp(0, 10);
                }
                self.eq_dirty = true;
                self.new_profile_name = p.name.clone();
                self.footer = format!(
                    "'{}' yüklendi — kulaklığa göndermek için 'Kulaklığa Uygula'ya tıklayın.",
                    p.name
                );
            }
        }
        self.selected_profile = Some(idx);
    }

    fn save_profile(&mut self) {
        let name = self.new_profile_name.trim().to_string();
        if name.is_empty() {
            self.footer = "Lütfen özel EQ profili için bir ad yazın.".into();
            return;
        }
        if let Some(existing) = self
            .profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&name))
        {
            existing.bands = self.editing_bands;
            existing.updated_at = Some(Local::now());
        } else {
            self.profiles.push(CustomEqProfileWire {
                name: name.clone(),
                bands: self.editing_bands,
                is_built_in: false,
                updated_at: Some(Local::now()),
            });
        }
        storage::save_eq_profiles(&self.profiles);
        self.selected_profile = self
            .profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&name));
        self.footer = format!("Özel EQ profili kaydedildi: {}", name);
    }

    fn delete_profile(&mut self) {
        let Some(idx) = self.selected_profile else {
            self.footer = "Silmek için önce listeden kayıtlı bir profil seçin.".into();
            return;
        };
        let Some(p) = self.profiles.get(idx).cloned() else { return };
        if p.is_built_in {
            self.footer =
                "Yerleşik örnek profiller silinemez; yeni bir adla kendi profilinizi kaydedebilirsiniz.".into();
            return;
        }
        self.profiles.remove(idx);
        storage::save_eq_profiles(&self.profiles);
        self.selected_profile = None;
        self.new_profile_name.clear();
        self.footer = format!("'{}' profili silindi.", p.name);
    }

    fn export_csv(&mut self) {
        let default_name = format!(
            "barracuda_x_pil_gecmisi_{}.csv",
            Local::now().format("%Y%m%d_%H%M")
        );
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Pil Geçmişini CSV Olarak Kaydet")
            .add_filter("CSV Dosyası (*.csv)", &["csv"])
            .set_file_name(&default_name)
            .save_file()
        {
            match storage::export_history_to_csv(&path.to_string_lossy(), &self.history) {
                Ok(()) => {
                    self.footer = format!("Pil geçmişi CSV olarak dışa aktarıldı: {}", path.display());
                }
                Err(e) => {
                    self.footer = format!("CSV dışa aktarma hatası: {}", e);
                }
            }
        }
    }

    fn clear_history(&mut self) {
        storage::clear_history();
        self.history.clear();
        self.footer = "Pil geçmişi temizlendi.".into();
    }

    // ------------------------- title bar -------------------------

    fn titlebar(&mut self, ui: &mut egui::Ui, pal: Palette) {
        let ctx = ui.ctx().clone();
        let full = ui.available_rect_before_wrap();
        let drag = ui.interact(full, ui.id().with("title_drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_max));
        }

        ui.horizontal_centered(|ui| {
            // Logo badge
            let (badge_rect, _) = ui.allocate_exact_size(Vec2::new(36.0, 36.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(badge_rect, Rounding::same(11.0_f32), pal.accent);
            p.text(
                badge_rect.center(),
                Align2::CENTER_CENTER,
                if pal.ceren { "CP" } else { "RX" },
                FontId::proportional(13.0),
                pal.primary_btn_text,
            );
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Razer Barracuda X")
                        .size(15.5)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.label(
                    RichText::new("2022 • 2.4 GHz Kontrol Merkezi")
                        .size(10.5)
                        .color(pal.text_muted),
                );
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Window controls (custom drawn)
                if win_btn(ui, WinBtn::Close, pal).clicked() {
                    if self.settings.minimize_to_tray_on_close {
                        self.hide_to_tray(&ctx);
                    } else {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                if win_btn(ui, WinBtn::Maximize, pal).clicked() {
                    let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_max));
                }
                if win_btn(ui, WinBtn::Minimize, pal).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                ui.add_space(6.0);

                if self.update.is_some() {
                    let label = if self.update_busy {
                        format!("Güncelleniyor %{}", self.update_progress)
                    } else {
                        format!(
                            "Yeni Sürüme Güncelle (v{})",
                            self.update.as_ref().map(|u| u.latest.clone()).unwrap_or_default()
                        )
                    };
                    if anim_button_sized(ui, &pal, &label, BtnStyle::Primary, !self.update_busy, 12.0, 32.0, 16.0).clicked()
                        && !self.update_busy
                    {
                        self.start_update();
                    }
                    ui.add_space(2.0);
                }

                // Theme quick toggle
                let theme_label = if pal.ceren { "Razer Koyu" } else { "Ceren Teması" };
                if anim_button_sized(ui, &pal, theme_label, BtnStyle::Secondary, true, 12.0, 32.0, 14.0).clicked() {
                    let next = if pal.ceren { "RazerDark" } else { "Ceren" };
                    self.apply_theme(&ctx, next);
                }
                ui.add_space(2.0);

                if anim_button_sized(ui, &pal, "Yenile", BtnStyle::Secondary, true, 12.0, 32.0, 14.0).clicked() {
                    self.refresh_all();
                }
                ui.add_space(8.0);

                // Connection pill
                let (pill_text, pill_color, _) = self.status_texts();
                let galley = ui.painter().layout_no_wrap(
                    pill_text.clone(),
                    FontId::proportional(12.0),
                    pal.text_primary,
                );
                let pill_size = Vec2::new(galley.size().x + 48.0, 32.0);
                let (rect, _) = ui.allocate_exact_size(pill_size, Sense::hover());
                let p = ui.painter();
                p.rect_filled(rect, Rounding::same(16.0_f32), fade(pill_color, 0.12));
                let dot_pos = Pos2::new(rect.left() + 16.0, rect.center().y);
                if self.online() {
                    p.circle_filled(dot_pos, 7.5, fade(pill_color, 0.18));
                }
                p.circle_filled(dot_pos, 4.0, pill_color);
                p.text(
                    Pos2::new(rect.left() + 28.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    pill_text,
                    FontId::proportional(12.0),
                    if self.online() { pal.text_primary } else { pal.text_secondary },
                );
            });
        });
    }

    // ------------------------- sidebar -------------------------

    fn sidebar(&mut self, ui: &mut egui::Ui, pal: Palette) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(RichText::new("MENÜ").size(10.0).color(pal.text_muted));
        });
        ui.add_space(6.0);

        let tabs = [
            (Tab::Overview, "Genel Bakış", NavIcon::Home),
            (Tab::Equalizer, "Ekolayzer", NavIcon::Bars),
            (Tab::History, "Pil Geçmişi", NavIcon::Clock),
            (Tab::Settings, "Ayarlar", NavIcon::Gear),
        ];
        for (tab, label, icon) in tabs {
            if nav_item(ui, &pal, self.tab == tab, label, icon).clicked() {
                self.switch_tab(tab);
            }
            ui.add_space(4.0);
        }

        // Mini battery card: bottom-aligned, laid out top-down so that it never clips.
        let avail = ui.available_height();
        if avail > 124.0 {
            ui.add_space(avail - 118.0);
        }
        let card_w = (ui.available_width() - 4.0).max(120.0);
        egui::Frame::none()
            .fill(pal.bg_card)
            .rounding(Rounding::same(18.0_f32))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.set_width(card_w - 32.0);
                let online = self.online();
                let has = online && self.headset.battery_percent.is_some();
                let pct = self.headset.battery_percent.unwrap_or(0);
                let mini_status = if !online {
                    "Kapalı"
                } else if self.headset.is_charging {
                    "Şarj oluyor"
                } else {
                    "Bağlı"
                };
                ui.label(
                    RichText::new("KULAKLIK")
                        .size(9.5)
                        .color(pal.text_muted),
                );
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let color = self.battery_color(&pal);
                    ui.label(
                        RichText::new(if has { format!("%{}", pct) } else { "--%".into() })
                            .size(24.0)
                            .strong()
                            .color(color),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(mini_status)
                                .size(10.5)
                                .color(pal.text_secondary),
                        );
                    });
                });
                ui.add_space(4.0);
                // Battery bar
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 7.0), Sense::hover());
                let shown_pct = ui.ctx().animate_value_with_time(
                    ui.id().with("sidebar_batt"),
                    if has { pct.clamp(0, 100) as f32 } else { 0.0 },
                    0.45,
                );
                let p = ui.painter();
                p.rect_filled(rect, Rounding::same(4.0_f32), pal.bg_track);
                if has {
                    let w = (rect.width() * shown_pct / 100.0).max(6.0);
                    let fill = Rect::from_min_size(rect.min, Vec2::new(w, rect.height()));
                    p.rect_filled(fill, Rounding::same(4.0_f32), self.battery_color(&pal));
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("Firmware: {}", self.headset.firmware_version))
                        .size(10.5)
                        .color(pal.text_muted),
                );
            });
    }

    // ------------------------- footer -------------------------

    fn footer(&mut self, ui: &mut egui::Ui, pal: Palette) {
        ui.horizontal_centered(|ui| {
            ui.add_space(4.0);
            let dot_color = if self.online() { pal.accent } else { pal.text_muted };
            let p = ui.painter();
            let dot_pos = ui.cursor().min + Vec2::new(6.0, 0.0);
            p.circle_filled(dot_pos, 3.5, dot_color);
            ui.add_space(16.0);
            ui.label(RichText::new(&self.footer).size(11.5).color(pal.text_secondary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(&self.last_sync_text)
                        .size(11.0)
                        .color(pal.text_muted),
                );
            });
        });
    }

    // ------------------------- overview view -------------------------

    fn view_overview(&mut self, ui: &mut egui::Ui, pal: Palette) {
        let online = self.online();
        let busy = self
            .write_busy_until
            .map(|t| Instant::now() < t)
            .unwrap_or(false);
        let controls_enabled = online && !busy;

        ui.columns(2, |cols| {
            // Battery hero card
            card(&mut cols[0], &pal, "PİL DURUMU", |ui| {
                let has_bat = online && self.headset.battery_percent.is_some();
                let pct = self.headset.battery_percent.unwrap_or(0);
                let color = self.battery_color(&pal);
                let w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.add_space(((w - 206.0) / 2.0).max(0.0));
                    battery_ring(ui, &pal, pct, has_bat, self.headset.is_charging, color, 206.0);
                });
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    let sub = if has_bat {
                        if self.headset.is_charging {
                            "USB-C Şarj Aktif".to_string()
                        } else if pct <= self.settings.low_battery_threshold {
                            "Düşük Pil!".to_string()
                        } else {
                            "Pil Sağlıklı".to_string()
                        }
                    } else {
                        self.status_texts().2
                    };
                    let sub_color = if has_bat && !self.headset.is_charging && pct <= self.settings.low_battery_threshold {
                        pal.danger
                    } else {
                        pal.text_secondary
                    };
                    ui.label(RichText::new(sub).size(13.5).color(sub_color));
                    ui.add_space(2.0);
                    let volt = if has_bat {
                        match self.headset.millivolts {
                            Some(mv) => format!("{} mV  •  {:.2} V", mv, mv as f64 / 1000.0),
                            None => String::new(),
                        }
                    } else {
                        String::new()
                    };
                    ui.label(RichText::new(volt).size(11.5).color(pal.text_muted));
                });
            });

            // Status & device card
            card(&mut cols[1], &pal, "BAĞLANTI & DONANIM", |ui| {
                let (_, accent, friendly) = self.status_texts();
                ui.label(
                    RichText::new(friendly)
                        .size(24.0)
                        .strong()
                        .color(accent),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(&self.headset.dongle_description)
                        .size(12.0)
                        .color(pal.text_secondary),
                );
                ui.add_space(12.0);
                let est_text = {
                    let pct = self.headset.battery_percent;
                    let has_bat = online && pct.is_some();
                    let (est, _, _) = storage::compute_battery_stats(
                        &self.history,
                        if has_bat { pct } else { None },
                        self.headset.is_charging,
                    );
                    if self.headset.is_charging {
                        "Şarj oluyor".to_string()
                    } else if let Some(h) = est {
                        format!("~{:.1} saat", h)
                    } else {
                        "--".to_string()
                    }
                };
                info_row(ui, &pal, "Firmware Sürümü", &self.headset.firmware_version);
                info_row(ui, &pal, "Tahmini Kalan Süre", &est_text);
                info_row(
                    ui,
                    &pal,
                    "Pil Gerilimi",
                    &self
                        .headset
                        .millivolts
                        .map(|mv| format!("{} mV", mv))
                        .unwrap_or_else(|| "--".into()),
                );
                info_row(ui, &pal, "Bağlantı Durumu", if online { "Aktif" } else { "Bekleniyor" });
            });
        });

        ui.add_space(12.0);

        ui.columns(2, |cols| {
            // Output audio card
            card(&mut cols[0], &pal, "ÇIKIŞ SESİ", |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.audio.output_device_name)
                            .size(13.0)
                            .color(pal.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (badge_text, badge_color) = if self.audio.is_barracuda_output {
                            ("Barracuda X Aktif", pal.accent)
                        } else {
                            ("Varsayılan Çıkış", pal.amber)
                        };
                        badge(ui, badge_text, badge_color);
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if small_btn(ui, &pal, "−", self.audio.output_available).clicked() {
                        let _ = self.audio_tx.send(AudioCmd::StepOutputVolume(-5));
                    }
                    let enabled = self.audio.output_available;
                    let current = self.audio.output_volume_percent;
                    if let Some(new_val) = h_slider(ui, &pal, current, enabled) {
                        let _ = self.audio_tx.send(AudioCmd::SetOutputVolume(new_val));
                    }
                    if small_btn(ui, &pal, "+", self.audio.output_available).clicked() {
                        let _ = self.audio_tx.send(AudioCmd::StepOutputVolume(5));
                    }
                    let pct_text = if self.audio.output_muted {
                        "SESSİZ".to_string()
                    } else {
                        format!("%{}", current)
                    };
                    ui.label(
                        RichText::new(pct_text)
                            .size(13.0)
                            .strong()
                            .color(if self.audio.output_muted { pal.danger } else { pal.accent }),
                    );
                });
                ui.add_space(8.0);
                visualizer(ui, &pal, &self.output_smoothed, self.audio.output_muted);
                ui.add_space(8.0);
                let mute_label = if self.audio.output_muted {
                    "Sesi Aç"
                } else {
                    "Sessize Al"
                };
                if secondary_btn(ui, &pal, mute_label, self.audio.output_available).clicked() {
                    let _ = self.audio_tx.send(AudioCmd::ToggleOutputMute);
                }
            });

            // Mic card
            card(&mut cols[1], &pal, "MİKROFON", |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.audio.input_device_name)
                            .size(13.0)
                            .color(pal.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (badge_text, badge_color) = if self.hw_muted {
                            ("Kulaklık Tuşu: Kapalı", pal.danger)
                        } else if self.audio.input_muted {
                            ("Yazılımsal Sessiz", pal.danger)
                        } else if self.audio.is_barracuda_input {
                            ("Barracuda X Aktif", pal.accent)
                        } else {
                            ("Varsayılan Giriş", pal.amber)
                        };
                        badge(ui, badge_text, badge_color);
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let enabled = self.audio.input_available;
                    let current = self.audio.input_volume_percent;
                    if let Some(new_val) = h_slider(ui, &pal, current, enabled) {
                        let _ = self.audio_tx.send(AudioCmd::SetInputVolume(new_val));
                    }
                    ui.label(
                        RichText::new(format!("%{}", current))
                            .size(13.0)
                            .strong()
                            .color(pal.accent),
                    );
                });
                ui.add_space(8.0);
                let mic_muted = self.audio.effective_mic_muted();
                visualizer(ui, &pal, &self.mic_smoothed, mic_muted);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let label = if self.hw_muted && !self.audio.input_muted {
                        "Kulaklıktan Kapalı"
                    } else if self.audio.input_muted {
                        "Mikrofon Kapalı"
                    } else {
                        "Mikrofon Açık"
                    };
                    if secondary_btn(ui, &pal, label, self.audio.input_available).clicked() {
                        self.toggle_mic();
                    }
                });
                ui.add_space(4.0);
                let status_line = if self.hw_muted {
                    "Kulaklık arkasındaki fiziksel mute tuşu: KAPALI"
                } else if self.audio.input_muted {
                    "Yazılım / kısayol ile sessize alındı"
                } else if self.settings.monitor_physical_mic_mute {
                    "Mikrofon açık • Pasif fiziksel mute izleme aktif"
                } else {
                    "Mikrofon açık"
                };
                let status_color = if mic_muted { pal.danger } else { pal.accent };
                ui.label(RichText::new(status_line).size(11.0).color(status_color));
            });
        });

        ui.add_space(12.0);

        ui.columns(2, |cols| {
            // EQ quick card
            card(&mut cols[0], &pal, "EKOLAYZER PROFİLİ", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (preset, name, _) in EQ_PRESETS {
                        let selected = self.headset.eq_preset == preset;
                        let enabled = controls_enabled;
                        if pill(ui, &pal, name, selected, enabled).clicked() && !selected && enabled {
                            self.apply_eq_preset(preset);
                        }
                    }
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Hazır profiller kulaklığın yerleşik DSP belleğine yazılır.")
                        .size(11.0)
                        .color(pal.text_muted),
                );
                ui.add_space(8.0);
                if secondary_btn(ui, &pal, "Ekolayzeri Aç", true).clicked() {
                    self.switch_tab(Tab::Equalizer);
                }
            });

            // Hardware settings card
            card(&mut cols[1], &pal, "DONANIM AYARLARI", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for &m in &protocol::VALID_STANDBY_MINUTES {
                        let label = if m == 0 {
                            "Kapalı".to_string()
                        } else {
                            format!("{} dk", m)
                        };
                        let selected = self.headset.standby_minutes == m;
                        if pill(ui, &pal, &label, selected, controls_enabled).clicked()
                            && !selected
                            && controls_enabled
                        {
                            self.apply_standby(m);
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if self.headset.standby_minutes == 0 {
                        "Aktif donanım ayarı: Kapalı (Otomatik kapanmaz)".to_string()
                    } else {
                        format!(
                            "Aktif donanım ayarı: {} dakika boşta kalınca kapanır",
                            self.headset.standby_minutes
                        )
                    })
                    .size(11.0)
                    .color(pal.text_muted),
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                let mut dnd = self.headset.do_not_disturb;
                if setting_row(
                    ui,
                    &pal,
                    "Rahatsız Etme (DND)",
                    "Bildirim ve uyarı seslerini kulaklıkta sustur",
                    &mut dnd,
                    controls_enabled,
                ) {
                    self.apply_dnd(dnd);
                }
            });
        });
    }

    // ------------------------- equalizer view -------------------------

    fn view_equalizer(&mut self, ui: &mut egui::Ui, pal: Palette) {
        let online = self.online();
        let busy = self
            .write_busy_until
            .map(|t| Instant::now() < t)
            .unwrap_or(false);
        let controls_enabled = online && !busy;

        card(ui, &pal, "10-BANT EKOLAYZER", |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Aktif profil: {}", preset_name(self.headset.eq_preset)))
                        .size(12.0)
                        .color(pal.text_secondary),
                );
                if self.eq_dirty {
                    badge(ui, "Kaydedilmemiş değişiklik", pal.amber);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_btn(ui, &pal, "Düzleştir", true).clicked() {
                        self.editing_bands = [5; 10];
                        self.eq_dirty = true;
                        self.footer = "EQ bantları düzleştirildi — kulaklığa göndermek için 'Kulaklığa Uygula'ya tıklayın.".into();
                    }
                    if accent_btn(ui, &pal, "Kulaklığa Uygula", controls_enabled).clicked()
                        && controls_enabled
                    {
                        self.apply_custom_eq();
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                for (preset, name, _) in EQ_PRESETS {
                    let selected = self.headset.eq_preset == preset;
                    if pill(ui, &pal, name, selected, controls_enabled).clicked()
                        && !selected
                        && controls_enabled
                    {
                        self.apply_eq_preset(preset);
                    }
                }
            });
            ui.add_space(10.0);
            eq_curve(ui, &pal, &self.editing_bands);
            ui.add_space(8.0);
            // 10 vertical sliders
            let avail = ui.available_width();
            let col_w = (avail / 10.0).max(44.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for i in 0..10 {
                    ui.allocate_ui_with_layout(
                        Vec2::new(col_w - 2.0, 252.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            let offset = self.editing_bands[i] - 5;
                            let val_text = if offset > 0 {
                                format!("+{}", offset)
                            } else {
                                offset.to_string()
                            };
                            ui.label(
                                RichText::new(val_text)
                                    .size(12.0)
                                    .strong()
                                    .color(if offset == 0 { pal.text_secondary } else { pal.accent }),
                            );
                            ui.add_space(4.0);
                            let mut val = self.editing_bands[i];
                            if v_slider(ui, &pal, &mut val) {
                                self.editing_bands[i] = val;
                                self.eq_dirty = true;
                            }
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(protocol::EQ_BAND_LABELS[i])
                                    .size(10.0)
                                    .color(pal.text_muted),
                            );
                        },
                    );
                }
            });
        });

        ui.add_space(12.0);

        card(ui, &pal, "ÖZEL EQ PROFİLLERİ", |ui| {
            ui.horizontal_wrapped(|ui| {
                let names: Vec<String> = self.profiles.iter().map(|p| p.name.clone()).collect();
                let mut sel = self.selected_profile;
                let selected_text = sel
                    .and_then(|i| names.get(i).cloned())
                    .unwrap_or_else(|| "Profil seçin...".into());
                egui::ComboBox::from_id_salt("custom_profiles")
                    .width(230.0)
                    .selected_text(RichText::new(selected_text).color(pal.text_primary))
                    .show_ui(ui, |ui| {
                        for (i, name) in names.iter().enumerate() {
                            if ui.selectable_label(sel == Some(i), name).clicked() {
                                sel = Some(i);
                            }
                        }
                    });
                if sel != self.selected_profile {
                    if let Some(i) = sel {
                        self.select_profile(i);
                    } else {
                        self.selected_profile = None;
                    }
                }
                ui.add_space(6.0);
                let edit = egui::TextEdit::singleline(&mut self.new_profile_name)
                    .hint_text("Profil adı")
                    .desired_width(180.0);
                ui.add(edit);
                if accent_btn(ui, &pal, "Kaydet", true).clicked() {
                    self.save_profile();
                }
                if secondary_btn(ui, &pal, "Sil", self.selected_profile.is_some()).clicked() {
                    self.delete_profile();
                }
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("Yerleşik örnek profilleri seçip 'Kulaklığa Uygula' ile dinleyebilir, yeni bir adla kendi profilinizi kaydedebilirsiniz.")
                    .size(11.0)
                    .color(pal.text_muted),
            );
        });
    }

    // ------------------------- history view -------------------------

    fn view_history(&mut self, ui: &mut egui::Ui, pal: Palette) {
        let online = self.online();
        let pct_opt = if online { self.headset.battery_percent } else { None };
        let (est, last_full, sessions) =
            storage::compute_battery_stats(&self.history, pct_opt, self.headset.is_charging);
        let est_text = if self.headset.is_charging {
            "Şarj oluyor".to_string()
        } else if let Some(h) = est {
            format!("~{:.1} saat", h)
        } else {
            "--".to_string()
        };

        ui.columns(4, |cols| {
            stat_card(
                &mut cols[0],
                &pal,
                "ANLIK PİL",
                &pct_opt.map(|p| format!("%{}", p)).unwrap_or_else(|| "--%".into()),
                self.battery_color(&pal),
            );
            stat_card(&mut cols[1], &pal, "TAHMİNİ SÜRE", &est_text, pal.accent);
            stat_card(&mut cols[2], &pal, "SON TAM ŞARJ", &last_full, pal.cyan);
            stat_card(
                &mut cols[3],
                &pal,
                "KAYIT / ŞARJ DÖNGÜSÜ",
                &format!("{} / {}", self.history.len(), sessions),
                pal.text_primary,
            );
        });

        ui.add_space(12.0);

        card(ui, &pal, "PİL GEÇMİŞİ GRAFİĞİ", |ui| {
            ui.horizontal_wrapped(|ui| {
                for (hours, label) in [(24, "24 Saat"), (168, "7 Gün"), (0, "Tümü")] {
                    let selected = self.history_filter_hours == hours;
                    if pill(ui, &pal, label, selected, true).clicked() {
                        self.history_filter_hours = hours;
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_btn(ui, &pal, "Temizle", !self.history.is_empty()).clicked()
                        && !self.history.is_empty()
                    {
                        self.clear_history();
                    }
                    if secondary_btn(ui, &pal, "CSV Dışa Aktar", !self.history.is_empty()).clicked()
                        && !self.history.is_empty()
                    {
                        self.export_csv();
                    }
                });
            });
            ui.add_space(8.0);
            history_chart(
                ui,
                &pal,
                &self.history,
                self.history_filter_hours,
                self.headset.is_charging,
            );
        });

        ui.add_space(12.0);

        card(ui, &pal, "SON KAYITLAR", |ui| {
            let mut ordered: Vec<&BatteryHistoryEntry> = self.history.iter().collect();
            ordered.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
            ordered.truncate(300);
            if ordered.is_empty() {
                ui.label(
                    RichText::new("Henüz pil kaydı yok. Kulaklık bağlandıkça veriler otomatik kaydedilir.")
                        .size(12.0)
                        .color(pal.text_muted),
                );
                return;
            }
            let widths = [0.28, 0.14, 0.20, 0.26, 0.12];
            ui.horizontal(|ui| {
                for (label, frac) in [
                    ("ZAMAN", widths[0]),
                    ("PİL", widths[1]),
                    ("DURUM", widths[2]),
                    ("OLAY", widths[3]),
                    ("mV", widths[4]),
                ] {
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width() * frac, 18.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(RichText::new(label).size(10.0).color(pal.text_muted));
                        },
                    );
                }
            });
            ui.add_space(4.0);
            ScrollArea::vertical()
                .id_salt("history_table")
                .max_height(240.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for e in ordered {
                        ui.horizontal(|ui| {
                            let total = ui.available_width();
                            let cols = [
                                e.formatted_time(),
                                format!("%{}", e.battery_percent),
                                if e.is_charging { "Şarj Oluyor".into() } else { "Pilde".into() },
                                e.event_type.clone(),
                                e.millivolts.map(|v| v.to_string()).unwrap_or_else(|| "--".into()),
                            ];
                            for (i, text) in cols.iter().enumerate() {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(total * widths[i], 22.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        let color = if i == 1 {
                                            if e.is_charging { pal.cyan } else { pal.text_primary }
                                        } else if i == 2 {
                                            pal.text_secondary
                                        } else {
                                            pal.text_primary
                                        };
                                        ui.label(RichText::new(text).size(11.5).color(color));
                                    },
                                );
                            }
                        });
                        ui.separator();
                    }
                });
        });
    }

    // ------------------------- settings view -------------------------

    fn view_settings(&mut self, ui: &mut egui::Ui, pal: Palette) {
        let ctx = ui.ctx().clone();
        ui.columns(2, |cols| {
            // Left column
            card(&mut cols[0], &pal, "GÖRÜNÜM", |ui| {
                ui.horizontal(|ui| {
                    let spacing = ui.spacing().item_spacing.x;
                    let w = ((ui.available_width() - spacing) / 2.0).max(80.0);
                    for (name, title, subtitle, colors) in [
                        (
                            "RazerDark",
                            "Razer Koyu",
                            "Obsidyen & neon yeşil",
                            (rgb(0x0A0D12), rgb(0x44D62C)),
                        ),
                        (
                            "Ceren",
                            "Ceren Teması",
                            "Süt beyazı & sakura pembe",
                            (rgb(0xFFF8FB), rgb(0xEC4899)),
                        ),
                    ] {
                        let selected = if name == "Ceren" {
                            self.settings.theme_name == "Ceren"
                        } else {
                            self.settings.theme_name != "Ceren"
                        };
                        let clicked = theme_card(ui, &pal, w, title, subtitle, colors.0, colors.1, selected);
                        if clicked && !selected {
                            self.apply_theme(&ctx, name);
                        }
                    }
                });
            });

            cols[0].add_space(12.0);

            card(&mut cols[0], &pal, "SİSTEM", |ui| {
                let mut minimize = self.settings.minimize_to_tray_on_close;
                if setting_row(
                    ui,
                    &pal,
                    "Kapatınca sistem tepsisine küçült",
                    "Pencereyi kapatmak uygulamayı sonlandırmaz",
                    &mut minimize,
                    true,
                ) {
                    self.settings.minimize_to_tray_on_close = minimize;
                    self.save_settings();
                }

                let mut autostart = self.settings.start_with_windows;
                if setting_row(
                    ui,
                    &pal,
                    "Windows ile otomatik başlat",
                    "Oturum açıldığında sessizce tepside çalışır",
                    &mut autostart,
                    true,
                ) {
                    let ok = startup::set_auto_start(autostart);
                    self.settings.start_with_windows = ok && autostart;
                    self.save_settings();
                    self.footer = if ok {
                        if autostart {
                            "Windows ile arka planda sessiz başlatma etkinleştirildi.".into()
                        } else {
                            "Windows otomatik başlatma kapatıldı.".into()
                        }
                    } else {
                        "Otomatik başlatma kayıt defteri güncellenemedi.".into()
                    };
                }

                let mut low_notify = self.settings.low_battery_notifications_enabled;
                if setting_row(
                    ui,
                    &pal,
                    "Düşük pil bildirimleri",
                    "Eşik altına düşünce Windows bildirimi gönder",
                    &mut low_notify,
                    true,
                ) {
                    self.settings.low_battery_notifications_enabled = low_notify;
                    self.save_settings();
                    self.push_tray();
                }

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Düşük pil uyarı eşiği")
                            .size(12.5)
                            .color(pal.text_secondary),
                    );
                    let opts: Vec<String> = ["%10", "%15", "%20", "%25", "%30"].iter().map(|s| s.to_string()).collect();
                    let mut idx = self.threshold_idx;
                    if combo(ui, &pal, "threshold", &opts[idx], &opts, &mut idx) {
                        self.threshold_idx = idx;
                        let vals = [10, 15, 20, 25, 30];
                        self.settings.low_battery_threshold = vals[idx];
                        self.save_settings();
                        self.push_tray();
                        self.footer = format!("Düşük pil uyarı eşiği %{} olarak güncellendi.", vals[idx]);
                    }
                });

                let mut full_notify = self.settings.full_charge_notification_enabled;
                if setting_row(
                    ui,
                    &pal,
                    "Şarj tamamlandı bildirimi",
                    "%100 dolduğunda bildirim gönder",
                    &mut full_notify,
                    true,
                ) {
                    self.settings.full_charge_notification_enabled = full_notify;
                    self.save_settings();
                    self.push_tray();
                }

                let mut auto_csv = self.settings.auto_append_csv_log;
                if setting_row(
                    ui,
                    &pal,
                    "CSV günlüğüne otomatik ekle",
                    "Pil geçmişi CSV dosyasına da yazılır",
                    &mut auto_csv,
                    true,
                ) {
                    self.settings.auto_append_csv_log = auto_csv;
                    self.save_settings();
                }

                let mut hotkeys_enabled = self.settings.global_hotkeys_enabled;
                if setting_row(
                    ui,
                    &pal,
                    "Global kısayollar",
                    "Oyun içinde ve arka planda çalışır",
                    &mut hotkeys_enabled,
                    true,
                ) {
                    self.settings.global_hotkeys_enabled = hotkeys_enabled;
                    self.save_and_register_hotkeys("Ayarlar kaydedildi.");
                }

                let mut monitor_mic = self.settings.monitor_physical_mic_mute;
                if setting_row(
                    ui,
                    &pal,
                    "Fiziksel mute tuşunu izle",
                    "Pasif WASAPI ile kulaklık mute tuşunu algıla",
                    &mut monitor_mic,
                    true,
                ) {
                    self.settings.monitor_physical_mic_mute = monitor_mic;
                    self.save_settings();
                    self.sync_context();
                    self.footer = "Ayarlar kaydedildi.".into();
                }

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Pil sorgu aralığı")
                            .size(12.5)
                            .color(pal.text_secondary),
                    );
                    let opts: Vec<String> = ["15 saniye", "30 saniye", "60 saniye", "120 saniye"].iter().map(|s| s.to_string()).collect();
                    let mut idx = self.poll_idx;
                    if combo(ui, &pal, "poll", &opts[idx], &opts, &mut idx) {
                        self.poll_idx = idx;
                        let vals = [15u32, 30, 60, 120];
                        self.settings.poll_interval_seconds = vals[idx];
                        let _ = self.headset_tx.send(HeadsetCmd::SetPollInterval(vals[idx]));
                        self.save_settings();
                        self.footer = format!("Pil sorgu aralığı {} saniye olarak ayarlandı.", vals[idx]);
                    }
                });
            });

            cols[0].add_space(12.0);

            card(&mut cols[0], &pal, "SES CİHAZLARI", |ui| {
                let out_names: Vec<String> = std::iter::once("Otomatik (Razer Barracuda X)".to_string())
                    .chain(self.endpoints_out.iter().map(|e| e.name.clone()))
                    .collect();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Çıkış cihazı").size(12.5).color(pal.text_secondary));
                    let mut idx = self.output_dev_idx;
                    if combo(ui, &pal, "out_dev", &out_names[idx], &out_names, &mut idx) {
                        self.output_dev_idx = idx;
                        self.settings.preferred_output_device_id = if idx == 0 {
                            String::new()
                        } else {
                            self.endpoints_out[idx - 1].id.clone()
                        };
                        self.save_settings();
                        let _ = self.audio_tx.send(AudioCmd::SetPreferred {
                            out_id: self.settings.preferred_output_device_id.clone(),
                            in_id: self.settings.preferred_input_device_id.clone(),
                        });
                        self.sync_context();
                        self.footer = "Ses cihazı seçimi güncellendi.".into();
                    }
                });
                let in_names: Vec<String> = std::iter::once("Otomatik (Razer Barracuda X)".to_string())
                    .chain(self.endpoints_in.iter().map(|e| e.name.clone()))
                    .collect();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Giriş cihazı").size(12.5).color(pal.text_secondary));
                    let mut idx = self.input_dev_idx;
                    if combo(ui, &pal, "in_dev", &in_names[idx], &in_names, &mut idx) {
                        self.input_dev_idx = idx;
                        self.settings.preferred_input_device_id = if idx == 0 {
                            String::new()
                        } else {
                            self.endpoints_in[idx - 1].id.clone()
                        };
                        self.save_settings();
                        let _ = self.audio_tx.send(AudioCmd::SetPreferred {
                            out_id: self.settings.preferred_output_device_id.clone(),
                            in_id: self.settings.preferred_input_device_id.clone(),
                        });
                        self.sync_context();
                        self.footer = "Ses cihazı seçimi güncellendi.".into();
                    }
                });
                ui.add_space(6.0);
                if secondary_btn(ui, &pal, "Ses Cihazlarını Yenile", true).clicked() {
                    let _ = self.audio_tx.send(AudioCmd::Rebind);
                    self.refresh_endpoints();
                    self.sync_context();
                    self.footer = "Windows ses cihazları yenilendi.".into();
                }
            });

            // Right column
            card(&mut cols[1], &pal, "KLAVYE KISAYOLLARI", |ui| {
                for action in HotkeyAction::ALL {
                    self.hotkey_row(ui, &pal, action);
                    ui.add_space(4.0);
                }
                ui.add_space(4.0);
                let hint = if !self.settings.global_hotkeys_enabled {
                    "Global kısayollar kapalı".to_string()
                } else {
                    let h = &self.settings.hotkeys;
                    format!(
                        "Mic: {}  •  Sessiz: {}  •  Ses: {} / {}",
                        h.mic_mute.display_text,
                        h.output_mute.display_text,
                        h.volume_up.display_text,
                        h.volume_down.display_text
                    )
                };
                ui.label(RichText::new(hint).size(10.5).color(pal.text_muted));
                ui.add_space(6.0);
                if secondary_btn(ui, &pal, "Varsayılanlara Sıfırla", true).clicked() {
                    self.reset_hotkeys();
                }
            });

            cols[1].add_space(12.0);

            card(&mut cols[1], &pal, "GÜNCELLEME & TANILAMA", |ui| {
                ui.label(
                    RichText::new(&self.update_status)
                        .size(12.5)
                        .color(self.update_status_color),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if secondary_btn(ui, &pal, "Güncelleme Kontrolü", true).clicked() {
                        self.check_updates(false);
                    }
                    if secondary_btn(ui, &pal, "Test Bildirimi", true).clicked() {
                        tray::notify(
                            "Razer Barracuda X — Test Bildirimi",
                            &format!(
                                "Düşük pil uyarı eşiği: %{}. Masaüstü bildirimleri aktif!",
                                self.settings.low_battery_threshold
                            ),
                            1,
                        );
                        self.footer = "Test bildirimi sistem tepsisinden gönderildi.".into();
                    }
                });
                ui.add_space(8.0);
                let data_dir = storage::data_dir();
                ui.label(
                    RichText::new(format!("Veri Klasörü: {}", data_dir.display()))
                        .size(10.5)
                        .color(pal.text_muted),
                );
                ui.add_space(6.0);
                if secondary_btn(ui, &pal, "Veri Klasörünü Aç", true).clicked() {
                    tray::shell_open(&data_dir.to_string_lossy());
                }
            });
        });
    }

    fn hotkey_row(&mut self, ui: &mut egui::Ui, pal: &Palette, action: HotkeyAction) {
        let binding = get_binding(&self.settings.hotkeys, action).clone();
        let is_recording = self.recording_action == Some(action);
        let row_h = 40.0;
        let full_w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(full_w, row_h), Sense::hover());
        let p = ui.painter();
        p.text(
            Pos2::new(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            action.label(),
            FontId::proportional(12.5),
            pal.text_primary,
        );

        // Buttons on the right: [Temizle] [Tuş Ata] [badge]
        let clear_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 62.0, rect.center().y - 13.0),
            Vec2::new(62.0, 26.0),
        );
        let rec_rect = Rect::from_min_size(
            Pos2::new(clear_rect.left() - 78.0, rect.center().y - 13.0),
            Vec2::new(72.0, 26.0),
        );
        let badge_rect = Rect::from_min_size(
            Pos2::new(rec_rect.left() - 150.0, rect.center().y - 13.0),
            Vec2::new(142.0, 26.0),
        );

        let rec_resp = ui.interact(rec_rect, ui.id().with(("rec", action as u8)), Sense::click());
        let clear_resp = ui.interact(clear_rect, ui.id().with(("clr", action as u8)), Sense::click());

        let p = ui.painter();
        // badge
        let badge_bg = pal.bg_card_inner;
        p.rect_filled(badge_rect, Rounding::same(8.0_f32), badge_bg);
        p.rect_stroke(
            badge_rect,
            Rounding::same(8.0_f32),
            Stroke::new(1.0_f32, if is_recording { pal.amber } else { pal.border_inner }),
        );
        let (badge_text, badge_color) = if is_recording {
            let prefix = hotkeys::format_modifiers_prefix(self.recorded_mods);
            if prefix.is_empty() {
                ("Tuşlara basın... (Esc)".to_string(), pal.amber)
            } else {
                (format!("{} + ...", prefix), pal.amber)
            }
        } else if binding.is_assigned() {
            (binding.display_text.clone(), pal.accent)
        } else {
            ("Atanmadı".to_string(), pal.text_muted)
        };
        p.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge_text,
            FontId::proportional(11.5),
            badge_color,
        );

        // record button
        p.rect_filled(rec_rect, Rounding::same(8.0_f32), pal.bg_btn_secondary);
        p.rect_stroke(rec_rect, Rounding::same(8.0_f32), Stroke::new(1.0_f32, pal.border_control));
        p.text(
            rec_rect.center(),
            Align2::CENTER_CENTER,
            if is_recording { "İptal" } else { "Tuş Ata" },
            FontId::proportional(11.5),
            pal.text_primary,
        );

        // clear button
        p.rect_filled(clear_rect, Rounding::same(8.0_f32), pal.bg_btn_secondary);
        p.rect_stroke(
            clear_rect,
            Rounding::same(8.0_f32),
            Stroke::new(1.0_f32, pal.border_control),
        );
        p.text(
            clear_rect.center(),
            Align2::CENTER_CENTER,
            "Temizle",
            FontId::proportional(11.5),
            pal.text_secondary,
        );

        if rec_resp.clicked() {
            self.start_recording(action);
        }
        if clear_resp.clicked() {
            self.clear_hotkey(action);
        }
    }
}

// ------------------------- eframe::App -------------------------

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump_events(ctx);
        self.animate_visualizers();
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        self.tab_anim = (self.tab_anim + dt / 0.24).min(1.0);

        // Theme may have changed by settings file or tray.
        let pal = self.pal();
        if self.applied_theme != self.settings.theme_name {
            self.applied_theme = self.settings.theme_name.clone();
            apply_style(ctx, &pal);
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            if !self.allow_close && self.settings.minimize_to_tray_on_close {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.hide_to_tray(ctx);
            } else if !self.allow_close {
                self.allow_close = true;
            }
        }

        if !self.visible {
            ensure_parked();
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }

        egui::TopBottomPanel::top("titlebar")
            .exact_height(62.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .inner_margin(Margin {
                        left: 18.0,
                        right: 12.0,
                        top: 10.0,
                        bottom: 10.0,
                    }),
            )
            .show(ctx, |ui| self.titlebar(ui, pal));

        egui::TopBottomPanel::bottom("footer")
            .exact_height(30.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_footer)
                    .inner_margin(Margin {
                        left: 16.0,
                        right: 14.0,
                        top: 0.0,
                        bottom: 0.0,
                    }),
            )
            .show(ctx, |ui| self.footer(ui, pal));

        egui::SidePanel::left("sidebar")
            .exact_width(214.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .inner_margin(Margin {
                        left: 10.0,
                        right: 10.0,
                        top: 0.0,
                        bottom: 10.0,
                    }),
            )
            .show(ctx, |ui| self.sidebar(ui, pal));

        let tab_alpha = ease_out(self.tab_anim);
        let tab_slide = (1.0 - tab_alpha) * 12.0;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_primary)
                    .inner_margin(Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                let mut scroll = ScrollArea::vertical()
                    .id_salt("main_scroll")
                    .auto_shrink([false, false]);
                if self.tab_anim < 0.35 {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show(ui, |ui| {
                    ui.add_space(tab_slide);
                    ui.scope(|ui| {
                        ui.set_opacity(tab_alpha);
                        match self.tab {
                            Tab::Overview => self.view_overview(ui, pal),
                            Tab::Equalizer => self.view_equalizer(ui, pal),
                            Tab::History => self.view_history(ui, pal),
                            Tab::Settings => self.view_settings(ui, pal),
                        }
                    });
                });
            });

        let repaint = if self.tab_anim < 1.0 {
            Duration::from_millis(16)
        } else if self.tab == Tab::Overview {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(120)
        };
        ctx.request_repaint_after(repaint);
    }
}

// ------------------------- tray hide/restore -------------------------

const MAIN_WINDOW_TITLE: &str = "Razer Barracuda X (2022) Driver";
static SAVED_WINDOW_POS: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);

fn main_window_hwnd() -> windows_sys::Win32::Foundation::HWND {
    let title: Vec<u16> = MAIN_WINDOW_TITLE
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(std::ptr::null(), title.as_ptr())
    }
}

/// Moves the window off-screen and removes it from the taskbar/Alt-Tab while keeping it
/// drawable, so the UI event loop continues to process tray and hotkey events.
fn park_window() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let hwnd = main_window_hwnd();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) != 0 && rect.left > -30000 {
            if let Ok(mut saved) = SAVED_WINDOW_POS.lock() {
                *saved = Some((rect.left, rect.top));
            }
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let ex = (ex | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            -32000,
            -32000,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        // Refresh taskbar / Alt-Tab registration while the window is off-screen.
        ShowWindow(hwnd, SW_HIDE);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

fn ensure_parked() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let hwnd = main_window_hwnd();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let tool = ex & WS_EX_TOOLWINDOW as isize != 0;
        let app = ex & WS_EX_APPWINDOW as isize != 0;
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut rect);
        let offscreen = rect.left <= -30000 && rect.top <= -30000;
        let shown = IsWindowVisible(hwnd) != 0;
        if !tool || app || !offscreen || !shown {
            park_window();
        }
    }
}

fn restore_window() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let hwnd = main_window_hwnd();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut rect);
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        let saved = SAVED_WINDOW_POS.lock().ok().and_then(|g| *g);
        let (x, y) = saved.unwrap_or_else(|| {
            let sw = GetSystemMetrics(SM_CXSCREEN);
            let sh = GetSystemMetrics(SM_CYSCREEN);
            (((sw - w) / 2).max(0), ((sh - h) / 2).max(0))
        });
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let ex = (ex & !(WS_EX_TOOLWINDOW as isize)) | WS_EX_APPWINDOW as isize;
        if IsWindowVisible(hwnd) != 0 {
            ShowWindow(hwnd, SW_HIDE);
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
    }
}

pub fn run(ch: UiChannels) {
    let start_minimized = ch.start_minimized;
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(Vec2::new(1200.0, 780.0))
        .with_min_inner_size(Vec2::new(1040.0, 680.0))
        .with_decorations(false)
        .with_icon(app_icon())
        .with_title(MAIN_WINDOW_TITLE);
    if start_minimized {
        viewport = viewport.with_position(egui::pos2(-32000.0, -32000.0));
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        vsync: true,
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Razer Barracuda X (2022) Driver",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, ch)))),
    );
}

// ------------------------- styling & widgets -------------------------

fn apply_style(ctx: &egui::Context, pal: &Palette) {
    let mut style = (*ctx.style()).clone();
    let mut visuals = if pal.ceren {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.panel_fill = pal.bg_primary;
    visuals.window_fill = pal.bg_card;
    visuals.window_stroke = Stroke::new(1.0_f32, pal.border_subtle);
    visuals.extreme_bg_color = pal.bg_input;
    visuals.faint_bg_color = pal.bg_card_inner;
    visuals.override_text_color = Some(pal.text_primary);
    visuals.widgets.noninteractive.bg_fill = pal.bg_card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.noninteractive.rounding = Rounding::same(10.0_f32);
    visuals.widgets.inactive.bg_fill = pal.bg_btn_secondary;
    visuals.widgets.inactive.weak_bg_fill = pal.bg_btn_secondary;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.inactive.rounding = Rounding::same(10.0_f32);
    visuals.widgets.hovered.bg_fill = pal.bg_btn_hover;
    visuals.widgets.hovered.weak_bg_fill = pal.bg_btn_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.hovered.rounding = Rounding::same(10.0_f32);
    visuals.widgets.active.bg_fill = pal.accent;
    visuals.widgets.active.weak_bg_fill = pal.accent;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.primary_btn_text);
    visuals.widgets.active.rounding = Rounding::same(10.0_f32);
    visuals.widgets.open.bg_fill = pal.bg_card;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, pal.border_control);
    visuals.widgets.open.rounding = Rounding::same(10.0_f32);
    visuals.selection.bg_fill = pal.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.primary_btn_text);
    visuals.window_rounding = Rounding::same(16.0_f32);
    visuals.menu_rounding = Rounding::same(12.0_f32);
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    style.text_styles.insert(
        egui::TextStyle::Body,
        FontId::proportional(13.0),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        FontId::proportional(13.0),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        FontId::proportional(11.0),
    );
    ctx.set_style(style);
}

fn card(ui: &mut egui::Ui, pal: &Palette, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    let outer_w = ui.available_width();
    egui::Frame::none()
        .fill(pal.bg_card)
        .rounding(Rounding::same(18.0_f32))
        .inner_margin(Margin {
            left: 18.0,
            right: 18.0,
            top: 16.0,
            bottom: 18.0,
        })
        .show(ui, |ui| {
            ui.set_width((outer_w - 36.0).max(0.0));
            ui.label(
                RichText::new(title)
                    .size(10.0)
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(10.0);
            add(ui);
        });
}

fn stat_card(ui: &mut egui::Ui, pal: &Palette, title: &str, value: &str, color: Color32) {
    let outer_w = ui.available_width();
    egui::Frame::none()
        .fill(pal.bg_card)
        .rounding(Rounding::same(16.0_f32))
        .inner_margin(Margin::same(16.0))
        .show(ui, |ui| {
            ui.set_width((outer_w - 32.0).max(0.0));
            ui.label(RichText::new(title).size(9.5).color(pal.text_muted));
            ui.add_space(4.0);
            ui.label(RichText::new(value).size(19.0).strong().color(color));
        });
}

fn info_row(ui: &mut egui::Ui, pal: &Palette, label: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
    let p = ui.painter();
    p.text(
        Pos2::new(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        pal.text_secondary,
    );
    p.text(
        Pos2::new(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        value,
        FontId::proportional(12.0),
        pal.text_primary,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnStyle {
    Primary,
    Secondary,
}

fn anim_button_sized(
    ui: &mut egui::Ui,
    pal: &Palette,
    text: &str,
    style: BtnStyle,
    enabled: bool,
    font_size: f32,
    height: f32,
    pad_x: f32,
) -> egui::Response {
    let font = FontId::proportional(font_size);
    let text_color = match style {
        BtnStyle::Primary => {
            if enabled { pal.primary_btn_text } else { pal.text_muted }
        }
        BtnStyle::Secondary => {
            if enabled { pal.text_primary } else { pal.text_muted }
        }
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), text_color);
    let size = Vec2::new(galley.size().x + pad_x * 2.0, height);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hover_t = if enabled {
        ui.ctx()
            .animate_bool_with_time(ui.id().with(("btn_hover", text)), resp.hovered(), 0.12)
    } else {
        0.0
    };
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let (base, hover_col) = match style {
        BtnStyle::Primary => (
            if enabled { pal.accent } else { pal.bg_btn_secondary },
            mix_color(pal.accent, Color32::WHITE, 0.12),
        ),
        BtnStyle::Secondary => (pal.bg_btn_secondary, pal.bg_btn_hover),
    };
    let mut fill = mix_color(base, hover_col, hover_t);
    if enabled && resp.is_pointer_button_down_on() {
        fill = mix_color(fill, Color32::BLACK, 0.08);
    }
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(11.0_f32), fill);
    p.text(rect.center(), Align2::CENTER_CENTER, text, font, text_color);
    resp
}

fn accent_btn(ui: &mut egui::Ui, pal: &Palette, text: &str, enabled: bool) -> egui::Response {
    anim_button_sized(ui, pal, text, BtnStyle::Primary, enabled, 12.5, 32.0, 14.0)
}

fn secondary_btn(ui: &mut egui::Ui, pal: &Palette, text: &str, enabled: bool) -> egui::Response {
    anim_button_sized(ui, pal, text, BtnStyle::Secondary, enabled, 12.5, 32.0, 14.0)
}

fn small_btn(ui: &mut egui::Ui, pal: &Palette, text: &str, enabled: bool) -> egui::Response {
    let font = FontId::proportional(15.0);
    let size = Vec2::new(30.0, 30.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hover_t = if enabled {
        ui.ctx()
            .animate_bool_with_time(ui.id().with(("small_hover", text)), resp.hovered(), 0.12)
    } else {
        0.0
    };
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let fill = mix_color(pal.bg_btn_secondary, pal.bg_btn_hover, hover_t);
    p.rect_filled(rect, Rounding::same(10.0_f32), fill);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        font,
        if enabled { pal.text_primary } else { pal.text_muted },
    );
    resp
}

fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(10.5), color);
    let size = Vec2::new(galley.size().x + 18.0, 22.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(11.0_f32), fade(color, 0.14));
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(10.5),
        color,
    );
}

fn pill(ui: &mut egui::Ui, pal: &Palette, text: &str, selected: bool, enabled: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(12.5),
        if selected { pal.primary_btn_text } else { pal.text_secondary },
    );
    let size = Vec2::new(galley.size().x + 28.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hover_t = if enabled {
        ui.ctx()
            .animate_bool_with_time(ui.id().with(("pill_hover", text)), resp.hovered(), 0.12)
    } else {
        0.0
    };
    let sel_t = ui
        .ctx()
        .animate_bool_with_time(ui.id().with(("pill_sel", text)), selected, 0.18);
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let idle = mix_color(pal.bg_btn_secondary, pal.bg_btn_hover, hover_t);
    let bg = mix_color(idle, pal.accent, sel_t);
    let base_text = if enabled { pal.text_secondary } else { pal.text_muted };
    let hover_text = mix_color(base_text, pal.text_primary, hover_t);
    let text_color = mix_color(hover_text, pal.primary_btn_text, sel_t);
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(15.0_f32), bg);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(12.5),
        text_color,
    );
    resp
}

fn combo(ui: &mut egui::Ui, pal: &Palette, id: &str, selected_text: &str, items: &[String], idx: &mut usize) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .width(210.0)
        .selected_text(RichText::new(selected_text).color(pal.text_primary))
        .show_ui(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                if ui.selectable_label(*idx == i, item).clicked() && *idx != i {
                    *idx = i;
                    changed = true;
                }
            }
        });
    changed
}

fn setting_row(
    ui: &mut egui::Ui,
    pal: &Palette,
    title: &str,
    subtitle: &str,
    value: &mut bool,
    enabled: bool,
) -> bool {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 46.0), Sense::hover());
    let p = ui.painter();
    p.text(
        Pos2::new(rect.left(), rect.top() + 14.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.8),
        if enabled { pal.text_primary } else { pal.text_muted },
    );
    if !subtitle.is_empty() {
        p.text(
            Pos2::new(rect.left(), rect.top() + 32.0),
            Align2::LEFT_CENTER,
            subtitle,
            FontId::proportional(10.5),
            pal.text_muted,
        );
    }
    let sw_rect = Rect::from_min_size(
        Pos2::new(rect.right() - 44.0, rect.center().y - 12.0),
        Vec2::new(44.0, 24.0),
    );
    let resp = ui.interact(
        sw_rect,
        ui.id().with(("switch", title)),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let mut clicked = false;
    if resp.clicked() && enabled {
        *value = !*value;
        clicked = true;
    }
    let anim = if enabled {
        ui.ctx().animate_bool_with_time(ui.id().with(("switch_anim", title)), *value, 0.16)
    } else {
        if *value { 1.0 } else { 0.0 }
    };
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let track = if enabled {
        mix_color(pal.bg_track, pal.accent, anim)
    } else {
        pal.bg_track
    };
    p.rect_filled(sw_rect, Rounding::same(12.0_f32), track);
    let kx = sw_rect.left() + 12.0 + (sw_rect.width() - 24.0) * anim;
    p.circle_filled(
        Pos2::new(kx, sw_rect.center().y),
        8.5,
        if enabled { pal.slider_thumb_fill } else { pal.text_muted },
    );
    clicked
}

fn nav_item(ui: &mut egui::Ui, pal: &Palette, active: bool, label: &str, icon: NavIcon) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 42.0), Sense::click());
    let p = ui.painter();
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(ui.id().with(("nav_hover", label)), resp.hovered(), 0.14);
    let active_t = ui
        .ctx()
        .animate_bool_with_time(ui.id().with(("nav_active", label)), active, 0.18);
    if active_t > 0.001 {
        p.rect_filled(rect, Rounding::same(12.0_f32), fade(pal.nav_active_bg, active_t));
    }
    if hover_t > 0.001 && active_t < 0.999 {
        p.rect_filled(
            rect,
            Rounding::same(12.0_f32),
            fade(pal.bg_nav_hover, hover_t * (1.0 - active_t)),
        );
    }
    let icon_color = mix_color(pal.text_secondary, pal.accent, active_t);
    let c = Pos2::new(rect.left() + 26.0, rect.center().y);
    match icon {
        NavIcon::Home => {
            p.circle_stroke(c, 8.0, Stroke::new(1.8_f32, icon_color));
            p.line_segment([c, Pos2::new(c.x + 4.0, c.y - 4.0)], Stroke::new(1.8_f32, icon_color));
        }
        NavIcon::Bars => {
            for (i, h) in [8.0f32, 14.0, 10.0].iter().enumerate() {
                let x = c.x - 8.0 + i as f32 * 7.0;
                p.line_segment(
                    [Pos2::new(x, c.y + 8.0), Pos2::new(x, c.y + 8.0 - h)],
                    Stroke::new(2.4_f32, icon_color),
                );
            }
        }
        NavIcon::Clock => {
            p.circle_stroke(c, 8.5, Stroke::new(1.8_f32, icon_color));
            p.line_segment([c, Pos2::new(c.x, c.y - 5.0)], Stroke::new(1.8_f32, icon_color));
            p.line_segment([c, Pos2::new(c.x + 4.0, c.y + 1.0)], Stroke::new(1.8_f32, icon_color));
        }
        NavIcon::Gear => {
            p.circle_stroke(c, 4.0, Stroke::new(1.8_f32, icon_color));
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                let from = c + Vec2::new(a.cos(), a.sin()) * 6.2;
                let to = c + Vec2::new(a.cos(), a.sin()) * 9.0;
                p.line_segment([from, to], Stroke::new(2.0_f32, icon_color));
            }
        }
    }
    p.text(
        Pos2::new(rect.left() + 48.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        mix_color(pal.text_secondary, pal.text_primary, active_t),
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn theme_card(
    ui: &mut egui::Ui,
    pal: &Palette,
    width: f32,
    title: &str,
    subtitle: &str,
    bg: Color32,
    accent: Color32,
    selected: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 86.0), Sense::click());
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(ui.id().with(("theme_hover", title)), resp.hovered(), 0.12);
    let sel_t = ui
        .ctx()
        .animate_bool_with_time(ui.id().with(("theme_sel", title)), selected, 0.18);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let fill = mix_color(pal.bg_card_inner, pal.bg_btn_hover, hover_t * 0.6);
    let border = mix_color(pal.border_control, accent, sel_t.max(hover_t * 0.5));
    p.rect_filled(rect, Rounding::same(14.0_f32), fill);
    p.rect_stroke(
        rect,
        Rounding::same(14.0_f32),
        Stroke::new(1.0_f32 + sel_t, border),
    );
    // preview swatch
    let sw = Rect::from_min_size(Pos2::new(rect.left() + 12.0, rect.top() + 14.0), Vec2::new(40.0, 40.0));
    p.rect_filled(sw, Rounding::same(10.0_f32), bg);
    p.rect_stroke(sw, Rounding::same(10.0_f32), Stroke::new(1.0_f32, fade(pal.border_control, 0.8)));
    p.circle_filled(sw.center(), 7.0, accent);
    p.text(
        Pos2::new(sw.right() + 12.0, rect.top() + 28.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.0),
        pal.text_primary,
    );
    p.text(
        Pos2::new(sw.right() + 12.0, rect.top() + 48.0),
        Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(10.5),
        pal.text_muted,
    );
    if sel_t > 0.01 {
        p.circle_filled(
            Pos2::new(rect.right() - 16.0, rect.top() + 16.0),
            5.0 * sel_t,
            fade(accent, sel_t),
        );
    }
    resp.clicked()
}

enum NavIcon {
    Home,
    Bars,
    Clock,
    Gear,
}

enum WinBtn {
    Minimize,
    Maximize,
    Close,
}

fn win_btn(ui: &mut egui::Ui, kind: WinBtn, pal: Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(36.0, 30.0), Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.id().with(("winbtn", matches!(kind, WinBtn::Close), matches!(kind, WinBtn::Maximize))),
        resp.hovered(),
        0.10,
    );
    let p = ui.painter();
    if hover_t > 0.001 {
        let bg = match kind {
            WinBtn::Close => pal.danger,
            _ => pal.bg_btn_hover,
        };
        p.rect_filled(rect, Rounding::same(9.0_f32), fade(bg, hover_t));
    }
    let target = if matches!(kind, WinBtn::Close) {
        Color32::WHITE
    } else {
        pal.text_primary
    };
    let color = mix_color(pal.text_secondary, target, hover_t);
    let c = rect.center();
    match kind {
        WinBtn::Minimize => {
            p.line_segment([Pos2::new(c.x - 5.0, c.y + 1.0), Pos2::new(c.x + 5.0, c.y + 1.0)], Stroke::new(1.6_f32, color));
        }
        WinBtn::Maximize => {
            let r = Rect::from_center_size(c, Vec2::new(11.0, 10.0));
            p.rect_stroke(r, Rounding::same(2.0_f32), Stroke::new(1.5_f32, color));
        }
        WinBtn::Close => {
            p.line_segment([Pos2::new(c.x - 5.0, c.y - 5.0), Pos2::new(c.x + 5.0, c.y + 5.0)], Stroke::new(1.6_f32, color));
            p.line_segment([Pos2::new(c.x - 5.0, c.y + 5.0), Pos2::new(c.x + 5.0, c.y - 5.0)], Stroke::new(1.6_f32, color));
        }
    }
    resp
}

fn preset_name(preset: u8) -> &'static str {
    for (p, name, _) in EQ_PRESETS {
        if p == preset {
            return name;
        }
    }
    "Özel"
}

// ------------------------- custom painted widgets -------------------------

fn battery_ring(
    ui: &mut egui::Ui,
    pal: &Palette,
    pct: i32,
    has_bat: bool,
    charging: bool,
    color: Color32,
    size: f32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(size, size), Sense::hover());
    let p = ui.painter_at(rect);
    let c = rect.center();
    let r = size * 0.5 - 16.0;
    let time = ui.input(|i| i.time) as f32;
    let shown_pct = if has_bat {
        ui.ctx().animate_value_with_time(
            ui.id().with("ring_pct"),
            pct.clamp(0, 100) as f32,
            0.55,
        )
    } else {
        0.0
    };
    p.circle_stroke(c, r, Stroke::new(13.0_f32, pal.bg_track));
    p.circle_filled(c, r - 10.0, pal.bg_ring_inner);

    if has_bat && shown_pct > 0.5 {
        let frac = shown_pct.clamp(1.0, 100.0) / 100.0;
        let sweep = frac * std::f32::consts::TAU * 0.998;
        let n = ((frac * 100.0) as usize).max(2) * 2;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = -std::f32::consts::FRAC_PI_2 + sweep * i as f32 / n as f32;
                c + Vec2::new(a.cos(), a.sin()) * r
            })
            .collect();
        let glow_alpha = if charging {
            32.0 + 24.0 * (0.5 + 0.5 * (time * 3.2).sin())
        } else {
            30.0
        };
        let glow = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), glow_alpha as u8);
        p.add(Shape::line(pts.clone(), Stroke::new(19.0_f32, glow)));
        p.add(Shape::line(pts.clone(), Stroke::new(13.0_f32, color)));
        p.circle_filled(pts[0], 6.5, color);
        if let Some(last) = pts.last() {
            p.circle_filled(*last, 6.5, color);
        }
    }

    let pct_text = if has_bat {
        format!("%{}", shown_pct.round() as i32)
    } else {
        "--%".to_string()
    };
    p.text(
        Pos2::new(c.x, c.y - 8.0),
        Align2::CENTER_CENTER,
        pct_text,
        FontId::proportional(44.0),
        color,
    );
    p.text(
        Pos2::new(c.x, c.y + 30.0),
        Align2::CENTER_CENTER,
        if charging { "ŞARJ OLUYOR" } else { "PİL" },
        FontId::proportional(10.5),
        pal.text_muted,
    );
}

fn visualizer(ui: &mut egui::Ui, pal: &Palette, smoothed: &[f64], muted: bool) {
    let w = ui.available_width().max(120.0);
    let h = 62.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let p = ui.painter_at(rect);
    let count = smoothed.len();
    let gap = 4.0f32;
    let bar_w = ((w - gap * (count as f32 - 1.0)) / count as f32).max(3.0);
    let bright = if muted {
        pal.danger
    } else {
        pal.accent
    };
    let dim = if muted { pal.danger_soft } else { pal.bg_track };
    for i in 0..count {
        let bar_h = (3.5 + smoothed[i] as f32 * (h - 3.5)).clamp(3.5, h);
        let x = rect.left() + i as f32 * (bar_w + gap);
        let bar_rect = Rect::from_center_size(
            Pos2::new(x + bar_w / 2.0, rect.center().y),
            Vec2::new(bar_w, bar_h),
        );
        let color = if smoothed[i] > 0.06 {
            let t = (smoothed[i] as f32).clamp(0.0, 1.0);
            mix_color(bright, Color32::from_rgb(132, 245, 110), t * 0.35)
        } else {
            dim
        };
        p.rect_filled(bar_rect, Rounding::same((bar_w / 2.0).min(2.5)), color);
    }
}

fn smooth_bars(arr: &mut [f64], level: f64, t: f64) {
    let count = arr.len();
    let center = (count as f64 - 1.0) / 2.0;
    for i in 0..count {
        let dist = (i as f64 - center).abs() / center.max(1.0);
        let envelope = (dist * std::f64::consts::PI * 0.46).cos();
        let wave = 0.72 + 0.28 * ((i as f64 * 1.15) + t * 9.0).sin();
        let target = if level <= 0.01 {
            0.0
        } else {
            (level * envelope * wave).clamp(0.0, 1.0)
        };
        arr[i] = if target > arr[i] {
            arr[i] * 0.35 + target * 0.65
        } else {
            arr[i] * 0.62 + target * 0.38
        };
    }
}

fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

fn smooth_curve(points: &[Pos2], samples_per_segment: usize) -> Vec<Pos2> {
    let mut out = Vec::new();
    if points.len() < 2 {
        return points.to_vec();
    }
    for i in 0..points.len() - 1 {
        let p0 = if i > 0 { points[i - 1] } else { points[i] };
        let p1 = points[i];
        let p2 = points[i + 1];
        let p3 = if i + 2 < points.len() { points[i + 2] } else { p2 };
        let c1 = Pos2::new(p1.x + (p2.x - p0.x) / 6.0, p1.y + (p2.y - p0.y) / 6.0);
        let c2 = Pos2::new(p2.x - (p3.x - p1.x) / 6.0, p2.y - (p3.y - p1.y) / 6.0);
        for s in 0..samples_per_segment {
            let t = s as f32 / samples_per_segment as f32;
            let mt = 1.0 - t;
            let x = mt * mt * mt * p1.x + 3.0 * mt * mt * t * c1.x + 3.0 * mt * t * t * c2.x + t * t * t * p2.x;
            let y = mt * mt * mt * p1.y + 3.0 * mt * mt * t * c1.y + 3.0 * mt * t * t * c2.y + t * t * t * p2.y;
            out.push(Pos2::new(x, y));
        }
    }
    if let Some(last) = points.last() {
        out.push(*last);
    }
    out
}

fn fill_gradient_area(p: &egui::Painter, curve: &[Pos2], base_y: f32, color: Color32) {
    if curve.len() < 2 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    let top_alpha = 80u8;
    let bottom_alpha = 4u8;
    let top_color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), top_alpha);
    let bottom_color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), bottom_alpha);
    for pt in curve {
        let idx = mesh.vertices.len() as u32;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: *pt,
            uv: Pos2::ZERO,
            color: top_color,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(pt.x, base_y),
            uv: Pos2::ZERO,
            color: bottom_color,
        });
        if idx >= 2 {
            mesh.indices.extend_from_slice(&[idx - 2, idx - 1, idx, idx - 1, idx + 1, idx]);
        }
    }
    p.add(Shape::mesh(mesh));
}

fn eq_curve(ui: &mut egui::Ui, pal: &Palette, bands: &[i32; 10]) {
    let w = ui.available_width().max(200.0);
    let h = 190.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let p = ui.painter_at(rect);

    p.rect_filled(rect, Rounding::same(12.0_f32), pal.bg_canvas);
    p.rect_stroke(rect, Rounding::same(12.0_f32), Stroke::new(1.0_f32, pal.border_inner));

    let pad_left = 34.0;
    let pad_right = 18.0;
    let pad_y = 18.0;
    let usable_w = rect.width() - pad_left - pad_right;
    let usable_h = rect.height() - pad_y * 2.0;
    let mid_y = rect.top() + pad_y + usable_h / 2.0;
    let grid_mid = if pal.ceren {
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 110)
    } else {
        Color32::from_rgba_unmultiplied(148, 163, 184, 90)
    };
    let grid_dim = if pal.ceren {
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 42)
    } else {
        Color32::from_rgba_unmultiplied(148, 163, 184, 36)
    };

    // dashed mid line
    let mut x = rect.left() + pad_left;
    while x < rect.right() - pad_right {
        p.line_segment(
            [Pos2::new(x, mid_y), Pos2::new((x + 6.0).min(rect.right() - pad_right), mid_y)],
            Stroke::new(1.0_f32, grid_mid),
        );
        x += 12.0;
    }
    p.line_segment(
        [Pos2::new(rect.left() + pad_left, rect.top() + pad_y), Pos2::new(rect.right() - pad_right, rect.top() + pad_y)],
        Stroke::new(1.0_f32, grid_dim),
    );
    p.line_segment(
        [
            Pos2::new(rect.left() + pad_left, rect.top() + pad_y + usable_h),
            Pos2::new(rect.right() - pad_right, rect.top() + pad_y + usable_h),
        ],
        Stroke::new(1.0_f32, grid_dim),
    );

    for (label, y) in [("+5", rect.top() + pad_y - 4.0), ("0", mid_y - 4.0), ("-5", rect.top() + pad_y + usable_h - 4.0)] {
        p.text(
            Pos2::new(rect.left() + 10.0, y),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(9.5),
            pal.text_muted,
        );
    }

    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let px = rect.left() + pad_left + usable_w * i as f32 / 9.0;
        p.line_segment(
            [Pos2::new(px, rect.top() + pad_y), Pos2::new(px, rect.top() + pad_y + usable_h)],
            Stroke::new(1.0_f32, grid_dim),
        );
        let norm = 1.0 - bands[i] as f32 / 10.0;
        let py = rect.top() + pad_y + usable_h * norm;
        pts.push(Pos2::new(px, py));
    }

    let curve = smooth_curve(&pts, 14);
    fill_gradient_area(&p, &curve, rect.top() + pad_y + usable_h, pal.accent);
    let glow = Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 60);
    p.add(Shape::line(curve.clone(), Stroke::new(9.0_f32, glow)));
    p.add(Shape::line(curve, Stroke::new(2.8_f32, pal.accent)));

    for pt in &pts {
        p.circle_filled(*pt, 5.5, pal.slider_thumb_fill);
        p.circle_stroke(*pt, 5.5, Stroke::new(2.4_f32, pal.accent));
    }
}

fn history_chart(
    ui: &mut egui::Ui,
    pal: &Palette,
    history: &[BatteryHistoryEntry],
    filter_hours: i32,
    is_charging_now: bool,
) {
    let w = ui.available_width().max(220.0);
    let h = 260.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, Rounding::same(12.0_f32), pal.bg_canvas);
    p.rect_stroke(rect, Rounding::same(12.0_f32), Stroke::new(1.0_f32, pal.border_inner));

    let left_pad = 40.0;
    let right_pad = 16.0;
    let top_pad = 14.0;
    let bottom_pad = 26.0;
    let plot_w = rect.width() - left_pad - right_pad;
    let plot_h = rect.height() - top_pad - bottom_pad;
    let origin_x = rect.left() + left_pad;
    let origin_y = rect.top() + top_pad;
    let grid_color = if pal.ceren {
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 55)
    } else {
        Color32::from_rgba_unmultiplied(148, 163, 184, 42)
    };

    for pct in [0, 25, 50, 75, 100] {
        let y = origin_y + plot_h * (1.0 - pct as f32 / 100.0);
        if pct > 0 && pct < 100 {
            let mut x = origin_x;
            while x < origin_x + plot_w {
                p.line_segment(
                    [Pos2::new(x, y), Pos2::new((x + 5.0).min(origin_x + plot_w), y)],
                    Stroke::new(1.0_f32, grid_color),
                );
                x += 10.0;
            }
        } else {
            p.line_segment(
                [Pos2::new(origin_x, y), Pos2::new(origin_x + plot_w, y)],
                Stroke::new(1.0_f32, grid_color),
            );
        }
        p.text(
            Pos2::new(rect.left() + 8.0, y),
            Align2::LEFT_CENTER,
            format!("{}%", pct),
            FontId::proportional(9.5),
            pal.text_muted,
        );
    }

    let cutoff = if filter_hours > 0 {
        Some(chrono::Utc::now() - chrono::Duration::hours(filter_hours as i64))
    } else {
        None
    };
    let mut points_data: Vec<&BatteryHistoryEntry> = history
        .iter()
        .filter(|e| cutoff.map(|c| e.timestamp >= c).unwrap_or(true))
        .collect();
    points_data.sort_by_key(|e| e.timestamp);

    if points_data.is_empty() {
        p.text(
            Pos2::new(origin_x + plot_w / 2.0, origin_y + plot_h / 2.0),
            Align2::CENTER_CENTER,
            "Henüz bu aralıkta pil kaydı yok. Kulaklık bağlandıkça veriler otomatik kaydedilir.",
            FontId::proportional(12.0),
            pal.text_muted,
        );
        return;
    }

    let min_t = points_data[0].timestamp;
    let max_t = points_data[points_data.len() - 1].timestamp;
    let span_sec = ((max_t - min_t).num_milliseconds() as f64 / 1000.0).max(60.0);

    let pts: Vec<Pos2> = points_data
        .iter()
        .map(|e| {
            let x = if points_data.len() == 1 {
                origin_x + plot_w / 2.0
            } else {
                origin_x
                    + plot_w
                        * (((e.timestamp - min_t).num_milliseconds() as f64 / 1000.0) / span_sec) as f32
            };
            let y = origin_y + plot_h * (1.0 - e.battery_percent as f32 / 100.0);
            Pos2::new(x, y)
        })
        .collect();

    if pts.len() >= 2 {
        let curve = smooth_curve(&pts, 10);
        fill_gradient_area(&p, &curve, origin_y + plot_h, pal.accent);
        p.add(Shape::line(curve, Stroke::new(2.5_f32, pal.accent)));
        for i in 1..pts.len() {
            if points_data[i].is_charging {
                p.line_segment([pts[i - 1], pts[i]], Stroke::new(2.8_f32, pal.cyan));
            }
        }
    }

    let step = (pts.len() / 50).max(1);
    for i in (0..pts.len()).step_by(step) {
        let color = if points_data[i].is_charging { pal.cyan } else { pal.accent };
        p.circle_filled(pts[i], 3.5, pal.slider_thumb_fill);
        p.circle_stroke(pts[i], 3.5, Stroke::new(2.0_f32, color));
    }

    let fmt = if filter_hours == 24 { "%H:%M" } else { "%d.%m %H:%M" };
    let local_min = min_t.with_timezone(&Local).format(fmt).to_string();
    p.text(
        Pos2::new(origin_x, origin_y + plot_h + 13.0),
        Align2::LEFT_CENTER,
        local_min,
        FontId::proportional(9.5),
        pal.text_muted,
    );
    if pts.len() >= 2 {
        let local_max = max_t.with_timezone(&Local).format(fmt).to_string();
        p.text(
            Pos2::new(origin_x + plot_w, origin_y + plot_h + 13.0),
            Align2::RIGHT_CENTER,
            local_max,
            FontId::proportional(9.5),
            pal.text_muted,
        );
    }

    // Hover details
    if let Some(pos) = resp.hover_pos() {
        if let Some((idx, pt)) = pts
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                let da = (a.x - pos.x).abs() + (a.y - pos.y).abs();
                let db = (b.x - pos.x).abs() + (b.y - pos.y).abs();
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
        {
            if (pt.x - pos.x).abs() < 40.0 && (pt.y - pos.y).abs() < 60.0 {
                let e = points_data[idx];
                p.circle_stroke(*pt, 7.5, Stroke::new(2.0_f32, pal.text_primary));
                let line1 = e.formatted_time();
                let line2 = format!(
                    "Pil: %{} ({}) • {}",
                    e.battery_percent,
                    if e.is_charging { "Şarj Oluyor" } else { "Pilde" },
                    e.event_type
                );
                let box_w = 240.0;
                let box_h = 40.0;
                let bx = (pos.x + 12.0).min(rect.right() - box_w - 4.0).max(rect.left() + 4.0);
                let by = (pos.y - box_h - 10.0).max(rect.top() + 4.0);
                let box_rect = Rect::from_min_size(Pos2::new(bx, by), Vec2::new(box_w, box_h));
                p.rect_filled(box_rect, Rounding::same(8.0_f32), pal.bg_card);
                p.rect_stroke(box_rect, Rounding::same(8.0_f32), Stroke::new(1.0_f32, pal.border_control));
                p.text(
                    Pos2::new(bx + 10.0, by + 13.0),
                    Align2::LEFT_CENTER,
                    line1,
                    FontId::proportional(10.5),
                    pal.text_secondary,
                );
                p.text(
                    Pos2::new(bx + 10.0, by + 28.0),
                    Align2::LEFT_CENTER,
                    line2,
                    FontId::proportional(10.5),
                    pal.text_primary,
                );
            }
        }
    }
    let _ = is_charging_now;
}

fn h_slider(ui: &mut egui::Ui, pal: &Palette, value: i32, enabled: bool) -> Option<i32> {
    let w = (ui.available_width() - 150.0).max(90.0);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, 26.0),
        if enabled { Sense::click_and_drag() } else { Sense::hover() },
    );
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 4.0, rect.center().y - 3.5),
        Pos2::new(rect.right() - 4.0, rect.center().y + 3.5),
    );
    let p = ui.painter();
    p.rect_filled(track, Rounding::same(4.0_f32), pal.bg_track);
    let frac = (value.clamp(0, 100) as f32) / 100.0;
    if frac > 0.0 {
        let fill = Rect::from_min_max(
            track.min,
            Pos2::new(track.left() + track.width() * frac, track.max.y),
        );
        p.rect_filled(fill, Rounding::same(4.0_f32), if enabled { pal.accent } else { pal.text_muted });
    }
    let thumb_x = track.left() + track.width() * frac;
    p.circle_filled(
        Pos2::new(thumb_x, rect.center().y),
        8.5,
        if enabled { pal.slider_thumb_fill } else { pal.text_muted },
    );
    p.circle_stroke(
        Pos2::new(thumb_x, rect.center().y),
        8.5,
        Stroke::new(2.2_f32, if enabled { pal.accent } else { pal.text_muted }),
    );

    if enabled && (resp.dragged() || resp.clicked()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            let new_frac = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let new_val = (new_frac * 100.0).round() as i32;
            if new_val != value {
                return Some(new_val);
            }
        }
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    None
}

fn v_slider(ui: &mut egui::Ui, pal: &Palette, value: &mut i32) -> bool {
    let size = Vec2::new(38.0, 190.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let top = rect.top() + 10.0;
    let bottom = rect.bottom() - 10.0;
    let cx = rect.center().x;
    let frac = (*value as f32 / 10.0).clamp(0.0, 1.0);
    let y_val = bottom - (bottom - top) * frac;

    let p = ui.painter();
    let track = Rect::from_min_max(Pos2::new(cx - 3.0, top), Pos2::new(cx + 3.0, bottom));
    p.rect_filled(track, Rounding::same(3.0_f32), pal.bg_track);
    let fill = Rect::from_min_max(Pos2::new(cx - 3.0, y_val), Pos2::new(cx + 3.0, bottom));
    p.rect_filled(fill, Rounding::same(3.0_f32), pal.accent);
    p.circle_filled(Pos2::new(cx, y_val), if resp.hovered() || resp.dragged() { 10.5 } else { 9.0 }, pal.slider_thumb_fill);
    p.circle_stroke(
        Pos2::new(cx, y_val),
        if resp.hovered() || resp.dragged() { 10.5 } else { 9.0 },
        Stroke::new(2.4_f32, pal.accent),
    );

    let mut changed = false;
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let new_frac = ((bottom - pos.y) / (bottom - top)).clamp(0.0, 1.0);
            let new_val = (new_frac * 10.0).round() as i32;
            if new_val != *value {
                *value = new_val;
                changed = true;
            }
        }
    }
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    changed
}

fn app_icon() -> egui::IconData {
    let size = 64usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5 - 32.0;
            let fy = y as f32 + 0.5 - 32.0;
            // rounded square (radius 14)
            let qx = fx.abs() - (28.0 - 14.0);
            let qy = fy.abs() - (28.0 - 14.0);
            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - 14.0;
            if d <= 0.0 {
                let r = (fx * fx + fy * fy).sqrt();
                let mut col = [12u8, 16, 22, 255];
                if r > 17.0 && r < 24.0 {
                    col = [68, 214, 44, 255];
                } else if r < 8.0 {
                    col = [68, 214, 44, 255];
                } else if fx.abs() < 5.0 && fy > -11.0 && fy < 11.0 {
                    col = [68, 214, 44, 255];
                }
                let idx = (y * size + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&col);
            }
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

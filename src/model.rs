use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConnectionStatus {
    DongleNotFound,
    UnsupportedDongle,
    DisconnectedOrOff,
    Sleeping,
    Connected,
    Charging,
}

impl ConnectionStatus {
    pub fn is_online(self) -> bool {
        matches!(self, ConnectionStatus::Connected | ConnectionStatus::Charging)
    }
}

pub const EQ_FLAT: u8 = 0x00;
pub const EQ_GAME: u8 = 0x07;
pub const EQ_MUSIC: u8 = 0x08;
pub const EQ_MOVIE: u8 = 0x09;
pub const EQ_CUSTOM: u8 = 0xFF;

pub const EQ_PRESETS: [(u8, &str, &str); 5] = [
    (EQ_FLAT, "Düz", "Dengeli stüdyo"),
    (EQ_GAME, "Oyun", "Adım ve patlama"),
    (EQ_MUSIC, "Müzik", "Sıcak vokal"),
    (EQ_MOVIE, "Sinema", "Derin sahne"),
    (EQ_CUSTOM, "Özel", "Kendi profilin"),
];

#[derive(Clone, Debug)]
pub struct HeadsetState {
    pub connection_status: ConnectionStatus,
    pub battery_percent: Option<i32>,
    pub is_charging: bool,
    pub millivolts: Option<i32>,
    pub firmware_version: String,
    pub dongle_description: String,
    pub dongle_pid: Option<u16>,
    pub eq_preset: u8,
    pub custom_eq_bands: [i32; 10],
    pub standby_minutes: i32,
    pub gaming_mode: bool,
    pub do_not_disturb: bool,
    pub last_seen_utc: Option<DateTime<Utc>>,
    pub connected_since_utc: Option<DateTime<Utc>>,
    pub status_message: Option<String>,
}

impl Default for HeadsetState {
    fn default() -> Self {
        Self {
            connection_status: ConnectionStatus::DongleNotFound,
            battery_percent: None,
            is_charging: false,
            millivolts: None,
            firmware_version: "--".into(),
            dongle_description: "USB Alıcı Algılanmadı".into(),
            dongle_pid: None,
            eq_preset: EQ_FLAT,
            custom_eq_bands: [5; 10],
            standby_minutes: 15,
            gaming_mode: false,
            do_not_disturb: false,
            last_seen_utc: None,
            connected_since_utc: None,
            status_message: None,
        }
    }
}

// Compatible with the old C# JSON layout (PascalCase, ISO-8601 timestamps).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CustomEqProfileWire {
    pub name: String,
    pub bands: [i32; 10],
    pub is_built_in: bool,
    pub updated_at: Option<DateTime<Local>>,
}

impl Default for CustomEqProfileWire {
    fn default() -> Self {
        Self {
            name: String::new(),
            bands: [5; 10],
            is_built_in: false,
            updated_at: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BatteryHistoryEntry {
    pub timestamp: DateTime<Utc>,
    pub battery_percent: i32,
    pub is_charging: bool,
    pub event_type: String,
    pub millivolts: Option<i32>,
}

impl Default for BatteryHistoryEntry {
    fn default() -> Self {
        Self {
            timestamp: Utc::now(),
            battery_percent: 0,
            is_charging: false,
            event_type: "Okuma".into(),
            millivolts: None,
        }
    }
}

impl BatteryHistoryEntry {
    pub fn formatted_time(&self) -> String {
        self.timestamp
            .with_timezone(&Local)
            .format("%d.%m.%Y %H:%M:%S")
            .to_string()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase", default)]
pub struct HotkeyBinding {
    pub modifiers: u32,
    pub virtual_key: u32,
    pub display_text: String,
}

impl Default for HotkeyBinding {
    fn default() -> Self {
        Self {
            modifiers: 0,
            virtual_key: 0,
            display_text: "Atanmadı".into(),
        }
    }
}

impl HotkeyBinding {
    pub fn is_assigned(&self) -> bool {
        self.virtual_key != 0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase", default)]
pub struct HotkeyBindingsConfig {
    pub mic_mute: HotkeyBinding,
    pub output_mute: HotkeyBinding,
    pub volume_up: HotkeyBinding,
    pub volume_down: HotkeyBinding,
}

impl Default for HotkeyBindingsConfig {
    fn default() -> Self {
        Self {
            mic_mute: HotkeyBinding { modifiers: 3, virtual_key: 0x4D, display_text: "Ctrl + Alt + M".into() },
            output_mute: HotkeyBinding { modifiers: 3, virtual_key: 0x53, display_text: "Ctrl + Alt + S".into() },
            volume_up: HotkeyBinding { modifiers: 3, virtual_key: 0x26, display_text: "Ctrl + Alt + Up".into() },
            volume_down: HotkeyBinding { modifiers: 3, virtual_key: 0x28, display_text: "Ctrl + Alt + Down".into() },
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppSettings {
    pub theme_name: String,
    pub minimize_to_tray_on_close: bool,
    pub start_with_windows: bool,
    pub low_battery_notifications_enabled: bool,
    pub low_battery_threshold: i32,
    pub full_charge_notification_enabled: bool,
    pub global_hotkeys_enabled: bool,
    pub monitor_physical_mic_mute: bool,
    pub hotkeys: HotkeyBindingsConfig,
    pub poll_interval_seconds: u32,
    pub auto_append_csv_log: bool,
    pub preferred_output_device_id: String,
    pub preferred_input_device_id: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_name: "RazerDark".into(),
            minimize_to_tray_on_close: true,
            start_with_windows: false,
            low_battery_notifications_enabled: true,
            low_battery_threshold: 20,
            full_charge_notification_enabled: true,
            global_hotkeys_enabled: true,
            monitor_physical_mic_mute: true,
            hotkeys: HotkeyBindingsConfig::default(),
            poll_interval_seconds: 30,
            auto_append_csv_log: true,
            preferred_output_device_id: String::new(),
            preferred_input_device_id: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioDeviceSnapshot {
    pub output_available: bool,
    pub output_device_name: String,
    pub output_device_id: String,
    pub output_volume_percent: i32,
    pub output_muted: bool,
    pub live_output_level: f64,
    pub is_barracuda_output: bool,
    pub input_available: bool,
    pub input_device_name: String,
    pub input_device_id: String,
    pub input_volume_percent: i32,
    pub input_muted: bool,
    pub hardware_mic_muted: bool,
    pub live_mic_level: f64,
    pub is_barracuda_input: bool,
}

impl Default for AudioDeviceSnapshot {
    fn default() -> Self {
        Self {
            output_available: false,
            output_device_name: "Razer Barracuda X Bulunamadı".into(),
            output_device_id: String::new(),
            output_volume_percent: 0,
            output_muted: false,
            live_output_level: 0.0,
            is_barracuda_output: false,
            input_available: false,
            input_device_name: "Mikrofon Bulunamadı".into(),
            input_device_id: String::new(),
            input_volume_percent: 0,
            input_muted: false,
            hardware_mic_muted: false,
            live_mic_level: 0.0,
            is_barracuda_input: false,
        }
    }
}

impl AudioDeviceSnapshot {
    pub fn effective_mic_muted(&self) -> bool {
        self.input_muted || self.hardware_mic_muted
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioEndpointItem {
    pub id: String,
    pub name: String,
    pub is_barracuda: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    MicMute,
    OutputMute,
    VolumeUp,
    VolumeDown,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 4] = [
        HotkeyAction::MicMute,
        HotkeyAction::OutputMute,
        HotkeyAction::VolumeUp,
        HotkeyAction::VolumeDown,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HotkeyAction::MicMute => "Mikrofonu Sessize Al",
            HotkeyAction::OutputMute => "Çıkış Sesini Sessize Al",
            HotkeyAction::VolumeUp => "Sesi Artır (+5%)",
            HotkeyAction::VolumeDown => "Sesi Azalt (-5%)",
        }
    }
}

pub fn get_binding(cfg: &HotkeyBindingsConfig, action: HotkeyAction) -> &HotkeyBinding {
    match action {
        HotkeyAction::MicMute => &cfg.mic_mute,
        HotkeyAction::OutputMute => &cfg.output_mute,
        HotkeyAction::VolumeUp => &cfg.volume_up,
        HotkeyAction::VolumeDown => &cfg.volume_down,
    }
}

pub fn set_binding(cfg: &mut HotkeyBindingsConfig, action: HotkeyAction, binding: HotkeyBinding) {
    match action {
        HotkeyAction::MicMute => cfg.mic_mute = binding,
        HotkeyAction::OutputMute => cfg.output_mute = binding,
        HotkeyAction::VolumeUp => cfg.volume_up = binding,
        HotkeyAction::VolumeDown => cfg.volume_down = binding,
    }
}

pub mod mods {
    pub const ALT: u32 = 0x0001;
    pub const CONTROL: u32 = 0x0002;
    pub const SHIFT: u32 = 0x0004;
    pub const WIN: u32 = 0x0008;
}

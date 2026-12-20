use crate::model::{AudioDeviceSnapshot, HeadsetState, HotkeyAction};

#[derive(Clone, Debug, Default)]
pub struct UpdateResult {
    pub available: bool,
    pub current: String,
    pub latest: String,
    pub summary: String,
    pub source: String,
    pub error: Option<String>,
    pub download_url: Option<String>,
    pub fallback_ref: Option<String>,
}

#[derive(Clone, Debug)]
pub enum AppEvent {
    Headset(HeadsetState),
    BatteryEvent {
        percent: i32,
        is_charging: bool,
        event_type: String,
        millivolts: Option<i32>,
    },
    Audio(AudioDeviceSnapshot),
    Levels {
        hw_muted: bool,
        mic: f64,
        out: f64,
    },
    Hotkey(HotkeyAction),
    RecordingMods(u32),
    RecordingDone {
        modifiers: u32,
        vk: u32,
        display: String,
    },
    RecordingCancelled,
    TrayShow,
    TrayRefresh,
    TrayExit,
    TrayToggleOutputMute,
    TrayToggleMicMute,
    TrayEqPreset(u8),
    DeviceChanged,
    UpdateCheck(UpdateResult),
    UpdateProgress(i32, String),
    UpdateDone(Result<String, String>),
    Footer(String),
}

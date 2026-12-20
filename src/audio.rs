use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use windows::core::{GUID, PWSTR};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eCapture, eMultimedia, eRender, EDataFlow, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};

use crate::events::AppEvent;
use crate::model::{AudioDeviceSnapshot, AudioEndpointItem};

const EVENT_CONTEXT_GUID: GUID = GUID::from_u128(0xd31a5e8a_4b8f_42b1_95d4_7345a91d0550);
const PKEY_FMTID: GUID = GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0);

pub enum AudioCmd {
    SetOutputVolume(i32),
    StepOutputVolume(i32),
    SetOutputMute(bool),
    ToggleOutputMute,
    SetInputVolume(i32),
    ToggleInputMute,
    SetInputMute(bool),
    Rebind,
    SetPreferred { out_id: String, in_id: String },
    ListEndpoints { is_capture: bool, reply: Sender<Vec<AudioEndpointItem>> },
    UpdateContext {
        enabled: bool,
        headset_online: bool,
        software_muted: bool,
        input_volume: i32,
        input_device_id: String,
        output_device_id: String,
    },
    SyncReply { reply: Sender<AudioDeviceSnapshot> },
    Shutdown,
}

struct BoundEndpoint {
    volume: IAudioEndpointVolume,
    id: String,
    name: String,
    is_barracuda: bool,
}

struct Core {
    enumerator: Option<IMMDeviceEnumerator>,
    output: Option<BoundEndpoint>,
    input: Option<BoundEndpoint>,
    preferred_output_id: String,
    preferred_input_id: String,
}

fn is_barracuda_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("barracuda x") || lower.contains("razer barracuda")
}

unsafe fn pwstr_to_string_and_free(pw: PWSTR) -> String {
    let s = pw.to_string().unwrap_or_default();
    CoTaskMemFree(Some(pw.0 as *const _));
    s
}

unsafe fn read_device_name(dev: &IMMDevice) -> String {
    let Ok(store) = dev.OpenPropertyStore(STGM_READ) else {
        return "Bilinmeyen Ses Cihazı".into();
    };
    for pid in [14u32, 2u32] {
        let key = PROPERTYKEY { fmtid: PKEY_FMTID, pid };
        if let Ok(pv) = store.GetValue(&key) {
            let val = pv.to_string();
            if !val.trim().is_empty() {
                return val;
            }
        }
    }
    "Ses Cihazı".into()
}

unsafe fn device_id(dev: &IMMDevice) -> String {
    match dev.GetId() {
        Ok(pw) => pwstr_to_string_and_free(pw),
        Err(_) => String::new(),
    }
}

impl Core {
    fn new() -> Self {
        let enumerator = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
        };
        let mut core = Self {
            enumerator,
            output: None,
            input: None,
            preferred_output_id: String::new(),
            preferred_input_id: String::new(),
        };
        core.rebind();
        core
    }

    fn rebind(&mut self) {
        self.output = None;
        self.input = None;
        let Some(enumerator) = self.enumerator.clone() else {
            return;
        };
        self.output = Self::bind_flow(&enumerator, eRender, &self.preferred_output_id);
        self.input = Self::bind_flow(&enumerator, eCapture, &self.preferred_input_id);
    }

    fn bind_flow(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, preferred_id: &str) -> Option<BoundEndpoint> {
        unsafe {
            let mut selected: Option<IMMDevice> = None;
            let mut selected_id = String::new();
            let mut selected_name = String::new();
            let mut selected_is_barracuda = false;

            if let Ok(col) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) {
                if let Ok(count) = col.GetCount() {
                    let mut preferred_match: Option<IMMDevice> = None;
                    let mut preferred_name = String::new();
                    let mut barracuda_match: Option<IMMDevice> = None;
                    let mut barracuda_name = String::new();
                    let mut barracuda_id = String::new();

                    for i in 0..count {
                        let Ok(dev) = col.Item(i) else { continue };
                        let id = device_id(&dev);
                        let name = read_device_name(&dev);

                        if !preferred_id.is_empty() && id.eq_ignore_ascii_case(preferred_id) {
                            preferred_match = Some(dev);
                            preferred_name = name;
                            continue;
                        }
                        if barracuda_match.is_none() && is_barracuda_name(&name) {
                            barracuda_match = Some(dev);
                            barracuda_name = name;
                            barracuda_id = id;
                        }
                    }

                    if let Some(dev) = preferred_match {
                        selected_id = preferred_id.to_string();
                        selected_name = preferred_name;
                        selected_is_barracuda = is_barracuda_name(&selected_name);
                        selected = Some(dev);
                    } else if let Some(dev) = barracuda_match {
                        selected_id = barracuda_id;
                        selected_name = barracuda_name;
                        selected_is_barracuda = true;
                        selected = Some(dev);
                    }
                }
            }

            if selected.is_none() {
                if let Ok(def_dev) = enumerator.GetDefaultAudioEndpoint(flow, eMultimedia) {
                    selected_id = device_id(&def_dev);
                    selected_name = read_device_name(&def_dev);
                    selected_is_barracuda = is_barracuda_name(&selected_name);
                    selected = Some(def_dev);
                }
            }

            let dev = selected?;
            let volume: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            Some(BoundEndpoint {
                volume,
                id: selected_id,
                name: if selected_name.trim().is_empty() {
                    "Ses Cihazı".into()
                } else {
                    selected_name
                },
                is_barracuda: selected_is_barracuda,
            })
        }
    }

    fn list_endpoints(&self, is_capture: bool) -> Vec<AudioEndpointItem> {
        let mut list = Vec::new();
        let Some(enumerator) = &self.enumerator else {
            return list;
        };
        unsafe {
            let flow = if is_capture { eCapture } else { eRender };
            let Ok(col) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
                return list;
            };
            let Ok(count) = col.GetCount() else {
                return list;
            };
            for i in 0..count {
                let Ok(dev) = col.Item(i) else { continue };
                let id = device_id(&dev);
                let name = read_device_name(&dev);
                let is_barracuda = is_barracuda_name(&name);
                list.push(AudioEndpointItem { id, name, is_barracuda });
            }
        }
        list.sort_by(|a, b| {
            b.is_barracuda
                .cmp(&a.is_barracuda)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        list
    }

    fn snapshot(&self) -> AudioDeviceSnapshot {
        let mut snap = AudioDeviceSnapshot::default();
        if let Some(out) = &self.output {
            snap.output_available = true;
            snap.output_device_name = out.name.clone();
            snap.output_device_id = out.id.clone();
            snap.is_barracuda_output = out.is_barracuda;
            unsafe {
                if let Ok(v) = out.volume.GetMasterVolumeLevelScalar() {
                    snap.output_volume_percent = ((v * 100.0).round() as i32).clamp(0, 100);
                }
                if let Ok(m) = out.volume.GetMute() {
                    snap.output_muted = m.as_bool();
                }
            }
        }
        if let Some(inp) = &self.input {
            snap.input_available = true;
            snap.input_device_name = inp.name.clone();
            snap.input_device_id = inp.id.clone();
            snap.is_barracuda_input = inp.is_barracuda;
            unsafe {
                if let Ok(v) = inp.volume.GetMasterVolumeLevelScalar() {
                    snap.input_volume_percent = ((v * 100.0).round() as i32).clamp(0, 100);
                }
                if let Ok(m) = inp.volume.GetMute() {
                    snap.input_muted = m.as_bool();
                }
            }
        }
        snap
    }

    fn set_output_volume(&self, percent: i32, auto_unmute: bool) {
        let pct = percent.clamp(0, 100);
        if let Some(out) = &self.output {
            unsafe {
                let _ = out.volume.SetMasterVolumeLevelScalar(pct as f32 / 100.0, &EVENT_CONTEXT_GUID);
                if auto_unmute && pct > 0 {
                    if let Ok(m) = out.volume.GetMute() {
                        if m.as_bool() {
                            let _ = out.volume.SetMute(false, &EVENT_CONTEXT_GUID);
                        }
                    }
                }
            }
        }
    }

    fn toggle_output_mute(&self) -> bool {
        let Some(out) = &self.output else { return false };
        unsafe {
            if let Ok(cur) = out.volume.GetMute() {
                let next = !cur.as_bool();
                let _ = out.volume.SetMute(next, &EVENT_CONTEXT_GUID);
                next
            } else {
                false
            }
        }
    }

    fn set_output_mute(&self, mute: bool) {
        if let Some(out) = &self.output {
            unsafe {
                let _ = out.volume.SetMute(mute, &EVENT_CONTEXT_GUID);
            }
        }
    }

    fn set_input_volume(&self, percent: i32) {
        let pct = percent.clamp(0, 100);
        if let Some(inp) = &self.input {
            unsafe {
                let _ = inp.volume.SetMasterVolumeLevelScalar(pct as f32 / 100.0, &EVENT_CONTEXT_GUID);
            }
        }
    }

    fn toggle_input_mute(&mut self) -> bool {
        if self.input.is_none() {
            if let Some(enumerator) = self.enumerator.clone() {
                self.input = Self::bind_flow(&enumerator, eCapture, &self.preferred_input_id);
            }
        }
        let Some(inp) = &self.input else { return false };
        unsafe {
            if let Ok(cur) = inp.volume.GetMute() {
                let next = !cur.as_bool();
                let _ = inp.volume.SetMute(next, &EVENT_CONTEXT_GUID);
                inp.volume.GetMute().map(|m| m.as_bool()).unwrap_or(next)
            } else {
                false
            }
        }
    }

    fn set_input_mute(&self, mute: bool) {
        if let Some(inp) = &self.input {
            unsafe {
                let _ = inp.volume.SetMute(mute, &EVENT_CONTEXT_GUID);
            }
        }
    }
}

struct MeterState {
    enumerator: Option<IMMDeviceEnumerator>,
    input_meter: Option<IAudioMeterInformation>,
    output_meter: Option<IAudioMeterInformation>,
    bound_input_id: String,
    bound_output_id: String,
    target_input_id: String,
    target_output_id: String,
    enabled: bool,
    headset_online: bool,
    software_mic_muted: bool,
    input_volume: i32,
    hardware_muted: bool,
    live_mic_level: f64,
    live_output_level: f64,
    has_observed_mic_signal: bool,
    consecutive_zero_ticks: i32,
}

impl MeterState {
    fn new() -> Self {
        let enumerator = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
        };
        Self {
            enumerator,
            input_meter: None,
            output_meter: None,
            bound_input_id: String::new(),
            bound_output_id: String::new(),
            target_input_id: String::new(),
            target_output_id: String::new(),
            enabled: true,
            headset_online: false,
            software_mic_muted: false,
            input_volume: 100,
            hardware_muted: false,
            live_mic_level: 0.0,
            live_output_level: 0.0,
            has_observed_mic_signal: false,
            consecutive_zero_ticks: 0,
        }
    }

    fn activate_meter(&self, device_id: &str) -> Option<IAudioMeterInformation> {
        let enumerator = self.enumerator.as_ref()?;
        if device_id.is_empty() {
            return None;
        }
        unsafe {
            let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
            let dev = enumerator.GetDevice(windows::core::PCWSTR(wide.as_ptr())).ok()?;
            dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok()
        }
    }

    fn ensure_bound(&mut self) {
        if self.enumerator.is_none() {
            return;
        }
        if !self.bound_input_id.eq_ignore_ascii_case(&self.target_input_id) {
            self.input_meter = None;
            self.has_observed_mic_signal = false;
            self.consecutive_zero_ticks = 0;
            if !self.target_input_id.is_empty() {
                self.input_meter = self.activate_meter(&self.target_input_id);
                self.bound_input_id = self.target_input_id.clone();
            } else {
                self.bound_input_id.clear();
            }
        }
        if !self.bound_output_id.eq_ignore_ascii_case(&self.target_output_id) {
            self.output_meter = None;
            if !self.target_output_id.is_empty() {
                self.output_meter = self.activate_meter(&self.target_output_id);
                self.bound_output_id = self.target_output_id.clone();
            } else {
                self.bound_output_id.clear();
            }
        }
    }

    fn normalize_peak(peak: f32, sensitivity: f64) -> f64 {
        if peak <= 0.00005 {
            return 0.0;
        }
        let scaled = ((peak as f64) * sensitivity).clamp(0.0, 1.0);
        scaled.powf(0.55).clamp(0.0, 1.0)
    }

    fn reset_if_inactive(&mut self) -> Option<(bool, f64, f64)> {
        if !self.enabled || !self.headset_online || self.software_mic_muted || self.input_volume <= 0 {
            self.consecutive_zero_ticks = 0;
            let changed = self.hardware_muted || self.live_mic_level > 0.001;
            self.hardware_muted = false;
            self.live_mic_level = 0.0;
            if changed {
                return Some((false, 0.0, self.live_output_level));
            }
        }
        None
    }
}

fn run_meter_tick(meter: &mut MeterState) -> Option<(bool, f64, f64)> {
    if let Some(level) = meter.reset_if_inactive() {
        let _ = level;
    }
    meter.ensure_bound();

    let mut out_level = 0.0;
    if let Some(m) = &meter.output_meter {
        match unsafe { m.GetPeakValue() } {
            Ok(peak) => out_level = MeterState::normalize_peak(peak, 1.0),
            Err(_) => {
                meter.output_meter = None;
                meter.bound_output_id.clear();
            }
        }
    }

    let mut mic_level = 0.0;
    let mut next_hw_muted = meter.hardware_muted;

    if meter.enabled
        && meter.headset_online
        && !meter.software_mic_muted
        && meter.input_volume > 0
        && meter.input_meter.is_some()
    {
        let peak_res = unsafe { meter.input_meter.as_ref().unwrap().GetPeakValue() };
        match peak_res {
            Ok(in_peak) => {
                if in_peak > 0.000001 {
                    meter.has_observed_mic_signal = true;
                    meter.consecutive_zero_ticks = 0;
                    next_hw_muted = false;
                    mic_level = MeterState::normalize_peak(in_peak, 2.2);
                } else {
                    if meter.has_observed_mic_signal {
                        meter.consecutive_zero_ticks += 1;
                        if meter.consecutive_zero_ticks >= 4 {
                            next_hw_muted = true;
                        }
                    }
                    mic_level = 0.0;
                }
            }
            Err(_) => {
                meter.input_meter = None;
                meter.bound_input_id.clear();
            }
        }
    } else {
        meter.consecutive_zero_ticks = 0;
        next_hw_muted = false;
        mic_level = 0.0;
    }

    let hw_changed = next_hw_muted != meter.hardware_muted;
    let mic_changed = (mic_level - meter.live_mic_level).abs() >= 0.015
        || (mic_level == 0.0 && meter.live_mic_level > 0.0);
    let out_changed = (out_level - meter.live_output_level).abs() >= 0.015
        || (out_level == 0.0 && meter.live_output_level > 0.0);

    meter.hardware_muted = next_hw_muted;
    meter.live_mic_level = mic_level;
    meter.live_output_level = out_level;

    if hw_changed || mic_changed || out_changed {
        Some((next_hw_muted, mic_level, out_level))
    } else {
        None
    }
}

fn run_worker(event_tx: Sender<AppEvent>, cmd_rx: Receiver<AudioCmd>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut core = Core::new();
    let mut meter = MeterState::new();
    let mut pending_rebind = false;
    let mut pending_rebind_at: Option<std::time::Instant> = None;
    let mut tick_count: u32 = 0;
    let mut last_core_snapshot = core.snapshot();
    let _ = event_tx.send(AppEvent::Audio(last_core_snapshot.clone()));

    loop {
        // Handle commands that are ready (non-blocking) or wait up to 120 ms.
        let mut cmds: Vec<AudioCmd> = Vec::new();
        match cmd_rx.recv_timeout(Duration::from_millis(120)) {
            Ok(c) => cmds.push(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(c) = cmd_rx.try_recv() {
            cmds.push(c);
        }

        let mut shutdown = false;
        for cmd in cmds {
            match cmd {
                AudioCmd::SetOutputVolume(v) => {
                    core.set_output_volume(v, true);
                }
                AudioCmd::StepOutputVolume(delta) => {
                    let snap = core.snapshot();
                    if snap.output_available {
                        core.set_output_volume(snap.output_volume_percent + delta, delta > 0);
                    }
                }
                AudioCmd::SetOutputMute(m) => core.set_output_mute(m),
                AudioCmd::ToggleOutputMute => {
                    core.toggle_output_mute();
                }
                AudioCmd::SetInputVolume(v) => core.set_input_volume(v),
                AudioCmd::ToggleInputMute => {
                    core.toggle_input_mute();
                }
                AudioCmd::SetInputMute(m) => core.set_input_mute(m),
                AudioCmd::Rebind => pending_rebind = true,
                AudioCmd::SetPreferred { out_id, in_id } => {
                    core.preferred_output_id = out_id;
                    core.preferred_input_id = in_id;
                    pending_rebind = true;
                }
                AudioCmd::ListEndpoints { is_capture, reply } => {
                    let items = core.list_endpoints(is_capture);
                    let _ = reply.send(items);
                }
                AudioCmd::SyncReply { reply } => {
                    let mut s = core.snapshot();
                    s.hardware_mic_muted = meter.hardware_muted;
                    s.live_mic_level = meter.live_mic_level;
                    s.live_output_level = meter.live_output_level;
                    let _ = reply.send(s);
                }
                AudioCmd::UpdateContext {
                    enabled,
                    headset_online,
                    software_muted,
                    input_volume,
                    input_device_id,
                    output_device_id,
                } => {
                    meter.enabled = enabled;
                    meter.headset_online = headset_online;
                    meter.software_mic_muted = software_muted;
                    meter.input_volume = input_volume;
                    meter.target_input_id = input_device_id;
                    meter.target_output_id = output_device_id;
                    if let Some(level) = meter.reset_if_inactive() {
                        let _ = event_tx.send(AppEvent::Levels {
                            hw_muted: level.0,
                            mic: level.1,
                            out: level.2,
                        });
                    }
                }
                AudioCmd::Shutdown => {
                    shutdown = true;
                }
            }
        }
        if shutdown {
            break;
        }

        tick_count = tick_count.wrapping_add(1);
        if tick_count % 25 == 0 {
            pending_rebind = true;
        }
        if pending_rebind {
            pending_rebind = false;
            pending_rebind_at = Some(std::time::Instant::now() + Duration::from_millis(150));
        }
        if let Some(t) = pending_rebind_at {
            if std::time::Instant::now() >= t {
                pending_rebind_at = None;
                core.rebind();
            }
        }

        let snap = core.snapshot();
        if snap != last_core_snapshot {
            last_core_snapshot = snap.clone();
            let _ = event_tx.send(AppEvent::Audio(snap));
        }

        if let Some((hw, mic, out)) = run_meter_tick(&mut meter) {
            let _ = event_tx.send(AppEvent::Levels { hw_muted: hw, mic, out });
        }
    }

    unsafe {
        CoUninitialize();
    }
}

pub fn spawn(event_tx: Sender<AppEvent>) -> Sender<AudioCmd> {
    let (cmd_tx, cmd_rx) = channel();
    std::thread::Builder::new()
        .name("audio-worker".into())
        .spawn(move || run_worker(event_tx, cmd_rx))
        .ok();
    cmd_tx
}

/// Synchronous snapshot used by the --probe CLI.
pub fn probe_snapshot() -> AudioDeviceSnapshot {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let core = Core::new();
    let snap = core.snapshot();
    unsafe {
        CoUninitialize();
    }
    snap
}

#[allow(dead_code)]
fn _assert_types(_: Option<&IPropertyStore>) {}

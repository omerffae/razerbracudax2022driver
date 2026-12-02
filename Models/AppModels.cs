using System;
using System.Collections.Generic;
using System.Text.Json.Serialization;

namespace RazerBarracudaXDriver.Models;

public enum ConnectionStatus
{
    DongleNotFound,
    UnsupportedDongle,
    DisconnectedOrOff,
    Sleeping,
    Connected,
    Charging
}

public enum EqPresetId : byte
{
    Flat = 0x00,
    Game = 0x07,
    Music = 0x08,
    Movie = 0x09,
    Custom = 0xFF
}

public sealed class HeadsetState
{
    public ConnectionStatus ConnectionStatus { get; set; } = ConnectionStatus.DongleNotFound;
    public int? BatteryPercent { get; set; }
    public bool IsCharging { get; set; }
    public int? Millivolts { get; set; }
    public string FirmwareVersion { get; set; } = "--";
    public string DongleDescription { get; set; } = "USB Alıcı Algılanmadı";
    public ushort? DonglePid { get; set; }
    public EqPresetId EqPreset { get; set; } = EqPresetId.Flat;
    public int[] CustomEqBands { get; set; } = [5, 5, 5, 5, 5, 5, 5, 5, 5, 5];
    public int StandbyMinutes { get; set; } = 15;
    public bool GamingMode { get; set; }
    public bool DoNotDisturb { get; set; }
    public DateTime? LastSeenUtc { get; set; }
    public DateTime? ConnectedSinceUtc { get; set; }
    public string? StatusMessage { get; set; }

    public HeadsetState Clone() => new()
    {
        ConnectionStatus = ConnectionStatus,
        BatteryPercent = BatteryPercent,
        IsCharging = IsCharging,
        Millivolts = Millivolts,
        FirmwareVersion = FirmwareVersion,
        DongleDescription = DongleDescription,
        DonglePid = DonglePid,
        EqPreset = EqPreset,
        CustomEqBands = (int[])CustomEqBands.Clone(),
        StandbyMinutes = StandbyMinutes,
        GamingMode = GamingMode,
        DoNotDisturb = DoNotDisturb,
        LastSeenUtc = LastSeenUtc,
        ConnectedSinceUtc = ConnectedSinceUtc,
        StatusMessage = StatusMessage
    };
}

public sealed class CustomEqProfile
{
    public string Name { get; set; } = string.Empty;
    public int[] Bands { get; set; } = [5, 5, 5, 5, 5, 5, 5, 5, 5, 5];
    public bool IsBuiltIn { get; set; }
    public DateTime UpdatedAt { get; set; } = DateTime.Now;
}

public sealed class BatteryHistoryEntry
{
    public DateTime Timestamp { get; set; }
    public int BatteryPercent { get; set; }
    public bool IsCharging { get; set; }
    public string EventType { get; set; } = "Okuma"; // Okuma, Şarj Başladı, Şarj Bitti, Bağlandı, Uyku, Bağlantı Kesildi
    public int? Millivolts { get; set; }

    [JsonIgnore]
    public string FormattedTime => Timestamp.ToLocalTime().ToString("dd.MM.yyyy HH:mm:ss");

    [JsonIgnore]
    public string ChargingText => IsCharging ? "Şarj Oluyor" : "Pilde";
}

public sealed class HotkeyBinding
{
    public uint Modifiers { get; set; } // 1=Alt, 2=Ctrl, 4=Shift, 8=Win
    public uint VirtualKey { get; set; } // 0 = atanmamış
    public string DisplayText { get; set; } = "Atanmadı";

    [JsonIgnore]
    public bool IsAssigned => VirtualKey != 0;

    public HotkeyBinding Clone() => new()
    {
        Modifiers = Modifiers,
        VirtualKey = VirtualKey,
        DisplayText = DisplayText
    };
}

public sealed class HotkeyBindingsConfig
{
    public HotkeyBinding MicMute { get; set; } = new() { Modifiers = 3, VirtualKey = 0x4D, DisplayText = "Ctrl + Alt + M" };
    public HotkeyBinding OutputMute { get; set; } = new() { Modifiers = 3, VirtualKey = 0x53, DisplayText = "Ctrl + Alt + S" };
    public HotkeyBinding VolumeUp { get; set; } = new() { Modifiers = 3, VirtualKey = 0x26, DisplayText = "Ctrl + Alt + Up" };
    public HotkeyBinding VolumeDown { get; set; } = new() { Modifiers = 3, VirtualKey = 0x28, DisplayText = "Ctrl + Alt + Down" };

    public static HotkeyBindingsConfig CreateDefault() => new();
}

public sealed class AppSettings
{
    public string ThemeName { get; set; } = "RazerDark"; // "RazerDark" | "Ceren"
    public bool MinimizeToTrayOnClose { get; set; } = true;
    public bool StartWithWindows { get; set; } = false;
    public bool LowBatteryNotificationsEnabled { get; set; } = true;
    public int LowBatteryThreshold { get; set; } = 20;
    public bool FullChargeNotificationEnabled { get; set; } = true;
    public bool GlobalHotkeysEnabled { get; set; } = true;
    public bool MonitorPhysicalMicMute { get; set; } = true;
    public HotkeyBindingsConfig Hotkeys { get; set; } = HotkeyBindingsConfig.CreateDefault();
    public int PollIntervalSeconds { get; set; } = 30;
    public bool AutoAppendCsvLog { get; set; } = true;
    public string PreferredOutputDeviceId { get; set; } = string.Empty;
    public string PreferredInputDeviceId { get; set; } = string.Empty;
}

public sealed class AudioDeviceSnapshot
{
    public bool OutputAvailable { get; set; }
    public string OutputDeviceName { get; set; } = "Razer Barracuda X Bulunamadı";
    public string OutputDeviceId { get; set; } = string.Empty;
    public int OutputVolumePercent { get; set; }
    public bool OutputMuted { get; set; }
    public double LiveOutputLevel { get; set; }
    public bool IsBarracudaOutput { get; set; }

    public bool InputAvailable { get; set; }
    public string InputDeviceName { get; set; } = "Mikrofon Bulunamadı";
    public string InputDeviceId { get; set; } = string.Empty;
    public int InputVolumePercent { get; set; }
    public bool InputMuted { get; set; }
    public bool HardwareMicMuted { get; set; }
    public double LiveMicLevel { get; set; }
    public bool IsBarracudaInput { get; set; }

    [JsonIgnore]
    public bool EffectiveMicMuted => InputMuted || HardwareMicMuted;
}

public sealed class AudioEndpointItem
{
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public bool IsBarracuda { get; set; }
    public override string ToString() => Name;
}

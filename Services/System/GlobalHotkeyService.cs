using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Windows.Input;
using RazerBarracudaXDriver.Models;

namespace RazerBarracudaXDriver.Services.Platform;

public enum HotkeyAction
{
    VolumeUp = 9001,
    VolumeDown = 9002,
    OutputMute = 9003,
    MicMute = 9004
}

/// <summary>
/// Kullanıcı tarafından özelleştirilebilen global Windows kısayol tuşları yöneticisi.
/// Oyun veya diğer uygulamalar odaktayken dahi ses artırma/azaltma ve sessize alma komutlarını yakalar.
/// </summary>
public sealed class GlobalHotkeyService : IDisposable
{
    public const int WM_HOTKEY = 0x0312;

    public const uint MOD_ALT = 0x0001;
    public const uint MOD_CONTROL = 0x0002;
    public const uint MOD_SHIFT = 0x0004;
    public const uint MOD_WIN = 0x0008;
    private const uint MOD_NOREPEAT = 0x4000;

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool RegisterHotKey(IntPtr hWnd, int id, uint fsModifiers, uint vk);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnregisterHotKey(IntPtr hWnd, int id);

    private IntPtr _hwnd;
    private bool _enabled;
    private bool _suspendedForRecording;
    private HotkeyBindingsConfig _config = HotkeyBindingsConfig.CreateDefault();
    private readonly HashSet<int> _registeredIds = [];

    public event Action<HotkeyAction>? HotkeyPressed;

    public void Attach(IntPtr hwnd, bool enabled, HotkeyBindingsConfig config)
    {
        _hwnd = hwnd;
        _enabled = enabled;
        _config = config ?? HotkeyBindingsConfig.CreateDefault();
        ApplyRegistrations();
    }

    public List<HotkeyAction> UpdateBindings(bool enabled, HotkeyBindingsConfig config)
    {
        _enabled = enabled;
        _config = config ?? HotkeyBindingsConfig.CreateDefault();
        return ApplyRegistrations();
    }

    public void SetSuspendedForRecording(bool suspended)
    {
        if (_suspendedForRecording == suspended) return;
        _suspendedForRecording = suspended;
        ApplyRegistrations();
    }

    public bool ProcessWindowMessage(int msg, IntPtr wParam)
    {
        if (msg != WM_HOTKEY || _suspendedForRecording) return false;
        int id = wParam.ToInt32();
        if (Enum.IsDefined(typeof(HotkeyAction), id))
        {
            HotkeyPressed?.Invoke((HotkeyAction)id);
            return true;
        }
        return false;
    }

    public static HotkeyBinding GetBinding(HotkeyBindingsConfig cfg, HotkeyAction action) => action switch
    {
        HotkeyAction.MicMute => cfg.MicMute,
        HotkeyAction.OutputMute => cfg.OutputMute,
        HotkeyAction.VolumeUp => cfg.VolumeUp,
        HotkeyAction.VolumeDown => cfg.VolumeDown,
        _ => cfg.MicMute
    };

    public static void SetBinding(HotkeyBindingsConfig cfg, HotkeyAction action, HotkeyBinding binding)
    {
        switch (action)
        {
            case HotkeyAction.MicMute: cfg.MicMute = binding; break;
            case HotkeyAction.OutputMute: cfg.OutputMute = binding; break;
            case HotkeyAction.VolumeUp: cfg.VolumeUp = binding; break;
            case HotkeyAction.VolumeDown: cfg.VolumeDown = binding; break;
        }
    }

    public static uint ToWin32Modifiers(ModifierKeys mods)
    {
        uint flags = 0;
        if (mods.HasFlag(ModifierKeys.Control)) flags |= MOD_CONTROL;
        if (mods.HasFlag(ModifierKeys.Alt)) flags |= MOD_ALT;
        if (mods.HasFlag(ModifierKeys.Shift)) flags |= MOD_SHIFT;
        if (mods.HasFlag(ModifierKeys.Windows)) flags |= MOD_WIN;
        return flags;
    }

    public static string FormatModifiersPrefix(uint mods)
    {
        var parts = new List<string>(4);
        if ((mods & MOD_CONTROL) != 0) parts.Add("Ctrl");
        if ((mods & MOD_ALT) != 0) parts.Add("Alt");
        if ((mods & MOD_SHIFT) != 0) parts.Add("Shift");
        if ((mods & MOD_WIN) != 0) parts.Add("Win");
        return string.Join(" + ", parts);
    }

    public static string FormatBinding(uint mods, Key key)
    {
        string prefix = FormatModifiersPrefix(mods);
        string keyName = FormatKeyName(key);
        return string.IsNullOrEmpty(prefix) ? keyName : $"{prefix} + {keyName}";
    }

    public static bool IsModifierKey(Key key) => key is
        Key.LeftCtrl or Key.RightCtrl or
        Key.LeftAlt or Key.RightAlt or
        Key.LeftShift or Key.RightShift or
        Key.LWin or Key.RWin or
        Key.System;

    private static string FormatKeyName(Key key) => key switch
    {
        Key.Up => "Yukarı",
        Key.Down => "Aşağı",
        Key.Left => "Sol",
        Key.Right => "Sağ",
        Key.Add => "Num +",
        Key.Subtract => "Num -",
        Key.Multiply => "Num *",
        Key.Divide => "Num /",
        Key.OemPlus => "+",
        Key.OemMinus => "-",
        Key.Space => "Space",
        Key.Return => "Enter",
        Key.Back => "Backspace",
        Key.PageUp => "PageUp",
        Key.PageDown => "PageDown",
        >= Key.D0 and <= Key.D9 => ((int)(key - Key.D0)).ToString(),
        >= Key.NumPad0 and <= Key.NumPad9 => $"Num {(int)(key - Key.NumPad0)}",
        _ => key.ToString()
    };

    private List<HotkeyAction> ApplyRegistrations()
    {
        var failed = new List<HotkeyAction>();
        UnregisterAll();
        if (_hwnd == IntPtr.Zero || !_enabled || _suspendedForRecording)
            return failed;

        HotkeyAction[] actions = [HotkeyAction.MicMute, HotkeyAction.OutputMute, HotkeyAction.VolumeUp, HotkeyAction.VolumeDown];
        foreach (var action in actions)
        {
            HotkeyBinding b = GetBinding(_config, action);
            if (!b.IsAssigned) continue;

            // Volume Up / Down basılı tutulduğunda tekrar edebilsin, Mute tuşları MOD_NOREPEAT kullansın
            uint flags = b.Modifiers;
            if (action is HotkeyAction.MicMute or HotkeyAction.OutputMute)
                flags |= MOD_NOREPEAT;

            if (RegisterHotKey(_hwnd, (int)action, flags, b.VirtualKey))
                _registeredIds.Add((int)action);
            else
                failed.Add(action);
        }

        return failed;
    }

    private void UnregisterAll()
    {
        if (_hwnd == IntPtr.Zero) return;
        foreach (int id in _registeredIds)
            UnregisterHotKey(_hwnd, id);
        _registeredIds.Clear();
    }

    public void Dispose() => UnregisterAll();
}

using System;
using System.Collections.Generic;
using System.Diagnostics;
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
/// Win32 WH_KEYBOARD_LL (düşük seviyeli global klavye kancası) tabanlı kısayol yöneticisi.
/// RegisterHotKey çakışmalarına (error 1409) ve Türkçe Q AltGr çakışmalarına takılmaz;
/// oyunlarda, arka planda ve sistem tepsisinde güvenilir çalışır.
/// Hem eşzamanlı (Ctrl+Alt+M basılı) hem art arda (Ctrl → Alt → M) kombinasyonları destekler.
/// </summary>
public sealed class GlobalHotkeyService : IDisposable
{
    public const uint MOD_ALT = 0x0001;
    public const uint MOD_CONTROL = 0x0002;
    public const uint MOD_SHIFT = 0x0004;
    public const uint MOD_WIN = 0x0008;

    private const int WH_KEYBOARD_LL = 13;
    private const int WM_KEYDOWN = 0x0100;
    private const int WM_KEYUP = 0x0101;
    private const int WM_SYSKEYDOWN = 0x0104;
    private const int WM_SYSKEYUP = 0x0105;

    private const int VK_SHIFT = 0x10;
    private const int VK_CONTROL = 0x11;
    private const int VK_MENU = 0x12;
    private const int VK_LSHIFT = 0xA0;
    private const int VK_RSHIFT = 0xA1;
    private const int VK_LCONTROL = 0xA2;
    private const int VK_RCONTROL = 0xA3;
    private const int VK_LMENU = 0xA4;
    private const int VK_RMENU = 0xA5;
    private const int VK_LWIN = 0x5B;
    private const int VK_RWIN = 0x5C;
    private const int VK_ESCAPE = 0x1B;

    private delegate IntPtr LowLevelKeyboardProc(int nCode, IntPtr wParam, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential)]
    private struct KBDLLHOOKSTRUCT
    {
        public uint vkCode;
        public uint scanCode;
        public uint flags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr SetWindowsHookEx(int idHook, LowLevelKeyboardProc lpfn, IntPtr hMod, uint dwThreadId);

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnhookWindowsHookEx(IntPtr hhk);

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr GetModuleHandle(string? lpModuleName);

    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int vKey);

    private readonly LowLevelKeyboardProc _hookProc;
    private IntPtr _hookHandle = IntPtr.Zero;

    private bool _enabled;
    private bool _isRecording;
    private uint _recordingMods;
    private HotkeyBindingsConfig _config = HotkeyBindingsConfig.CreateDefault();

    // Basılı tutulan mute tuşlarının tekrar tetiklenmesini engellemek için
    private readonly HashSet<uint> _heldTriggerKeys = [];

    // Art arda basılan modifier'lar (ör. Ctrl bırak → Alt bırak → M) için kısa pencere (1.5 sn)
    private uint _recentSequentialMods;
    private long _lastModifierTapMs;

    private bool _disposed;

    public event Action<HotkeyAction>? HotkeyPressed;
    public event Action<uint>? RecordingModifiersChanged;
    public event Action<uint, uint, string>? RecordingCompleted;
    public event Action? RecordingCancelled;

    public bool IsHookActive => _hookHandle != IntPtr.Zero;

    public GlobalHotkeyService()
    {
        _hookProc = HookCallback;
    }

    public void Start(bool enabled, HotkeyBindingsConfig config)
    {
        _enabled = enabled;
        _config = config ?? HotkeyBindingsConfig.CreateDefault();
        EnsureHookInstalled();
    }

    public void UpdateBindings(bool enabled, HotkeyBindingsConfig config)
    {
        _enabled = enabled;
        _config = config ?? HotkeyBindingsConfig.CreateDefault();
        _heldTriggerKeys.Clear();
        _recentSequentialMods = 0;
        EnsureHookInstalled();
    }

    public void BeginRecording()
    {
        EnsureHookInstalled();
        _isRecording = true;
        _recordingMods = 0;
        _heldTriggerKeys.Clear();
    }

    public void CancelRecording()
    {
        _isRecording = false;
        _recordingMods = 0;
    }

    private void EnsureHookInstalled()
    {
        if (_disposed || _hookHandle != IntPtr.Zero) return;
        IntPtr hMod = GetModuleHandle(null);
        _hookHandle = SetWindowsHookEx(WH_KEYBOARD_LL, _hookProc, hMod, 0);
        if (_hookHandle == IntPtr.Zero)
            _hookHandle = SetWindowsHookEx(WH_KEYBOARD_LL, _hookProc, IntPtr.Zero, 0);
    }

    private IntPtr HookCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0)
        {
            int msg = wParam.ToInt32();
            bool isKeyDown = msg is WM_KEYDOWN or WM_SYSKEYDOWN;
            bool isKeyUp = msg is WM_KEYUP or WM_SYSKEYUP;

            if (isKeyDown || isKeyUp)
            {
                var kb = Marshal.PtrToStructure<KBDLLHOOKSTRUCT>(lParam);
                uint vk = kb.vkCode;

                if (isKeyUp)
                {
                    _heldTriggerKeys.Remove(vk);
                    return CallNextHookEx(_hookHandle, nCode, wParam, lParam);
                }

                // Kayıt Modu (Tuş Atama)
                if (_isRecording)
                {
                    if (vk == VK_ESCAPE)
                    {
                        _isRecording = false;
                        _recordingMods = 0;
                        RecordingCancelled?.Invoke();
                        return (IntPtr)1;
                    }

                    uint modBit = VkToModifierBit(vk);
                    if (modBit != 0)
                    {
                        uint live = ReadLiveModifiers() | modBit;
                        _recordingMods |= live;
                        RecordingModifiersChanged?.Invoke(_recordingMods);
                        return (IntPtr)1;
                    }

                    // Ana tuş basıldı -> kaydı tamamla
                    uint finalMods = _recordingMods | ReadLiveModifiers();
                    string display = FormatBindingFromVk(finalMods, vk);
                    _isRecording = false;
                    _recordingMods = 0;
                    _heldTriggerKeys.Add(vk);
                    RecordingCompleted?.Invoke(finalMods, vk, display);
                    return (IntPtr)1;
                }

                // Normal Global Kısayol Dinleme Modu
                if (_enabled)
                {
                    long now = Environment.TickCount64;
                    uint modBit = VkToModifierBit(vk);
                    if (modBit != 0)
                    {
                        if (now - _lastModifierTapMs > 1500)
                            _recentSequentialMods = 0;
                        _recentSequentialMods |= ReadLiveModifiers() | modBit;
                        _lastModifierTapMs = now;
                        return CallNextHookEx(_hookHandle, nCode, wParam, lParam);
                    }

                    uint liveMods = ReadLiveModifiers();
                    uint seqMods = (now - _lastModifierTapMs <= 1500) ? _recentSequentialMods : 0;

                    HotkeyAction? matched = FindMatchingAction(vk, liveMods, seqMods);
                    if (matched.HasValue)
                    {
                        bool isToggleAction = matched.Value is HotkeyAction.MicMute or HotkeyAction.OutputMute;
                        bool alreadyHeld = !_heldTriggerKeys.Add(vk);
                        if (isToggleAction && alreadyHeld)
                            return CallNextHookEx(_hookHandle, nCode, wParam, lParam);

                        _recentSequentialMods = 0;
                        HotkeyPressed?.Invoke(matched.Value);
                    }
                    else
                    {
                        // Eşleşmeyen normal tuş basıldıysa ardışık modifier tamponunu temizle
                        _recentSequentialMods = 0;
                    }
                }
            }
        }

        return CallNextHookEx(_hookHandle, nCode, wParam, lParam);
    }

    private HotkeyAction? FindMatchingAction(uint vk, uint liveMods, uint seqMods)
    {
        HotkeyAction[] actions = [HotkeyAction.MicMute, HotkeyAction.OutputMute, HotkeyAction.VolumeUp, HotkeyAction.VolumeDown];

        // 1. Önce birebir basılı modifier eşleşmesine bak (Ctrl+Alt+M basılı tutularak)
        foreach (var action in actions)
        {
            HotkeyBinding b = GetBinding(_config, action);
            if (b.IsAssigned && b.VirtualKey == vk && b.Modifiers == liveMods)
                return action;
        }

        // 2. Art arda basılan modifier eşleşmesine bak (Ctrl bırak → Alt bırak → M)
        if (seqMods != 0)
        {
            uint combined = liveMods | seqMods;
            foreach (var action in actions)
            {
                HotkeyBinding b = GetBinding(_config, action);
                if (b.IsAssigned && b.VirtualKey == vk && b.Modifiers != 0 && b.Modifiers == combined)
                    return action;
            }
        }

        return null;
    }

    private static uint ReadLiveModifiers()
    {
        uint mods = 0;
        if (IsDown(VK_CONTROL) || IsDown(VK_LCONTROL) || IsDown(VK_RCONTROL)) mods |= MOD_CONTROL;
        if (IsDown(VK_MENU) || IsDown(VK_LMENU) || IsDown(VK_RMENU)) mods |= MOD_ALT;
        if (IsDown(VK_SHIFT) || IsDown(VK_LSHIFT) || IsDown(VK_RSHIFT)) mods |= MOD_SHIFT;
        if (IsDown(VK_LWIN) || IsDown(VK_RWIN)) mods |= MOD_WIN;
        return mods;
    }

    private static bool IsDown(int vk) => (GetAsyncKeyState(vk) & 0x8000) != 0;

    private static uint VkToModifierBit(uint vk) => (int)vk switch
    {
        VK_CONTROL or VK_LCONTROL or VK_RCONTROL => MOD_CONTROL,
        VK_MENU or VK_LMENU or VK_RMENU => MOD_ALT,
        VK_SHIFT or VK_LSHIFT or VK_RSHIFT => MOD_SHIFT,
        VK_LWIN or VK_RWIN => MOD_WIN,
        _ => 0
    };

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

    public static string FormatModifiersPrefix(uint mods)
    {
        var parts = new List<string>(4);
        if ((mods & MOD_CONTROL) != 0) parts.Add("Ctrl");
        if ((mods & MOD_ALT) != 0) parts.Add("Alt");
        if ((mods & MOD_SHIFT) != 0) parts.Add("Shift");
        if ((mods & MOD_WIN) != 0) parts.Add("Win");
        return string.Join(" + ", parts);
    }

    public static string FormatBindingFromVk(uint mods, uint vk)
    {
        Key key = KeyInterop.KeyFromVirtualKey((int)vk);
        string keyName = FormatKeyName(key, vk);
        string prefix = FormatModifiersPrefix(mods);
        return string.IsNullOrEmpty(prefix) ? keyName : $"{prefix} + {keyName}";
    }

    private static string FormatKeyName(Key key, uint vk) => key switch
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
        Key.None => $"VK_{vk:X2}",
        _ => key.ToString()
    };

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        if (_hookHandle != IntPtr.Zero)
        {
            UnhookWindowsHookEx(_hookHandle);
            _hookHandle = IntPtr.Zero;
        }
    }
}

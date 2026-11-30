using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Shapes;
using RazerBarracudaXDriver.Models;
using RazerBarracudaXDriver.Services.Audio;
using RazerBarracudaXDriver.Services.Hid;
using RazerBarracudaXDriver.Services.Platform;
using RazerBarracudaXDriver.Services.Storage;
using Brush = System.Windows.Media.Brush;
using Brushes = System.Windows.Media.Brushes;
using Color = System.Windows.Media.Color;
using Point = System.Windows.Point;
using Size = System.Windows.Size;
using WpfHorizontalAlignment = System.Windows.HorizontalAlignment;

namespace RazerBarracudaXDriver;

public partial class MainWindow : Window
{
    private const int WM_DEVICECHANGE = 0x0219;
    private const int DBT_DEVICEARRIVAL = 0x8000;
    private const int DBT_DEVICEREMOVECOMPLETE = 0x8004;
    private const int DBT_DEVNODES_CHANGED = 0x0007;
    private const int DBT_DEVTYP_DEVICEINTERFACE = 0x00000005;
    private static readonly Guid GUID_DEVINTERFACE_HID = new("4D1E55B2-F16F-11CF-88CB-001111000030");

    [StructLayout(LayoutKind.Sequential)]
    private struct DEV_BROADCAST_DEVICEINTERFACE
    {
        public int dbcc_size;
        public int dbcc_devicetype;
        public int dbcc_reserved;
        public Guid dbcc_classguid;
        public short dbcc_name;
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr RegisterDeviceNotification(IntPtr hRecipient, IntPtr notificationFilter, uint flags);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnregisterDeviceNotification(IntPtr handle);

    private readonly AppDataStorageService _storage;
    private readonly HeadsetService _headsetService;
    private readonly AudioControlService _audioService;
    private readonly PhysicalMicMonitor _physicalMicMonitor;
    private readonly GlobalHotkeyService _hotkeyService;
    private readonly GitHubUpdateService _updateService;
    private readonly TrayIconService _trayService;

    private AppSettings _settings;
    private List<CustomEqProfile> _customProfiles;
    private List<BatteryHistoryEntry> _history;
    private HeadsetState _latestHeadsetState = new();
    private AudioDeviceSnapshot _latestAudioState = new();
    private UpdateCheckResult? _availableUpdate;
    private bool _isUpdating;

    private readonly Slider[] _eqSliders = new Slider[10];
    private readonly TextBlock[] _eqValueLabels = new TextBlock[10];
    private int[] _editingEqBands = [5, 5, 5, 5, 5, 5, 5, 5, 5, 5];

    private int _historyFilterHours = 24;
    private bool _suppressUiEvents;
    private bool _allowRealClose;
    private bool _trayHintShown;
    private bool _hooksInitialized;
    private IntPtr _hidNotifyHandle = IntPtr.Zero;

    // İnteraktif Tuş Atama (Keybind Recorder) durumu
    private HotkeyAction? _recordingAction;
    private uint _recordedSequentialModifiers;

    public MainWindow(bool startMinimized = false)
    {
        _suppressUiEvents = true;

        _storage = new AppDataStorageService();
        _settings = _storage.LoadSettings();
        _settings.Hotkeys ??= HotkeyBindingsConfig.CreateDefault();
        _settings.StartWithWindows = StartupManager.IsAutoStartEnabled();
        ThemeManager.ApplyTheme(_settings.ThemeName);

        InitializeComponent();

        _customProfiles = _storage.LoadEqProfiles();
        _history = _storage.LoadBatteryHistory();

        _headsetService = new HeadsetService { PollIntervalSeconds = _settings.PollIntervalSeconds };
        _audioService = new AudioControlService();
        _audioService.SetPreferredDevices(_settings.PreferredOutputDeviceId, _settings.PreferredInputDeviceId);
        _physicalMicMonitor = new PhysicalMicMonitor();
        _hotkeyService = new GlobalHotkeyService();
        _updateService = new GitHubUpdateService();
        _trayService = new TrayIconService();

        BuildEqSliders();
        InitializeSettingsControls();
        BindEvents();

        _latestAudioState = _audioService.GetSnapshot();
        ApplyThemeControlsUi();
        ApplyHotkeysUi();
        ApplyAudioToUi(_latestAudioState);
        ApplyHeadsetToUi(_latestHeadsetState);
        RefreshHistoryView();
        _suppressUiEvents = false;

        _hotkeyService.Start(_settings.GlobalHotkeysEnabled, _settings.Hotkeys);
        _headsetService.Start();
        _physicalMicMonitor.Start();
        SyncPhysicalMicMonitorContext();
        _ = CheckForUpdatesAsync(silent: true);

        SourceInitialized += (_, _) => EnsureWindowHooks();
        Loaded += (_, _) =>
        {
            RedrawEqCurve();
            RedrawHistoryChart();
        };
        Closing += MainWindow_Closing;

        if (!startMinimized)
            ShowInTaskbar = true;
    }

    public void EnsureHandleInitialized()
    {
        var helper = new WindowInteropHelper(this);
        if (helper.Handle == IntPtr.Zero)
            helper.EnsureHandle();
        EnsureWindowHooks();
    }

    public void RestoreFromTray()
    {
        ShowInTaskbar = true;
        Show();
        if (WindowState == WindowState.Minimized)
            WindowState = WindowState.Normal;
        Activate();
        Topmost = true;
        Topmost = false;
        Focus();
        RedrawEqCurve();
        RedrawHistoryChart();
    }

    private void EnsureWindowHooks()
    {
        if (_hooksInitialized) return;
        IntPtr hwnd = new WindowInteropHelper(this).Handle;
        if (hwnd == IntPtr.Zero) return;

        _hooksInitialized = true;
        HwndSource? source = HwndSource.FromHwnd(hwnd);
        source?.AddHook(WndProc);

        // USB HID tak-çıkar bildirimlerini doğrudan Windows'tan al
        var dbi = new DEV_BROADCAST_DEVICEINTERFACE
        {
            dbcc_size = Marshal.SizeOf<DEV_BROADCAST_DEVICEINTERFACE>(),
            dbcc_devicetype = DBT_DEVTYP_DEVICEINTERFACE,
            dbcc_classguid = GUID_DEVINTERFACE_HID
        };
        IntPtr buffer = Marshal.AllocHGlobal(dbi.dbcc_size);
        try
        {
            Marshal.StructureToPtr(dbi, buffer, false);
            _hidNotifyHandle = RegisterDeviceNotification(hwnd, buffer, 0);
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == WM_DEVICECHANGE)
        {
            int evt = wParam.ToInt32();
            if (evt is DBT_DEVICEARRIVAL or DBT_DEVICEREMOVECOMPLETE or DBT_DEVNODES_CHANGED)
            {
                _headsetService.NotifyUsbTopologyChanged();
                _audioService.RebindEndpoints();
            }
        }

        return IntPtr.Zero;
    }

    private void BindEvents()
    {
        _headsetService.StateChanged += state =>
        {
            Dispatcher.BeginInvoke(() =>
            {
                _latestHeadsetState = state;
                SyncPhysicalMicMonitorContext();
                ApplyHeadsetToUi(state);
                _trayService.UpdateState(state, _latestAudioState, _settings);
            });
        };

        _headsetService.BatteryEventRecorded += (pct, charging, eventType, mv) =>
        {
            var updated = _storage.AppendBatteryEvent(pct, charging, eventType, mv, _settings.AutoAppendCsvLog);
            Dispatcher.BeginInvoke(() =>
            {
                _history = updated;
                RefreshHistoryView();
            });
        };

        _audioService.AudioStateChanged += snap =>
        {
            Dispatcher.BeginInvoke(() =>
            {
                snap.HardwareMicMuted = _physicalMicMonitor.IsHardwareMuted;
                snap.LiveMicLevel = _physicalMicMonitor.LiveLevel;
                _latestAudioState = snap;
                SyncPhysicalMicMonitorContext();
                ApplyAudioToUi(snap);
                _trayService.UpdateState(_latestHeadsetState, snap, _settings);
            });
        };

        _physicalMicMonitor.MicSignalUpdated += (hwMuted, level) =>
        {
            Dispatcher.BeginInvoke(() =>
            {
                bool prevHw = _latestAudioState.HardwareMicMuted;
                _latestAudioState.HardwareMicMuted = hwMuted;
                _latestAudioState.LiveMicLevel = level;
                UpdateMicLiveVisuals(_latestAudioState);
                if (prevHw != hwMuted)
                {
                    _trayService.UpdateState(_latestHeadsetState, _latestAudioState, _settings);
                    SetFooterStatus(hwMuted
                        ? "Kulaklık arkasındaki fiziksel mute tuşundan mikrofon kapatıldı."
                        : "Kulaklık arkasındaki fiziksel mute tuşundan mikrofon açıldı.");
                }
            });
        };

        _hotkeyService.HotkeyPressed += action =>
        {
            Dispatcher.BeginInvoke(() => HandleHotkey(action));
        };

        _hotkeyService.RecordingModifiersChanged += mods =>
        {
            Dispatcher.BeginInvoke(() =>
            {
                _recordedSequentialModifiers = mods;
                ApplyHotkeysUi();
            });
        };

        _hotkeyService.RecordingCompleted += (mods, vk, display) =>
        {
            Dispatcher.BeginInvoke(() => CompleteHotkeyRecording(mods, vk, display));
        };

        _hotkeyService.RecordingCancelled += () =>
        {
            Dispatcher.BeginInvoke(CancelHotkeyRecording);
        };

        _trayService.ShowWindowRequested += () => Dispatcher.BeginInvoke(RestoreFromTray);
        _trayService.RefreshRequested += () => _ = _headsetService.RefreshNowAsync(fullSettings: true);
        _trayService.ToggleOutputMuteRequested += () => Dispatcher.BeginInvoke(() => _audioService.ToggleOutputMute());
        _trayService.ToggleMicMuteRequested += () => Dispatcher.BeginInvoke(() => ToggleMicMuteWithFeedback());
        _trayService.EqPresetSelected += preset => Dispatcher.BeginInvoke(() => _ = ApplyEqPresetWithFeedbackAsync(preset));
        _trayService.ExitRequested += () => Dispatcher.BeginInvoke(ExitApplication);
    }

    private void SyncPhysicalMicMonitorContext()
    {
        bool online = _latestHeadsetState.ConnectionStatus is ConnectionStatus.Connected or ConnectionStatus.Charging;
        _physicalMicMonitor.UpdateContext(
            enabled: _settings.MonitorPhysicalMicMute,
            headsetOnline: online && _latestAudioState.InputAvailable,
            softwareMuted: _latestAudioState.InputMuted,
            inputVolumePercent: _latestAudioState.InputVolumePercent);
    }

    private void ToggleMicMuteWithFeedback()
    {
        bool micMuted = _audioService.ToggleInputMute();
        if (micMuted)
        {
            SetFooterStatus("Mikrofon sessize alındı.");
        }
        else if (_physicalMicMonitor.IsHardwareMuted)
        {
            SetFooterStatus("Yazılım mikrofonu açıldı (Kulaklık arkasındaki fiziksel mute tuşu hâlâ kapalı).");
        }
        else
        {
            SetFooterStatus("Mikrofon açıldı.");
        }
    }

    private void HandleHotkey(HotkeyAction action)
    {
        switch (action)
        {
            case HotkeyAction.VolumeUp:
                _audioService.StepOutputVolume(5);
                SetFooterStatus($"Ses artırıldı: %{_audioService.GetSnapshot().OutputVolumePercent}");
                break;
            case HotkeyAction.VolumeDown:
                _audioService.StepOutputVolume(-5);
                SetFooterStatus($"Ses azaltıldı: %{_audioService.GetSnapshot().OutputVolumePercent}");
                break;
            case HotkeyAction.OutputMute:
                bool outMuted = _audioService.ToggleOutputMute();
                SetFooterStatus(outMuted ? "Çıkış sesi kapatıldı (Sessiz)." : "Çıkış sesi açıldı.");
                break;
            case HotkeyAction.MicMute:
                ToggleMicMuteWithFeedback();
                break;
        }
    }

    // ==================== TEMA YÖNETİMİ (RAZER KOYU & CEREN PEMBE) ====================

    private void ApplyThemeAndRefresh(string themeName)
    {
        ThemeManager.ApplyTheme(themeName);
        _settings.ThemeName = ThemeManager.CurrentTheme;
        _storage.SaveSettings(_settings);

        ApplyThemeControlsUi();
        ApplyHeadsetToUi(_latestHeadsetState);
        ApplyAudioToUi(_latestAudioState);
        ApplyHotkeysUi();
        RedrawEqCurve();
        RedrawHistoryChart();
        _trayService.UpdateState(_latestHeadsetState, _latestAudioState, _settings);

        SetFooterStatus(ThemeManager.IsCeren
            ? "🌸 Ceren Teması (Pembe & Beyaz) etkinleştirildi."
            : "💚 Razer Koyu Tema etkinleştirildi.");
    }

    private void ApplyThemeControlsUi()
    {
        bool isCeren = ThemeManager.IsCeren;
        QuickThemeBtn.Content = isCeren ? "💚 Razer Koyu" : "🌸 Ceren Teması";
        LogoBadgeText.Text = isCeren ? "🌸" : "RX";
        ThemeRazerBtn.IsChecked = !isCeren;
        ThemeCerenBtn.IsChecked = isCeren;

        for (int i = 0; i < 10; i++)
        {
            if (_eqValueLabels[i] == null) continue;
            int offset = _editingEqBands[i] - 5;
            _eqValueLabels[i].Foreground = offset == 0 ? FindBrush("TextSecondaryBrush") : FindBrush("RazerGreenBrush");
        }
    }

    private void QuickThemeToggle_Click(object sender, RoutedEventArgs e)
    {
        string next = ThemeManager.IsCeren ? ThemeManager.RazerDark : ThemeManager.Ceren;
        ApplyThemeAndRefresh(next);
    }

    private void ThemeOption_Click(object sender, RoutedEventArgs e)
    {
        if (sender is ToggleButton btn && btn.Tag is string targetTheme)
            ApplyThemeAndRefresh(targetTheme);
    }

    // ==================== TUŞ ATAMA SİSTEMİ (KEYBIND RECORDER) ====================

    private void StartRecordHotkey_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not System.Windows.Controls.Button btn || btn.Tag is not string tag) return;
        if (!Enum.TryParse<HotkeyAction>(tag, out var action)) return;

        if (_recordingAction == action)
        {
            CancelHotkeyRecording();
            return;
        }

        _recordingAction = action;
        _recordedSequentialModifiers = 0;
        _hotkeyService.BeginRecording();
        ApplyHotkeysUi();
        SetFooterStatus("Tuş kaydı aktif: Kombinasyonunuzu girin (ör. Ctrl + Alt + M). İptal için Esc.");
    }

    private void ClearHotkey_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not System.Windows.Controls.Button btn || btn.Tag is not string tag) return;
        if (!Enum.TryParse<HotkeyAction>(tag, out var action)) return;

        if (_recordingAction == action)
            CancelHotkeyRecording();

        GlobalHotkeyService.SetBinding(_settings.Hotkeys, action, new HotkeyBinding
        {
            Modifiers = 0,
            VirtualKey = 0,
            DisplayText = "Atanmadı"
        });
        SaveAndRegisterHotkeys("Kısayol temizlendi.");
    }

    private void ResetHotkeys_Click(object sender, RoutedEventArgs e)
    {
        CancelHotkeyRecording();
        _settings.Hotkeys = HotkeyBindingsConfig.CreateDefault();
        SaveAndRegisterHotkeys("Tüm kısayol tuşları varsayılanlara sıfırlandı.");
    }

    private void CancelHotkeyRecording()
    {
        if (!_recordingAction.HasValue) return;
        _recordingAction = null;
        _recordedSequentialModifiers = 0;
        _hotkeyService.CancelRecording();
        ApplyHotkeysUi();
        SetFooterStatus("Tuş atama iptal edildi.");
    }

    private void MainWindow_PreviewKeyDown(object sender, System.Windows.Input.KeyEventArgs e)
    {
        if (_recordingAction.HasValue)
            e.Handled = true;
    }

    private void CompleteHotkeyRecording(uint combinedMods, uint vk, string display)
    {
        if (!_recordingAction.HasValue) return;

        HotkeyAction targetAction = _recordingAction.Value;
        var newBinding = new HotkeyBinding
        {
            Modifiers = combinedMods,
            VirtualKey = vk,
            DisplayText = display
        };

        foreach (HotkeyAction other in Enum.GetValues<HotkeyAction>())
        {
            if (other == targetAction) continue;
            var existing = GlobalHotkeyService.GetBinding(_settings.Hotkeys, other);
            if (existing.IsAssigned && existing.Modifiers == newBinding.Modifiers && existing.VirtualKey == newBinding.VirtualKey)
            {
                GlobalHotkeyService.SetBinding(_settings.Hotkeys, other, new HotkeyBinding
                {
                    Modifiers = 0,
                    VirtualKey = 0,
                    DisplayText = "Atanmadı"
                });
            }
        }

        GlobalHotkeyService.SetBinding(_settings.Hotkeys, targetAction, newBinding);

        _recordingAction = null;
        _recordedSequentialModifiers = 0;
        SaveAndRegisterHotkeys($"Yeni kısayol atandı: {display}");
    }

    private void SaveAndRegisterHotkeys(string successMsg)
    {
        _storage.SaveSettings(_settings);
        _hotkeyService.UpdateBindings(_settings.GlobalHotkeysEnabled, _settings.Hotkeys);
        ApplyHotkeysUi();
        SetFooterStatus(successMsg);
    }

    private void ApplyHotkeysUi()
    {
        UpdateHotkeyRow(HotkeyAction.MicMute, KeyMicMuteText, BadgeMicMute, RecordMicMuteBtn, _settings.Hotkeys.MicMute);
        UpdateHotkeyRow(HotkeyAction.OutputMute, KeyOutputMuteText, BadgeOutputMute, RecordOutputMuteBtn, _settings.Hotkeys.OutputMute);
        UpdateHotkeyRow(HotkeyAction.VolumeUp, KeyVolumeUpText, BadgeVolumeUp, RecordVolumeUpBtn, _settings.Hotkeys.VolumeUp);
        UpdateHotkeyRow(HotkeyAction.VolumeDown, KeyVolumeDownText, BadgeVolumeDown, RecordVolumeDownBtn, _settings.Hotkeys.VolumeDown);

        if (!_settings.GlobalHotkeysEnabled)
        {
            HotkeyHintText.Text = "Global kısayollar kapalı (Ayarlar'dan açılabilir)";
        }
        else
        {
            HotkeyHintText.Text =
                $"Kısayollar: Mic [{_settings.Hotkeys.MicMute.DisplayText}] • Sessiz [{_settings.Hotkeys.OutputMute.DisplayText}] • Ses [{_settings.Hotkeys.VolumeUp.DisplayText} / {_settings.Hotkeys.VolumeDown.DisplayText}]";
        }
    }

    private void UpdateHotkeyRow(HotkeyAction action, TextBlock keyText, Border badge, System.Windows.Controls.Button recBtn, HotkeyBinding binding)
    {
        bool isRecording = _recordingAction == action;
        if (isRecording)
        {
            string modPrefix = GlobalHotkeyService.FormatModifiersPrefix(_recordedSequentialModifiers);
            keyText.Text = string.IsNullOrEmpty(modPrefix) ? "Tuşlara basın... (Esc)" : $"{modPrefix} + ...";
            keyText.Foreground = FindBrush("AmberAccentBrush");
            badge.BorderBrush = FindBrush("AmberAccentBrush");
            recBtn.Content = "İptal";
        }
        else
        {
            keyText.Text = binding.IsAssigned ? binding.DisplayText : "Atanmadı";
            keyText.Foreground = binding.IsAssigned ? FindBrush("RazerGreenBrush") : FindBrush("TextMutedBrush");
            badge.BorderBrush = FindBrush("BorderControlBrush");
            recBtn.Content = "Tuş Ata";
        }
    }

    // ==================== BAŞLANGIÇ KONTROLLERİ ====================

    private void BuildEqSliders()
    {
        EqSlidersGrid.Children.Clear();
        for (int i = 0; i < 10; i++)
        {
            int bandIndex = i;
            var col = new StackPanel { HorizontalAlignment = WpfHorizontalAlignment.Center };

            var valText = new TextBlock
            {
                Text = "0",
                FontSize = 11.5,
                FontWeight = FontWeights.Bold,
                Foreground = FindBrush("RazerGreenBrush"),
                HorizontalAlignment = WpfHorizontalAlignment.Center,
                Margin = new Thickness(0, 0, 0, 6)
            };

            var slider = new Slider
            {
                Style = (Style)FindResource("EqVerticalSliderStyle"),
                Value = 5
            };
            slider.ValueChanged += (_, e) =>
            {
                int raw = Math.Clamp((int)Math.Round(e.NewValue), 0, 10);
                _editingEqBands[bandIndex] = raw;
                int offset = raw - 5;
                valText.Text = offset > 0 ? $"+{offset}" : offset.ToString();
                valText.Foreground = offset == 0
                    ? FindBrush("TextSecondaryBrush")
                    : FindBrush("RazerGreenBrush");
                if (!_suppressUiEvents)
                    RedrawEqCurve();
            };

            var freqText = new TextBlock
            {
                Text = BarracudaProtocol.EqBandLabels[i],
                FontSize = 10.5,
                Foreground = FindBrush("TextMutedBrush"),
                HorizontalAlignment = WpfHorizontalAlignment.Center,
                Margin = new Thickness(0, 6, 0, 0)
            };

            col.Children.Add(valText);
            col.Children.Add(slider);
            col.Children.Add(freqText);
            EqSlidersGrid.Children.Add(col);

            _eqSliders[i] = slider;
            _eqValueLabels[i] = valText;
        }
    }

    private void InitializeSettingsControls()
    {
        _suppressUiEvents = true;
        try
        {
            LowBatAlertCheck.IsChecked = _settings.LowBatteryNotificationsEnabled;
            FullChargeAlertCheck.IsChecked = _settings.FullChargeNotificationEnabled;
            StartWithWindowsCheck.IsChecked = _settings.StartWithWindows;
            MinimizeToTrayCheck.IsChecked = _settings.MinimizeToTrayOnClose;
            GlobalHotkeysCheck.IsChecked = _settings.GlobalHotkeysEnabled;
            MonitorPhysicalMicCheck.IsChecked = _settings.MonitorPhysicalMicMute;
            AutoCsvCheck.IsChecked = _settings.AutoAppendCsvLog;
            DiagUpdateStatusText.Text = $"Uygulama Sürümü: v{_updateService.CurrentVersionString} (GitHub kontrol ediliyor...)";

            int[] thresholds = [10, 15, 20, 25, 30];
            LowBatThresholdCombo.ItemsSource = thresholds.Select(t => $"%{t}").ToList();
            int thIdx = Array.IndexOf(thresholds, _settings.LowBatteryThreshold);
            LowBatThresholdCombo.SelectedIndex = thIdx >= 0 ? thIdx : 2;

            int[] intervals = [15, 30, 60, 120];
            PollIntervalCombo.ItemsSource = intervals.Select(s => $"{s} saniye").ToList();
            int intIdx = Array.IndexOf(intervals, _settings.PollIntervalSeconds);
            PollIntervalCombo.SelectedIndex = intIdx >= 0 ? intIdx : 1;

            RefreshCustomProfilesCombo();
            PopulateAudioDeviceCombos();

            DiagDataPathText.Text = $"Veri Klasörü: {_storage.DataDirectory}";
        }
        finally
        {
            _suppressUiEvents = false;
        }
    }

    private void RefreshCustomProfilesCombo()
    {
        CustomProfilesCombo.ItemsSource = null;
        CustomProfilesCombo.ItemsSource = _customProfiles;
    }

    private void PopulateAudioDeviceCombos()
    {
        _suppressUiEvents = true;
        try
        {
            var outputs = new List<AudioEndpointItem>
            {
                new() { Id = "", Name = "Otomatik (Razer Barracuda X)" }
            };
            outputs.AddRange(_audioService.GetActiveEndpoints(isCapture: false));
            OutputDeviceCombo.ItemsSource = outputs;
            OutputDeviceCombo.SelectedItem = outputs.FirstOrDefault(x =>
                string.Equals(x.Id, _settings.PreferredOutputDeviceId, StringComparison.OrdinalIgnoreCase)) ?? outputs[0];

            var inputs = new List<AudioEndpointItem>
            {
                new() { Id = "", Name = "Otomatik (Razer Barracuda X)" }
            };
            inputs.AddRange(_audioService.GetActiveEndpoints(isCapture: true));
            InputDeviceCombo.ItemsSource = inputs;
            InputDeviceCombo.SelectedItem = inputs.FirstOrDefault(x =>
                string.Equals(x.Id, _settings.PreferredInputDeviceId, StringComparison.OrdinalIgnoreCase)) ?? inputs[0];
        }
        finally
        {
            _suppressUiEvents = false;
        }
    }

    // ==================== UI GÜNCELLEME ====================

    private void ApplyHeadsetToUi(HeadsetState state)
    {
        _suppressUiEvents = true;
        try
        {
            bool isOnline = state.ConnectionStatus is ConnectionStatus.Connected or ConnectionStatus.Charging;
            Color accentPrimary = ThemeManager.AccentMediaColor;
            Color chargeColor = ThemeManager.ChargingMediaColor;

            (string pillText, Color accentColor, string connFriendly) = state.ConnectionStatus switch
            {
                ConnectionStatus.Connected => ("2.4 GHz Bağlı", accentPrimary, "Bağlı (2.4 GHz)"),
                ConnectionStatus.Charging => ("Şarj Oluyor (2.4 GHz)", chargeColor, "Şarj Oluyor"),
                ConnectionStatus.Sleeping => ("Uyku Modunda", Color.FromRgb(245, 158, 11), "Uyku Modunda"),
                ConnectionStatus.DisconnectedOrOff => ("Kapalı / Bağlı Değil", Color.FromRgb(239, 68, 68), "Kapalı / Menzil Dışı"),
                ConnectionStatus.UnsupportedDongle => ("Desteklenmeyen Alıcı", Color.FromRgb(245, 158, 11), "Desteklenmeyen Model"),
                _ => ("USB Alıcı Takılı Değil", Color.FromRgb(148, 163, 184), "USB Alıcı Yok")
            };

            var accentBrush = new SolidColorBrush(accentColor);
            HeaderConnDot.Fill = accentBrush;
            HeaderConnText.Text = pillText;
            HeaderConnText.Foreground = isOnline ? FindBrush("TextPrimaryBrush") : FindBrush("TextSecondaryBrush");

            OverviewConnStateText.Text = connFriendly;
            OverviewConnStateText.Foreground = accentBrush;
            OverviewDongleText.Text = state.DongleDescription;
            DiagDongleText.Text = $"Alıcı: {state.DongleDescription}";
            DiagFirmwareText.Text = $"Firmware Sürümü: {state.FirmwareVersion}";
            SidebarFirmwareText.Text = $"Firmware: {state.FirmwareVersion}";
            SidebarStatusDetail.Text = connFriendly;

            ChargingBadge.Visibility = state.IsCharging ? Visibility.Visible : Visibility.Collapsed;

            int pct = state.BatteryPercent ?? 0;
            bool hasBat = isOnline && state.BatteryPercent.HasValue;

            Color batColor = state.IsCharging
                ? chargeColor
                : (!hasBat ? Color.FromRgb(148, 163, 184)
                    : pct <= _settings.LowBatteryThreshold ? Color.FromRgb(239, 68, 68)
                    : pct <= 35 ? Color.FromRgb(245, 158, 11)
                    : accentPrimary);

            var batBrush = new SolidColorBrush(batColor);
            BatteryPercentBigText.Text = hasBat ? $"%{pct}" : "--%";
            BatterySubText.Text = hasBat
                ? (state.IsCharging ? "USB-C Şarj Aktif" : (pct <= _settings.LowBatteryThreshold ? "Düşük Pil!" : "Pil Sağlıklı"))
                : connFriendly;
            BatteryVoltageText.Text = hasBat && state.Millivolts.HasValue ? $"{state.Millivolts.Value} mV ({state.Millivolts.Value / 1000.0:F2} V)" : "";

            DrawBatteryRing(hasBat ? pct : 0, batBrush);

            SidebarBatteryText.Text = hasBat ? $"%{pct}" : "--%";
            SidebarBatteryText.Foreground = batBrush;
            SidebarBatteryBar.Background = batBrush;
            SidebarBatteryBar.Width = hasBat ? Math.Max(4, 172.0 * pct / 100.0) : 0;

            var (estHours, lastFull, chargeSessions) = AppDataStorageService.ComputeBatteryStats(
                _history, hasBat ? pct : null, state.IsCharging);
            string estText = state.IsCharging ? "Şarj oluyor"
                : estHours.HasValue ? $"~{estHours.Value:0.#} saat"
                : "--";
            OverviewEstTimeText.Text = estText;
            HistStatCurrentText.Text = hasBat ? $"%{pct}" : "--%";
            HistStatEstText.Text = estText;
            HistStatLastFullText.Text = lastFull;
            HistStatCountText.Text = $"{_history.Count} / {chargeSessions}";

            SyncEqPresetButtons(state.EqPreset, isOnline);

            if (isOnline && state.CustomEqBands.Length == 10)
            {
                Array.Copy(state.CustomEqBands, _editingEqBands, 10);
                for (int i = 0; i < 10; i++)
                {
                    _eqSliders[i].Value = _editingEqBands[i];
                    int offset = _editingEqBands[i] - 5;
                    _eqValueLabels[i].Text = offset > 0 ? $"+{offset}" : offset.ToString();
                    _eqValueLabels[i].Foreground = offset == 0 ? FindBrush("TextSecondaryBrush") : FindBrush("RazerGreenBrush");
                }
                RedrawEqCurve();
            }

            SyncStandbyButtons(state.StandbyMinutes, isOnline);
            StandbyInfoText.Text = state.StandbyMinutes == 0
                ? "Aktif donanım ayarı: Kapalı (Otomatik kapanmaz)"
                : $"Aktif donanım ayarı: {state.StandbyMinutes} dakika boşta kalınca kapanır";

            DashGamingModeCheck.IsChecked = state.GamingMode;
            DashGamingModeCheck.IsEnabled = isOnline;
            DashDndCheck.IsChecked = state.DoNotDisturb;
            DashDndCheck.IsEnabled = isOnline;
            ApplyEqButton.IsEnabled = isOnline;

            if (!string.IsNullOrWhiteSpace(state.StatusMessage))
                SetFooterStatus(state.StatusMessage);

            FooterLastUpdateText.Text = state.LastSeenUtc.HasValue
                ? $"Son senkronizasyon: {state.LastSeenUtc.Value.ToLocalTime():HH:mm:ss}"
                : $"Son kontrol: {DateTime.Now:HH:mm:ss}";
        }
        finally
        {
            _suppressUiEvents = false;
        }
    }

    private void ApplyAudioToUi(AudioDeviceSnapshot snap)
    {
        _suppressUiEvents = true;
        try
        {
            AudioOutputNameText.Text = snap.OutputDeviceName;
            OutputVolumeSlider.IsEnabled = snap.OutputAvailable;
            OutputVolumeSlider.Value = snap.OutputVolumePercent;
            OutputVolumePercentText.Text = snap.OutputMuted ? "SESSİZ" : $"%{snap.OutputVolumePercent}";
            OutputVolumePercentText.Foreground = snap.OutputMuted
                ? FindBrush("DangerBrush")
                : FindBrush("RazerGreenBrush");

            OutputMuteButton.Content = snap.OutputMuted ? "🔊 Sesi Aç" : "🔇 Sessize Al";
            OutputMuteButton.Background = snap.OutputMuted
                ? FindBrush("DangerSoftBrush")
                : FindBrush("BgButtonSecondaryBrush");
            OutputMuteButton.BorderBrush = snap.OutputMuted
                ? FindBrush("DangerBrush")
                : FindBrush("BorderControlBrush");

            BarracudaAudioBadgeText.Text = snap.IsBarracudaOutput ? "Razer Barracuda X Aktif" : "Varsayılan Ses Çıkışı";
            BarracudaAudioBadge.BorderBrush = snap.IsBarracudaOutput
                ? FindBrush("RazerGreenBrush")
                : FindBrush("AmberAccentBrush");
            BarracudaAudioBadgeText.Foreground = snap.IsBarracudaOutput
                ? FindBrush("RazerGreenBrush")
                : FindBrush("AmberAccentBrush");

            AudioInputNameText.Text = snap.InputDeviceName;
            InputVolumeSlider.IsEnabled = snap.InputAvailable;
            InputVolumeSlider.Value = snap.InputVolumePercent;
            InputVolumePercentText.Text = $"%{snap.InputVolumePercent}";
            MicMuteButton.IsEnabled = snap.InputAvailable;
            UpdateMicLiveVisuals(snap);
        }
        finally
        {
            _suppressUiEvents = false;
        }
    }

    private void UpdateMicLiveVisuals(AudioDeviceSnapshot snap)
    {
        bool effectiveMuted = snap.EffectiveMicMuted;
        if (snap.InputMuted && snap.HardwareMicMuted)
            MicMuteButton.Content = "🔇 Mikrofon Kapalı";
        else if (snap.HardwareMicMuted)
            MicMuteButton.Content = "🔇 Kulaklıktan Kapalı";
        else if (snap.InputMuted)
            MicMuteButton.Content = "🔇 Mikrofon Kapalı";
        else
            MicMuteButton.Content = "🎙 Mikrofon Açık";

        MicMuteButton.Background = effectiveMuted
            ? FindBrush("DangerBrush")
            : FindBrush("RazerGreenBrush");
        MicMuteButton.Foreground = effectiveMuted
            ? Brushes.White
            : FindBrush("PrimaryBtnTextBrush");

        if (snap.HardwareMicMuted)
        {
            MicHardwareStatusText.Text = "Kulaklık tuşu: KAPALI";
            MicHardwareStatusText.Foreground = FindBrush("DangerBrush");
            MicLiveLevelBar.Width = 0;
        }
        else if (snap.InputMuted)
        {
            MicHardwareStatusText.Text = "Yazılım: SESSİZ";
            MicHardwareStatusText.Foreground = FindBrush("DangerBrush");
            MicLiveLevelBar.Width = 0;
        }
        else
        {
            MicHardwareStatusText.Text = _settings.MonitorPhysicalMicMute ? "Kulaklık & Mikrofon: AÇIK" : "Canlı Sinyal:";
            MicHardwareStatusText.Foreground = FindBrush("RazerGreenBrush");
            MicLiveLevelBar.Background = FindBrush("RazerGreenBrush");
            double barContainerW = 260.0;
            if (MicLiveLevelBar.Parent is FrameworkElement parentEl && parentEl.ActualWidth > 20)
                barContainerW = parentEl.ActualWidth;
            MicLiveLevelBar.Width = Math.Clamp(snap.LiveMicLevel, 0.0, 1.0) * barContainerW;
        }
    }

    private void SyncEqPresetButtons(EqPresetId active, bool enabled)
    {
        ToggleButton[] dash = [DashEqFlat, DashEqGame, DashEqMusic, DashEqMovie, DashEqCustom];
        ToggleButton[] page = [EqPageFlat, EqPageGame, EqPageMusic, EqPageMovie, EqPageCustom];
        byte activeByte = (byte)active;

        foreach (var btn in dash.Concat(page))
        {
            btn.IsEnabled = enabled;
            btn.IsChecked = byte.TryParse(btn.Tag?.ToString(), out byte b) && b == activeByte;
        }
    }

    private void SyncStandbyButtons(int activeMinutes, bool enabled)
    {
        ToggleButton[] btns = [Standby0Btn, Standby5Btn, Standby15Btn, Standby30Btn, Standby45Btn, Standby60Btn];
        foreach (var btn in btns)
        {
            btn.IsEnabled = enabled;
            btn.IsChecked = int.TryParse(btn.Tag?.ToString(), out int mins) && mins == activeMinutes;
        }
    }

    // ==================== VEKTÖR GRAFİKLER ====================

    private void DrawBatteryRing(int percent, Brush strokeBrush)
    {
        BatteryArcPath.Stroke = strokeBrush;
        if (percent <= 0)
        {
            BatteryArcPath.Data = null;
            return;
        }

        const double cx = 84, cy = 84, r = 78;
        double clamped = Math.Clamp(percent, 1, 100);
        double angleDeg = clamped >= 100 ? 359.9 : clamped * 3.6;
        double startRad = -Math.PI / 2.0;
        double endRad = startRad + angleDeg * Math.PI / 180.0;

        Point startPt = new(cx + r * Math.Cos(startRad), cy + r * Math.Sin(startRad));
        Point endPt = new(cx + r * Math.Cos(endRad), cy + r * Math.Sin(endRad));

        var fig = new PathFigure { StartPoint = startPt, IsClosed = false };
        fig.Segments.Add(new ArcSegment
        {
            Point = endPt,
            Size = new Size(r, r),
            IsLargeArc = angleDeg > 180.0,
            SweepDirection = SweepDirection.Clockwise
        });

        var geo = new PathGeometry();
        geo.Figures.Add(fig);
        BatteryArcPath.Data = geo;
    }

    private void RedrawEqCurve()
    {
        EqCurveCanvas.Children.Clear();
        double w = EqCurveCanvas.ActualWidth;
        double h = EqCurveCanvas.ActualHeight;
        if (w < 40 || h < 30) return;

        Color accent = ThemeManager.AccentMediaColor;
        Color gridMid = ThemeManager.IsCeren ? Color.FromArgb(95, 236, 72, 153) : Color.FromArgb(90, 148, 163, 184);
        Color gridDim = ThemeManager.IsCeren ? Color.FromArgb(45, 236, 72, 153) : Color.FromArgb(40, 148, 163, 184);

        double midY = h / 2.0;
        DrawCanvasLine(EqCurveCanvas, 0, midY, w, midY, gridMid, 1, dashed: true);
        DrawCanvasLine(EqCurveCanvas, 0, h * 0.15, w, h * 0.15, gridDim, 1, dashed: false);
        DrawCanvasLine(EqCurveCanvas, 0, h * 0.85, w, h * 0.85, gridDim, 1, dashed: false);

        double padX = 24;
        double usableW = w - padX * 2;
        double padY = 14;
        double usableH = h - padY * 2;

        var pts = new Point[10];
        for (int i = 0; i < 10; i++)
        {
            double x = padX + usableW * i / 9.0;
            double norm = 1.0 - (_editingEqBands[i] / 10.0);
            double y = padY + usableH * norm;
            pts[i] = new Point(x, y);
        }

        var fillFig = new PathFigure { StartPoint = new Point(pts[0].X, h), IsClosed = true };
        fillFig.Segments.Add(new LineSegment(pts[0], false));
        AddSmoothBezierSegments(fillFig, pts);
        fillFig.Segments.Add(new LineSegment(new Point(pts[^1].X, h), false));

        EqCurveCanvas.Children.Add(new Path
        {
            Data = new PathGeometry([fillFig]),
            Fill = new LinearGradientBrush(
                Color.FromArgb(75, accent.R, accent.G, accent.B),
                Color.FromArgb(6, accent.R, accent.G, accent.B),
                90)
        });

        var strokeFig = new PathFigure { StartPoint = pts[0], IsClosed = false };
        AddSmoothBezierSegments(strokeFig, pts);
        EqCurveCanvas.Children.Add(new Path
        {
            Data = new PathGeometry([strokeFig]),
            Stroke = new SolidColorBrush(accent),
            StrokeThickness = 2.5
        });

        for (int i = 0; i < pts.Length; i++)
        {
            var dot = new Ellipse
            {
                Width = 8,
                Height = 8,
                Fill = FindBrush("SliderThumbFillBrush"),
                Stroke = new SolidColorBrush(accent),
                StrokeThickness = 2
            };
            Canvas.SetLeft(dot, pts[i].X - 4);
            Canvas.SetTop(dot, pts[i].Y - 4);
            EqCurveCanvas.Children.Add(dot);
        }
    }

    private void RefreshHistoryView()
    {
        var ordered = _history.OrderByDescending(x => x.Timestamp).Take(300).ToList();
        HistoryListView.ItemsSource = ordered;

        var (estHours, lastFull, chargeSessions) = AppDataStorageService.ComputeBatteryStats(
            _history, _latestHeadsetState.BatteryPercent, _latestHeadsetState.IsCharging);
        HistStatLastFullText.Text = lastFull;
        HistStatCountText.Text = $"{_history.Count} / {chargeSessions}";
        if (estHours.HasValue && !_latestHeadsetState.IsCharging)
            HistStatEstText.Text = $"~{estHours.Value:0.#} saat";

        RedrawHistoryChart();
    }

    private void RedrawHistoryChart()
    {
        HistoryChartCanvas.Children.Clear();
        double w = HistoryChartCanvas.ActualWidth;
        double h = HistoryChartCanvas.ActualHeight;
        if (w < 60 || h < 40) return;

        Color accent = ThemeManager.AccentMediaColor;
        Color charge = ThemeManager.ChargingMediaColor;
        Color gridColor = ThemeManager.IsCeren ? Color.FromArgb(55, 236, 72, 153) : Color.FromArgb(45, 148, 163, 184);

        double leftPad = 36, rightPad = 14, topPad = 14, bottomPad = 24;
        double plotW = w - leftPad - rightPad;
        double plotH = h - topPad - bottomPad;

        for (int pct = 0; pct <= 100; pct += 25)
        {
            double y = topPad + plotH * (1.0 - pct / 100.0);
            DrawCanvasLine(HistoryChartCanvas, leftPad, y, leftPad + plotW, y, gridColor, 1, pct is > 0 and < 100);
            var lbl = new TextBlock
            {
                Text = $"{pct}%",
                FontSize = 9.5,
                Foreground = FindBrush("TextMutedBrush")
            };
            Canvas.SetLeft(lbl, 2);
            Canvas.SetTop(lbl, y - 7);
            HistoryChartCanvas.Children.Add(lbl);
        }

        DateTime cutoff = _historyFilterHours > 0 ? DateTime.UtcNow.AddHours(-_historyFilterHours) : DateTime.MinValue;
        var pointsData = _history
            .Where(x => x.Timestamp >= cutoff)
            .OrderBy(x => x.Timestamp)
            .ToList();

        if (pointsData.Count == 0)
        {
            var empty = new TextBlock
            {
                Text = "Henüz bu aralıkta pil kaydı yok. Kulaklık bağlandıkça veriler otomatik kaydedilir.",
                FontSize = 12,
                Foreground = FindBrush("TextMutedBrush")
            };
            Canvas.SetLeft(empty, leftPad + 20);
            Canvas.SetTop(empty, topPad + plotH / 2 - 10);
            HistoryChartCanvas.Children.Add(empty);
            return;
        }

        DateTime minT = pointsData[0].Timestamp;
        DateTime maxT = pointsData[^1].Timestamp;
        double spanSec = Math.Max(60, (maxT - minT).TotalSeconds);

        var pts = new List<Point>(pointsData.Count);
        foreach (var item in pointsData)
        {
            double x = pointsData.Count == 1
                ? leftPad + plotW / 2.0
                : leftPad + plotW * ((item.Timestamp - minT).TotalSeconds / spanSec);
            double y = topPad + plotH * (1.0 - item.BatteryPercent / 100.0);
            pts.Add(new Point(x, y));
        }

        if (pts.Count >= 2)
        {
            var areaFig = new PathFigure { StartPoint = new Point(pts[0].X, topPad + plotH), IsClosed = true };
            foreach (var p in pts)
                areaFig.Segments.Add(new LineSegment(p, false));
            areaFig.Segments.Add(new LineSegment(new Point(pts[^1].X, topPad + plotH), false));
            HistoryChartCanvas.Children.Add(new Path
            {
                Data = new PathGeometry([areaFig]),
                Fill = new LinearGradientBrush(
                    Color.FromArgb(60, accent.R, accent.G, accent.B),
                    Color.FromArgb(4, accent.R, accent.G, accent.B),
                    90)
            });

            for (int i = 1; i < pts.Count; i++)
            {
                Color segColor = pointsData[i].IsCharging ? charge : accent;
                DrawCanvasLine(HistoryChartCanvas, pts[i - 1].X, pts[i - 1].Y, pts[i].X, pts[i].Y, segColor, 2.2, false);
            }
        }

        int step = Math.Max(1, pts.Count / 60);
        for (int i = 0; i < pts.Count; i += step)
        {
            Color c = pointsData[i].IsCharging ? charge : accent;
            var dot = new Ellipse
            {
                Width = 6,
                Height = 6,
                Fill = new SolidColorBrush(c),
                ToolTip = $"{pointsData[i].FormattedTime}\nPil: %{pointsData[i].BatteryPercent} ({pointsData[i].ChargingText})\nOlay: {pointsData[i].EventType}"
            };
            Canvas.SetLeft(dot, pts[i].X - 3);
            Canvas.SetTop(dot, pts[i].Y - 3);
            HistoryChartCanvas.Children.Add(dot);
        }

        string fmt = _historyFilterHours == 24 ? "HH:mm" : "dd.MM HH:mm";
        AddTimeLabel(leftPad, topPad + plotH + 5, minT.ToLocalTime().ToString(fmt));
        if (pts.Count >= 2)
            AddTimeLabel(leftPad + plotW - 62, topPad + plotH + 5, maxT.ToLocalTime().ToString(fmt));
    }

    private void AddTimeLabel(double x, double y, string text)
    {
        var tb = new TextBlock { Text = text, FontSize = 9.5, Foreground = FindBrush("TextMutedBrush") };
        Canvas.SetLeft(tb, x);
        Canvas.SetTop(tb, y);
        HistoryChartCanvas.Children.Add(tb);
    }

    private static void DrawCanvasLine(Canvas canvas, double x1, double y1, double x2, double y2, Color color, double thickness, bool dashed)
    {
        var line = new Line
        {
            X1 = x1, Y1 = y1, X2 = x2, Y2 = y2,
            Stroke = new SolidColorBrush(color),
            StrokeThickness = thickness
        };
        if (dashed)
            line.StrokeDashArray = [4, 4];
        canvas.Children.Add(line);
    }

    private static void AddSmoothBezierSegments(PathFigure fig, Point[] pts)
    {
        for (int i = 0; i < pts.Length - 1; i++)
        {
            Point p0 = i > 0 ? pts[i - 1] : pts[i];
            Point p1 = pts[i];
            Point p2 = pts[i + 1];
            Point p3 = i + 2 < pts.Length ? pts[i + 2] : p2;

            Point cp1 = new(p1.X + (p2.X - p0.X) / 6.0, p1.Y + (p2.Y - p0.Y) / 6.0);
            Point cp2 = new(p2.X - (p3.X - p1.X) / 6.0, p2.Y - (p3.Y - p1.Y) / 6.0);
            fig.Segments.Add(new BezierSegment(cp1, cp2, p2, true));
        }
    }

    // ==================== KULLANICI ETKİLEŞİMLERİ ====================

    private void TitleBar_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.Left)
            DragMove();
    }

    private void MinimizeButton_Click(object sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;

    private void CloseButton_Click(object sender, RoutedEventArgs e) => Close();

    private void MainWindow_Closing(object? sender, System.ComponentModel.CancelEventArgs e)
    {
        CancelHotkeyRecording();

        if (!_allowRealClose && _settings.MinimizeToTrayOnClose)
        {
            e.Cancel = true;
            Hide();
            ShowInTaskbar = false;
            if (!_trayHintShown)
            {
                _trayHintShown = true;
                _trayService.ShowNotification(
                    "Razer Barracuda X Driver",
                    "Uygulama sağ alt sistem tepsisinde çalışmaya devam ediyor.");
            }
            return;
        }

        CleanupResources();
    }

    private void ExitApplication()
    {
        _allowRealClose = true;
        CleanupResources();
        System.Windows.Application.Current.Shutdown();
    }

    private void CleanupResources()
    {
        if (_hidNotifyHandle != IntPtr.Zero)
        {
            UnregisterDeviceNotification(_hidNotifyHandle);
            _hidNotifyHandle = IntPtr.Zero;
        }
        _hotkeyService.Dispose();
        _physicalMicMonitor.Dispose();
        _updateService.Dispose();
        _trayService.Dispose();
        _audioService.Dispose();
        _headsetService.Dispose();
    }

    private void Nav_Checked(object sender, RoutedEventArgs e)
    {
        if (OverviewView == null) return;
        CancelHotkeyRecording();
        OverviewView.Visibility = NavOverview.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        EqualizerView.Visibility = NavEqualizer.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        HistoryView.Visibility = NavHistory.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        SettingsView.Visibility = NavSettings.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;

        if (NavEqualizer.IsChecked == true)
            Dispatcher.BeginInvoke(RedrawEqCurve);
        else if (NavHistory.IsChecked == true)
            Dispatcher.BeginInvoke(RedrawHistoryChart);
    }

    private void GoToEqTab_Click(object sender, RoutedEventArgs e) => NavEqualizer.IsChecked = true;
    private void GoToSettingsTab_Click(object sender, RoutedEventArgs e) => NavSettings.IsChecked = true;

    private async void RefreshButton_Click(object sender, RoutedEventArgs e)
    {
        SetFooterStatus("Kulaklık, ses cihazları ve GitHub güncellemeleri kontrol ediliyor...");
        _audioService.RebindEndpoints();
        PopulateAudioDeviceCombos();
        await _headsetService.RefreshNowAsync(fullSettings: true);
        _ = CheckForUpdatesAsync(silent: true);
    }

    private async void CheckUpdateManual_Click(object sender, RoutedEventArgs e)
    {
        SetFooterStatus("GitHub (omerffae/razerbracudax2022driver) üzerinde yeni sürüm aranıyor...");
        await CheckForUpdatesAsync(silent: false);
    }

    private async System.Threading.Tasks.Task CheckForUpdatesAsync(bool silent)
    {
        UpdateCheckResult result = await _updateService.CheckForUpdatesAsync();
        await Dispatcher.InvokeAsync(() =>
        {
            if (result.IsUpdateAvailable)
            {
                _availableUpdate = result;
                UpdateHeaderBtn.Visibility = Visibility.Visible;
                UpdateHeaderBtn.Content = $"⬆ Yeni Sürüme Güncelle (v{result.LatestVersion})";
                UpdateHeaderBtn.ToolTip = $"{result.SourceDescription}\n{result.Summary}";
                DiagUpdateStatusText.Text = $"Yeni sürüm mevcut: v{result.LatestVersion} (Mevcut: v{result.CurrentVersion})";
                DiagUpdateStatusText.Foreground = FindBrush("AmberAccentBrush");
                if (!silent)
                    SetFooterStatus($"Yeni sürüm bulundu: v{result.LatestVersion}! Sağ üstteki 'Yeni Sürüme Güncelle' butonuna tıklayın.");
            }
            else if (!string.IsNullOrEmpty(result.ErrorMessage))
            {
                DiagUpdateStatusText.Text = $"Uygulama Sürümü: v{result.CurrentVersion} (Çevrimdışı / kontrol edilemedi)";
                DiagUpdateStatusText.Foreground = FindBrush("TextMutedBrush");
                if (!silent)
                    SetFooterStatus(result.ErrorMessage);
            }
            else
            {
                _availableUpdate = null;
                UpdateHeaderBtn.Visibility = Visibility.Collapsed;
                DiagUpdateStatusText.Text = $"Uygulama Sürümü: v{result.CurrentVersion} • Güncel (GitHub)";
                DiagUpdateStatusText.Foreground = FindBrush("RazerGreenBrush");
                if (!silent)
                    SetFooterStatus(result.Summary);
            }
        });
    }

    private async void UpdateHeaderBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_isUpdating || _availableUpdate == null) return;
        _isUpdating = true;
        UpdateHeaderBtn.IsEnabled = false;
        UpdateHeaderBtn.Content = "⏳ İndiriliyor...";

        var progress = new Progress<(int Percent, string Status)>(p =>
        {
            UpdateHeaderBtn.Content = $"⏳ Güncelleniyor %{p.Percent}";
            SetFooterStatus(p.Status);
        });

        var (ready, msg) = await _updateService.DownloadAndStageUpdateAsync(_availableUpdate, progress);
        SetFooterStatus(msg);

        if (ready)
        {
            _allowRealClose = true;
            CleanupResources();
            Environment.Exit(0);
        }
        else
        {
            _isUpdating = false;
            UpdateHeaderBtn.IsEnabled = true;
            UpdateHeaderBtn.Content = $"⬆ Yeni Sürüme Güncelle (v{_availableUpdate.LatestVersion})";
            System.Windows.MessageBox.Show(msg, "Güncelleme Hatası", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }

    private void OutputVolumeSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_suppressUiEvents || _audioService == null || OutputVolumePercentText == null) return;
        int vol = Math.Clamp((int)Math.Round(e.NewValue), 0, 100);
        OutputVolumePercentText.Text = $"%{vol}";
        _audioService.SetOutputVolume(vol);
    }

    private void InputVolumeSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_suppressUiEvents || _audioService == null || InputVolumePercentText == null) return;
        int vol = Math.Clamp((int)Math.Round(e.NewValue), 0, 100);
        InputVolumePercentText.Text = $"%{vol}";
        _audioService.SetInputVolume(vol);
    }

    private void VolDownButton_Click(object sender, RoutedEventArgs e) => _audioService.StepOutputVolume(-5);
    private void VolUpButton_Click(object sender, RoutedEventArgs e) => _audioService.StepOutputVolume(5);
    private void OutputMuteButton_Click(object sender, RoutedEventArgs e) => _audioService.ToggleOutputMute();
    private void MicMuteButton_Click(object sender, RoutedEventArgs e) => ToggleMicMuteWithFeedback();

    private async void EqPresetPill_Click(object sender, RoutedEventArgs e)
    {
        if (_suppressUiEvents || sender is not ToggleButton btn) return;
        if (!byte.TryParse(btn.Tag?.ToString(), out byte raw)) return;
        await ApplyEqPresetWithFeedbackAsync((EqPresetId)raw);
    }

    private async System.Threading.Tasks.Task ApplyEqPresetWithFeedbackAsync(EqPresetId preset)
    {
        SetFooterStatus("EQ profili kulaklığa gönderiliyor...");
        var (ok, msg) = await _headsetService.ApplyEqPresetAsync(preset);
        SetFooterStatus(msg);
        if (!ok) ApplyHeadsetToUi(_headsetService.CurrentState);
    }

    private void ResetEqFlat_Click(object sender, RoutedEventArgs e)
    {
        _suppressUiEvents = true;
        for (int i = 0; i < 10; i++)
        {
            _editingEqBands[i] = 5;
            _eqSliders[i].Value = 5;
            _eqValueLabels[i].Text = "0";
            _eqValueLabels[i].Foreground = FindBrush("TextSecondaryBrush");
        }
        _suppressUiEvents = false;
        RedrawEqCurve();
        SetFooterStatus("Özel EQ bantları düzleştirildi (Kulaklığa göndermek için 'Kulaklığa Uygula'ya basın).");
    }

    private async void ApplyCustomEq_Click(object sender, RoutedEventArgs e)
    {
        SetFooterStatus("10-bant özel EQ kulaklığa yazılıyor...");
        var (ok, msg) = await _headsetService.ApplyCustomEqAsync((int[])_editingEqBands.Clone(), switchToCustomPreset: true);
        SetFooterStatus(msg);
    }

    private void CustomProfilesCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressUiEvents || CustomProfilesCombo.SelectedItem is not CustomEqProfile profile) return;
        if (profile.Bands.Length != 10) return;

        _suppressUiEvents = true;
        for (int i = 0; i < 10; i++)
        {
            int val = Math.Clamp(profile.Bands[i], 0, 10);
            _editingEqBands[i] = val;
            _eqSliders[i].Value = val;
            int offset = val - 5;
            _eqValueLabels[i].Text = offset > 0 ? $"+{offset}" : offset.ToString();
            _eqValueLabels[i].Foreground = offset == 0 ? FindBrush("TextSecondaryBrush") : FindBrush("RazerGreenBrush");
        }
        _suppressUiEvents = false;
        NewProfileNameBox.Text = profile.Name;
        RedrawEqCurve();
        SetFooterStatus($"'{profile.Name}' profili yüklendi. Kulaklığa göndermek için 'Kulaklığa Uygula'ya tıklayın.");
    }

    private void SaveCustomProfile_Click(object sender, RoutedEventArgs e)
    {
        string name = NewProfileNameBox.Text.Trim();
        if (string.IsNullOrWhiteSpace(name))
        {
            SetFooterStatus("Lütfen özel EQ profili için bir ad girin.");
            return;
        }

        var existing = _customProfiles.FirstOrDefault(p => string.Equals(p.Name, name, StringComparison.OrdinalIgnoreCase));
        if (existing != null)
        {
            existing.Bands = (int[])_editingEqBands.Clone();
            existing.UpdatedAt = DateTime.Now;
        }
        else
        {
            _customProfiles.Add(new CustomEqProfile
            {
                Name = name,
                Bands = (int[])_editingEqBands.Clone(),
                IsBuiltIn = false,
                UpdatedAt = DateTime.Now
            });
        }

        _storage.SaveEqProfiles(_customProfiles);
        RefreshCustomProfilesCombo();
        CustomProfilesCombo.SelectedItem = _customProfiles.FirstOrDefault(p => string.Equals(p.Name, name, StringComparison.OrdinalIgnoreCase));
        SetFooterStatus($"Özel EQ profili kaydedildi: {name}");
    }

    private void DeleteCustomProfile_Click(object sender, RoutedEventArgs e)
    {
        if (CustomProfilesCombo.SelectedItem is not CustomEqProfile selected) return;
        if (selected.IsBuiltIn)
        {
            SetFooterStatus("Yerleşik örnek profiller silinemez, ancak üzerine yeni adla kaydedebilirsiniz.");
            return;
        }

        _customProfiles.Remove(selected);
        _storage.SaveEqProfiles(_customProfiles);
        RefreshCustomProfilesCombo();
        NewProfileNameBox.Text = string.Empty;
        SetFooterStatus($"'{selected.Name}' profili silindi.");
    }

    private async void StandbyPill_Click(object sender, RoutedEventArgs e)
    {
        if (_suppressUiEvents || sender is not ToggleButton btn) return;
        if (!int.TryParse(btn.Tag?.ToString(), out int minutes)) return;

        SetFooterStatus("Otomatik kapanma süresi kulaklığa gönderiliyor...");
        var (ok, msg) = await _headsetService.ApplyStandbyMinutesAsync(minutes);
        SetFooterStatus(msg);
        if (!ok) ApplyHeadsetToUi(_headsetService.CurrentState);
    }

    private async void GamingModeCheck_Click(object sender, RoutedEventArgs e)
    {
        if (_suppressUiEvents) return;
        bool next = DashGamingModeCheck.IsChecked == true;
        var (ok, msg) = await _headsetService.ApplyGamingModeAsync(next);
        SetFooterStatus(msg);
        if (!ok) ApplyHeadsetToUi(_headsetService.CurrentState);
    }

    private async void DndCheck_Click(object sender, RoutedEventArgs e)
    {
        if (_suppressUiEvents) return;
        bool next = DashDndCheck.IsChecked == true;
        var (ok, msg) = await _headsetService.ApplyDoNotDisturbAsync(next);
        SetFooterStatus(msg);
        if (!ok) ApplyHeadsetToUi(_headsetService.CurrentState);
    }

    // ==================== PİL GEÇMİŞİ OLAYLARI ====================

    private void HistoryFilter_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not ToggleButton btn || !int.TryParse(btn.Tag?.ToString(), out int hours)) return;
        _historyFilterHours = hours;
        HistFilter24h.IsChecked = hours == 24;
        HistFilter7d.IsChecked = hours == 168;
        HistFilterAll.IsChecked = hours == 0;
        RedrawHistoryChart();
    }

    private void ExportCsv_Click(object sender, RoutedEventArgs e)
    {
        var dlg = new Microsoft.Win32.SaveFileDialog
        {
            Title = "Pil Geçmişini CSV Olarak Kaydet",
            Filter = "CSV Dosyası (*.csv)|*.csv",
            FileName = $"barracuda_x_pil_gecmisi_{DateTime.Now:yyyyMMdd_HHmm}.csv"
        };

        if (dlg.ShowDialog() == true)
        {
            try
            {
                _storage.ExportHistoryToCsv(dlg.FileName, _history);
                SetFooterStatus($"Pil geçmişi CSV olarak dışa aktarıldı: {dlg.FileName}");
            }
            catch (Exception ex)
            {
                SetFooterStatus($"CSV dışa aktarma hatası: {ex.Message}");
            }
        }
    }

    private void OpenDataFolder_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            Process.Start(new ProcessStartInfo
            {
                FileName = _storage.DataDirectory,
                UseShellExecute = true
            });
        }
        catch (Exception ex)
        {
            SetFooterStatus($"Klasör açılamadı: {ex.Message}");
        }
    }

    private void ClearHistory_Click(object sender, RoutedEventArgs e)
    {
        var confirm = System.Windows.MessageBox.Show(
            "Tüm yerel pil geçmişi kayıtları (JSON ve CSV) silinecek. Devam edilsin mi?",
            "Pil Geçmişini Temizle",
            MessageBoxButton.YesNo,
            MessageBoxImage.Question);

        if (confirm == MessageBoxResult.Yes)
        {
            _storage.ClearHistory();
            _history = [];
            RefreshHistoryView();
            SetFooterStatus("Pil geçmişi temizlendi.");
        }
    }

    // ==================== AYARLAR OLAYLARI ====================

    private void SettingsChanged_Click(object sender, RoutedEventArgs e)
    {
        if (_suppressUiEvents) return;
        _settings.LowBatteryNotificationsEnabled = LowBatAlertCheck.IsChecked == true;
        _settings.FullChargeNotificationEnabled = FullChargeAlertCheck.IsChecked == true;
        _settings.MinimizeToTrayOnClose = MinimizeToTrayCheck.IsChecked == true;
        _settings.GlobalHotkeysEnabled = GlobalHotkeysCheck.IsChecked == true;
        _settings.MonitorPhysicalMicMute = MonitorPhysicalMicCheck.IsChecked == true;
        _settings.AutoAppendCsvLog = AutoCsvCheck.IsChecked == true;

        SyncPhysicalMicMonitorContext();
        SaveAndRegisterHotkeys("Ayarlar kaydedildi.");
    }

    private void StartWithWindowsCheck_Click(object sender, RoutedEventArgs e)
    {
        if (_suppressUiEvents) return;
        bool enable = StartWithWindowsCheck.IsChecked == true;
        bool ok = StartupManager.SetAutoStart(enable);
        _settings.StartWithWindows = ok && enable;
        StartWithWindowsCheck.IsChecked = _settings.StartWithWindows;
        _storage.SaveSettings(_settings);
        SetFooterStatus(ok
            ? (enable ? "Windows ile arka planda sessiz başlatma etkinleştirildi." : "Windows otomatik başlatma kapatıldı.")
            : "Otomatik başlatma kayıt defteri güncellenemedi.");
    }

    private void LowBatThresholdCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressUiEvents || LowBatThresholdCombo.SelectedItem is not string text) return;
        if (int.TryParse(text.Replace("%", ""), out int val))
        {
            _settings.LowBatteryThreshold = val;
            _trayService.ResetNotificationLatches();
            _storage.SaveSettings(_settings);
            _trayService.UpdateState(_latestHeadsetState, _latestAudioState, _settings);
            SetFooterStatus($"Düşük pil uyarı eşiği %{val} olarak güncellendi.");
        }
    }

    private void PollIntervalCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressUiEvents || PollIntervalCombo.SelectedItem is not string text) return;
        string digits = new(text.TakeWhile(char.IsDigit).ToArray());
        if (int.TryParse(digits, out int sec))
        {
            _settings.PollIntervalSeconds = sec;
            _headsetService.PollIntervalSeconds = sec;
            _storage.SaveSettings(_settings);
            SetFooterStatus($"Pil sorgu aralığı {sec} saniye olarak ayarlandı.");
        }
    }

    private void AudioDeviceCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressUiEvents) return;
        if (OutputDeviceCombo.SelectedItem is AudioEndpointItem outItem)
            _settings.PreferredOutputDeviceId = outItem.Id;
        if (InputDeviceCombo.SelectedItem is AudioEndpointItem inItem)
            _settings.PreferredInputDeviceId = inItem.Id;

        _storage.SaveSettings(_settings);
        _audioService.SetPreferredDevices(_settings.PreferredOutputDeviceId, _settings.PreferredInputDeviceId);
        SetFooterStatus("Ses cihazı seçimi güncellendi.");
    }

    private void RefreshAudioDevices_Click(object sender, RoutedEventArgs e)
    {
        _audioService.RebindEndpoints();
        PopulateAudioDeviceCombos();
        SetFooterStatus("Windows ses cihazları yenilendi.");
    }

    private void TestNotification_Click(object sender, RoutedEventArgs e)
    {
        _trayService.ShowNotification(
            "Razer Barracuda X — Test Bildirimi",
            $"Düşük pil uyarı eşiği: %{_settings.LowBatteryThreshold}. Masaüstü bildirimleri aktif!");
        SetFooterStatus("Test bildirimi sistem tepsisinden gönderildi.");
    }

    private void EqCurveCanvas_SizeChanged(object sender, SizeChangedEventArgs e) => RedrawEqCurve();
    private void HistoryChartCanvas_SizeChanged(object sender, SizeChangedEventArgs e) => RedrawHistoryChart();

    private void SetFooterStatus(string text) => FooterStatusText.Text = text;
    private Brush FindBrush(string key) => (Brush)FindResource(key);
}

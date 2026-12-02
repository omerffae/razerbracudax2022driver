using System;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using RazerBarracudaXDriver.Models;
using RazerBarracudaXDriver.Services.Audio;
using RazerBarracudaXDriver.Services.Hid;

namespace RazerBarracudaXDriver;

public partial class App : System.Windows.Application
{
    private const string SingleInstanceMutexName = @"Local\RazerBarracudaXDriver.SingleInstance";
    private const string ShowSignalEventName = @"Local\RazerBarracudaXDriver.ShowWindow";

    private Mutex? _instanceMutex;
    private EventWaitHandle? _showEvent;
    private CancellationTokenSource? _signalCts;
    private MainWindow? _mainWindow;

    [DllImport("kernel32.dll")]
    private static extern bool AttachConsole(int dwProcessId);

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);

        DispatcherUnhandledException += (_, exArgs) =>
        {
            LogCrash(exArgs.Exception);
            System.Windows.MessageBox.Show(
                $"Beklenmeyen bir hata oluştu:\n{exArgs.Exception.Message}\n\nDetay: %AppData%\\RazerBarracudaXDriver\\crash.log",
                "Razer Barracuda X Driver",
                MessageBoxButton.OK,
                MessageBoxImage.Error);
            exArgs.Handled = true;
        };

        AppDomain.CurrentDomain.UnhandledException += (_, exArgs) =>
        {
            if (exArgs.ExceptionObject is Exception ex)
                LogCrash(ex);
        };

        string[] args = e.Args;

        // Birim testi modu (CLI)
        if (args.Any(a => string.Equals(a, "--selftest", StringComparison.OrdinalIgnoreCase)))
        {
            AttachConsole(-1);
            try
            {
                BarracudaProtocol.RunSelfTest();
                if (!RazerBarracudaXDriver.Services.Platform.GitHubUpdateService.TryParseSemVer("v1.2.3", out var v) || v != new Version(1, 2, 3))
                    throw new InvalidOperationException("SemVer ayrıştırma hatası.");
                Console.WriteLine("SELFTEST_OK");
                Environment.Exit(0);
            }
            catch (Exception ex)
            {
                Console.Error.WriteLine($"SELFTEST_FAIL: {ex.Message}");
                Environment.Exit(1);
            }
            return;
        }

        // Canlı donanım tanılama modu (CLI)
        if (args.Any(a => string.Equals(a, "--probe", StringComparison.OrdinalIgnoreCase)))
        {
            AttachConsole(-1);
            RunHardwareProbe();
            Environment.Exit(0);
            return;
        }

        // Canlı donanım komut yazma/doğrulama/geri yükleme testi (CLI)
        if (args.Any(a => string.Equals(a, "--test-hw", StringComparison.OrdinalIgnoreCase)))
        {
            AttachConsole(-1);
            RunHardwareControlTest();
            Environment.Exit(0);
            return;
        }

        // GitHub güncelleme kontrol testi (CLI)
        if (args.Any(a => string.Equals(a, "--check-update", StringComparison.OrdinalIgnoreCase)))
        {
            AttachConsole(-1);
            using var upd = new RazerBarracudaXDriver.Services.Platform.GitHubUpdateService();
            var res = upd.CheckForUpdatesAsync().GetAwaiter().GetResult();
            string msg = $"CURRENT={res.CurrentVersion} LATEST={res.LatestVersion} AVAILABLE={res.IsUpdateAvailable} SRC={res.SourceDescription} FILES={res.FilesToDownload.Count} ERR={res.ErrorMessage}";
            Console.WriteLine(msg);
            try { File.WriteAllText(Path.Combine(AppContext.BaseDirectory, "update_check.txt"), msg); } catch { }
            Environment.Exit(0);
            return;
        }

        // Otomatik güncelleme uygulama (CLI)
        if (args.Any(a => string.Equals(a, "--apply-update", StringComparison.OrdinalIgnoreCase)))
        {
            AttachConsole(-1);
            using var upd = new RazerBarracudaXDriver.Services.Platform.GitHubUpdateService();
            var res = upd.CheckForUpdatesAsync().GetAwaiter().GetResult();
            if (res.IsUpdateAvailable)
            {
                var (ok, msg) = upd.DownloadAndStageUpdateAsync(res).GetAwaiter().GetResult();
                Console.WriteLine($"APPLY_OK={ok} MSG={msg}");
            }
            else
            {
                Console.WriteLine($"APPLY_SKIPPED CURRENT={res.CurrentVersion} LATEST={res.LatestVersion}");
            }
            Environment.Exit(0);
            return;
        }

        bool startMinimized = args.Any(a => string.Equals(a, "--minimized", StringComparison.OrdinalIgnoreCase));

        // Tek örnek (Single-Instance) kontrolü
        _instanceMutex = new Mutex(true, SingleInstanceMutexName, out bool createdNew);
        if (!createdNew)
        {
            try
            {
                using var existingSignal = EventWaitHandle.OpenExisting(ShowSignalEventName);
                existingSignal.Set();
            }
            catch { }

            Shutdown(0);
            return;
        }

        _showEvent = new EventWaitHandle(false, EventResetMode.AutoReset, ShowSignalEventName);
        _signalCts = new CancellationTokenSource();

        _mainWindow = new MainWindow(startMinimized);
        MainWindow = _mainWindow;

        // İkinci bir .exe açıldığında mevcut pencereyi öne getir
        var token = _signalCts.Token;
        ThreadPool.QueueUserWorkItem(_ =>
        {
            WaitHandle[] handles = [_showEvent, token.WaitHandle];
            while (!token.IsCancellationRequested)
            {
                int idx = WaitHandle.WaitAny(handles);
                if (idx == 0)
                {
                    Dispatcher.BeginInvoke(() => _mainWindow?.RestoreFromTray());
                }
                else
                {
                    break;
                }
            }
        });

        if (startMinimized)
        {
            // Pencere handle'ının WM_DEVICECHANGE ve global hotkey alması için oluştur ama gizli tut
            _mainWindow.ShowInTaskbar = false;
            _mainWindow.Visibility = Visibility.Hidden;
            _mainWindow.EnsureHandleInitialized();
        }
        else
        {
            _mainWindow.Show();
        }
    }

    private static void RunHardwareProbe()
    {
        var lines = new System.Text.StringBuilder();
        lines.AppendLine("=== Razer Barracuda X (2022) Donanim Tanilama ===");
        var interfaces = BarracudaProtocol.FindControlInterfaces();
        lines.AppendLine($"HID Arayuz Sayisi: {interfaces.Count}");
        foreach (var inf in interfaces)
            lines.AppendLine($"  - {inf} ({inf.ProductName})");

        HeadsetProtocolSnapshot? snap = BarracudaProtocol.ReadFullSnapshot(out ConnectionStatus status, out HidDeviceInfo? dongle);
        if (snap != null)
        {
            lines.AppendLine($"Durum: BAGLI ({(snap.IsCharging ? "Sarj Oluyor" : "Pilde")})");
            lines.AppendLine($"Alici: {snap.DongleDescription}");
            lines.AppendLine($"Pil: %{snap.BatteryPercent} ({snap.Millivolts?.ToString() ?? "--"} mV)");
            lines.AppendLine($"Firmware: {snap.FirmwareVersion}");
            lines.AppendLine($"EQ Preset: {snap.EqPreset} (0x{(byte)snap.EqPreset:X2})");
            lines.AppendLine($"Ozel EQ (0..10): [{string.Join(", ", snap.CustomEqBands)}]");
            lines.AppendLine($"Otomatik Kapanma: {(snap.StandbyMinutes == 0 ? "Kapali" : $"{snap.StandbyMinutes} dk")}");
            lines.AppendLine($"Oyun Modu: {(snap.GamingMode ? "Acik" : "Kapali")} | DND: {(snap.DoNotDisturb ? "Acik" : "Kapali")}");
        }
        else
        {
            lines.AppendLine($"Durum: {status} | Alici: {dongle?.ToString() ?? "Yok"}");
        }

        using var audio = new AudioControlService();
        AudioDeviceSnapshot audioSnap = audio.GetSnapshot();
        lines.AppendLine($"Cikis Sesi: {audioSnap.OutputDeviceName} | %{audioSnap.OutputVolumePercent} | Mute={audioSnap.OutputMuted} | Barracuda={audioSnap.IsBarracudaOutput}");
        lines.AppendLine($"Mikrofon: {audioSnap.InputDeviceName} | %{audioSnap.InputVolumePercent} | Mute={audioSnap.InputMuted} | Barracuda={audioSnap.IsBarracudaInput}");

        string output = lines.ToString();
        Console.WriteLine(output);
        try
        {
            string probeLog = Path.Combine(AppContext.BaseDirectory, "probe_result.txt");
            File.WriteAllText(probeLog, output);
        }
        catch { }
    }

    private static void RunHardwareControlTest()
    {
        var sb = new System.Text.StringBuilder();
        sb.AppendLine("=== Canli Donanim Buton / Komut Testi (SET -> READBACK -> RESTORE) ===");
        HeadsetProtocolSnapshot? orig = BarracudaProtocol.ReadFullSnapshot(out ConnectionStatus st, out _);
        if (orig == null)
        {
            sb.AppendLine($"HATA: Kulaklik bagli degil ({st})");
            Console.WriteLine(sb);
            try { File.WriteAllText(Path.Combine(AppContext.BaseDirectory, "hw_test_result.txt"), sb.ToString()); } catch { }
            return;
        }

        sb.AppendLine($"Baslangic: Bat=%{orig.BatteryPercent} EQ={orig.EqPreset} Custom=[{string.Join(",", orig.CustomEqBands)}] Standby={orig.StandbyMinutes} DND={orig.DoNotDisturb} Gaming={orig.GamingMode}");

        // 1. EQ Preset test
        EqPresetId altEq = orig.EqPreset == EqPresetId.Game ? EqPresetId.Music : EqPresetId.Game;
        bool? eqSet = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdEqPreset, [(byte)altEq])], out _);
        bool? eqRestore = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdEqPreset, [(byte)orig.EqPreset])], out _);
        sb.AppendLine($"[EQ Preset 0x13] SET({altEq})={eqSet} | RESTORE({orig.EqPreset})={eqRestore}");

        // 2. Custom EQ test
        byte[] origBands = orig.CustomEqBands.Select(b => (byte)b).ToArray();
        byte[] altBands = (byte[])origBands.Clone();
        altBands[0] = (byte)(altBands[0] == 5 ? 6 : 5);
        bool? ceqSet = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdCustomEq, altBands)], out _);
        bool? ceqRestore = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdCustomEq, origBands)], out _);
        sb.AppendLine($"[Custom EQ 0x15] SET={ceqSet} | RESTORE={ceqRestore}");

        // 3. Standby test
        int altStandby = orig.StandbyMinutes == 15 ? 30 : 15;
        bool? sbSet = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdStandby, [(byte)altStandby])], out _);
        bool? sbRestore = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdStandby, [(byte)orig.StandbyMinutes])], out _);
        sb.AppendLine($"[Standby 0x2C]   SET({altStandby})={sbSet} | RESTORE({orig.StandbyMinutes})={sbRestore}");

        // 4. DND test
        byte altDnd = (byte)(orig.DoNotDisturb ? 0 : 1);
        byte origDnd = (byte)(orig.DoNotDisturb ? 1 : 0);
        bool? dndSet = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdDoNotDisturb, [altDnd])], out _);
        bool? dndRestore = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdDoNotDisturb, [origDnd])], out _);
        sb.AppendLine($"[DND 0x27]       SET({altDnd})={dndSet} | RESTORE({origDnd})={dndRestore}");

        // 5. Gaming Mode test (beklenen: 2.4 GHz USB uzerinde false)
        byte altGame = (byte)(orig.GamingMode ? 0 : 1);
        byte origGame = (byte)(orig.GamingMode ? 1 : 0);
        bool? gmSet = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdGamingMode, [altGame])], out _);
        bool? gmRestore = BarracudaProtocol.WriteSettings([(BarracudaProtocol.CmdGamingMode, [origGame])], out _);
        sb.AppendLine($"[Gaming 0x14]    SET({altGame})={gmSet} | RESTORE({origGame})={gmRestore}");

        string outText = sb.ToString();
        Console.WriteLine(outText);
        try { File.WriteAllText(Path.Combine(AppContext.BaseDirectory, "hw_test_result.txt"), outText); } catch { }
    }

    private static void LogCrash(Exception ex)
    {
        try
        {
            string dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "RazerBarracudaXDriver");
            Directory.CreateDirectory(dir);
            File.AppendAllText(Path.Combine(dir, "crash.log"), $"[{DateTime.Now:yyyy-MM-dd HH:mm:ss}]\n{ex}\n\n");
        }
        catch { }
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _signalCts?.Cancel();
        _signalCts?.Dispose();
        _showEvent?.Dispose();
        if (_instanceMutex != null)
        {
            try { _instanceMutex.ReleaseMutex(); } catch { }
            _instanceMutex.Dispose();
        }
        base.OnExit(e);
    }
}

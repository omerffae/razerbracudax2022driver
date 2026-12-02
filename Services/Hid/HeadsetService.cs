using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using RazerBarracudaXDriver.Models;

namespace RazerBarracudaXDriver.Services.Hid;

/// <summary>
/// Kulaklık durumunu arka planda izleyen, unsolicited HID olaylarını dinleyen,
/// USB tak-çıkar / uyku uyanma durumlarında otomatik yeniden bağlanan servis.
/// </summary>
public sealed class HeadsetService : IDisposable
{
    private readonly object _stateLock = new();
    private readonly SemaphoreSlim _pollSemaphore = new(1, 1);
    private readonly CancellationTokenSource _cts = new();

    private HeadsetState _state = new();
    private bool _hasLoadedSettingsOnce;
    private int _pollIntervalSeconds = 30;
    private bool _disposed;
    private System.Threading.Timer? _deviceChangeDebounceTimer;
    private bool _everConnectedThisSession;

    public event Action<HeadsetState>? StateChanged;
    public event Action<int, bool, string, int?>? BatteryEventRecorded;

    public HeadsetState CurrentState
    {
        get { lock (_stateLock) return _state.Clone(); }
    }

    public int PollIntervalSeconds
    {
        get => _pollIntervalSeconds;
        set => _pollIntervalSeconds = Math.Clamp(value, 5, 300);
    }

    public void Start()
    {
        Task.Run(() => PollLoopAsync(_cts.Token));
        Task.Run(() => UnsolicitedEventListenerLoop(_cts.Token));
    }

    /// <summary>
    /// Windows WM_DEVICECHANGE geldiğinde çağrılır; USB alıcı sürücüsünün hazırlanması için kısa debounce uygular.
    /// </summary>
    public void NotifyUsbTopologyChanged()
    {
        if (_disposed) return;
        _deviceChangeDebounceTimer?.Dispose();
        _deviceChangeDebounceTimer = new System.Threading.Timer(_ =>
        {
            _hasLoadedSettingsOnce = false;
            _ = RefreshNowAsync(fullSettings: true);
        }, null, 900, Timeout.Infinite);
    }

    public async Task<HeadsetState> RefreshNowAsync(bool fullSettings = true)
    {
        if (_disposed) return CurrentState;
        if (!await _pollSemaphore.WaitAsync(TimeSpan.FromSeconds(12), _cts.Token).ConfigureAwait(false))
            return CurrentState;

        try
        {
            await Task.Run(() => PollOnce(fullSettings || !_hasLoadedSettingsOnce), _cts.Token).ConfigureAwait(false);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            UpdateErrorState($"İletişim hatası: {ex.Message}");
        }
        finally
        {
            _pollSemaphore.Release();
        }

        return CurrentState;
    }

    public async Task<(bool Success, string Message)> ApplyEqPresetAsync(EqPresetId preset)
    {
        return await WriteChangesAsync(
            [(BarracudaProtocol.CmdEqPreset, [(byte)preset])],
            state => state.EqPreset = preset,
            "EQ profili kulaklığa uygulandı.",
            "EQ profili uygulanamadı. Kulaklığın açık ve bağlı olduğundan emin olun.");
    }

    public async Task<(bool Success, string Message)> ApplyCustomEqAsync(int[] bands, bool switchToCustomPreset = true)
    {
        if (bands.Length != 10)
            return (false, "10 bant EQ değeri gereklidir.");

        byte[] raw = bands.Select(b => (byte)Math.Clamp(b, 0, 10)).ToArray();
        var changes = new List<(byte, byte[])> { (BarracudaProtocol.CmdCustomEq, raw) };
        if (switchToCustomPreset)
            changes.Add((BarracudaProtocol.CmdEqPreset, [(byte)EqPresetId.Custom]));

        return await WriteChangesAsync(
            changes,
            state =>
            {
                state.CustomEqBands = raw.Select(b => (int)b).ToArray();
                if (switchToCustomPreset)
                    state.EqPreset = EqPresetId.Custom;
            },
            "Özel 10-bant EQ kulaklığa kaydedildi.",
            "Özel EQ kulaklığa yazılamadı.");
    }

    public async Task<(bool Success, string Message)> ApplyStandbyMinutesAsync(int minutes)
    {
        if (!BarracudaProtocol.ValidStandbyMinutes.Contains(minutes))
            return (false, "Desteklenmeyen otomatik kapanma süresi.");

        return await WriteChangesAsync(
            [(BarracudaProtocol.CmdStandby, [(byte)minutes])],
            state => state.StandbyMinutes = minutes,
            minutes == 0
                ? "Otomatik kapanma kapatıldı."
                : $"Otomatik kapanma {minutes} dakika olarak ayarlandı.",
            "Otomatik kapanma süresi kulaklığa yazılamadı.");
    }

    public async Task<(bool Success, string Message)> ApplyGamingModeAsync(bool enabled)
    {
        return await WriteChangesAsync(
            [(BarracudaProtocol.CmdGamingMode, [(byte)(enabled ? 1 : 0)])],
            state => state.GamingMode = enabled,
            enabled ? "Düşük Gecikme (Oyun Modu) açıldı." : "Düşük Gecikme (Oyun Modu) kapatıldı.",
            "Oyun modu ayarı kulaklığa yazılamadı.");
    }

    public async Task<(bool Success, string Message)> ApplyDoNotDisturbAsync(bool enabled)
    {
        return await WriteChangesAsync(
            [(BarracudaProtocol.CmdDoNotDisturb, [(byte)(enabled ? 1 : 0)])],
            state => state.DoNotDisturb = enabled,
            enabled ? "Rahatsız Etme modu açıldı." : "Rahatsız Etme modu kapatıldı.",
            "Rahatsız Etme ayarı kulaklığa yazılamadı.");
    }

    private async Task<(bool Success, string Message)> WriteChangesAsync(
        IReadOnlyList<(byte Cmd, byte[] Values)> changes,
        Action<HeadsetState> onSuccessMutate,
        string okMessage,
        string failMessage)
    {
        if (_disposed) return (false, "Servis kapatıldı.");
        await _pollSemaphore.WaitAsync(_cts.Token).ConfigureAwait(false);
        try
        {
            ConnectionStatus status = ConnectionStatus.DisconnectedOrOff;
            bool? result = await Task.Run(() =>
                BarracudaProtocol.WriteSettings(changes, out status, _cts.Token), _cts.Token).ConfigureAwait(false);

            if (result == true)
            {
                HeadsetState snapshot;
                lock (_stateLock)
                {
                    onSuccessMutate(_state);
                    _state.LastSeenUtc = DateTime.UtcNow;
                    _state.StatusMessage = okMessage;
                    snapshot = _state.Clone();
                }
                StateChanged?.Invoke(snapshot);
                return (true, okMessage);
            }

            if (result == null)
            {
                HandleOfflineStatus(status, null);
                return (false, status == ConnectionStatus.DongleNotFound
                    ? "2.4 GHz USB alıcı bulunamadı."
                    : "Kulaklık yanıt vermiyor (kapalı veya uyku modunda).");
            }

            return (false, failMessage);
        }
        catch (Exception ex)
        {
            return (false, $"Yazma hatası: {ex.Message}");
        }
        finally
        {
            _pollSemaphore.Release();
        }
    }

    private async Task PollLoopAsync(CancellationToken ct)
    {
        // Başlangıçta hemen tam okuma yap
        await RefreshNowAsync(fullSettings: true).ConfigureAwait(false);

        while (!ct.IsCancellationRequested)
        {
            // Çevrimdışıyken daha hızlı yeniden bağlan (5 sn), bağlıyken ayarlanan aralıkta sorgula
            ConnectionStatus cur = CurrentState.ConnectionStatus;
            int delaySec = cur is ConnectionStatus.Connected or ConnectionStatus.Charging
                ? _pollIntervalSeconds
                : 5;

            try
            {
                await Task.Delay(TimeSpan.FromSeconds(delaySec), ct).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                break;
            }

            bool needFull = !_hasLoadedSettingsOnce || cur is not (ConnectionStatus.Connected or ConnectionStatus.Charging);
            await RefreshNowAsync(fullSettings: needFull).ConfigureAwait(false);
        }
    }

    private void PollOnce(bool fullSettings)
    {
        if (fullSettings)
        {
            HeadsetProtocolSnapshot? snap = BarracudaProtocol.ReadFullSnapshot(out ConnectionStatus fail, out HidDeviceInfo? dongle, _cts.Token);
            if (snap != null)
            {
                ApplyOnlineReading(
                    snap.BatteryPercent, snap.IsCharging, snap.Millivolts,
                    snap.DonglePid, snap.DongleDescription,
                    snap.FirmwareVersion, snap.EqPreset, snap.CustomEqBands,
                    snap.StandbyMinutes, snap.GamingMode, snap.DoNotDisturb);
                _hasLoadedSettingsOnce = true;
                return;
            }
            HandleOfflineStatus(fail, dongle);
        }
        else
        {
            BatteryQuickReading? quick = BarracudaProtocol.ReadBatteryQuick(out ConnectionStatus fail, out HidDeviceInfo? dongle, _cts.Token);
            if (quick != null)
            {
                ApplyOnlineReading(
                    quick.BatteryPercent, quick.IsCharging, quick.Millivolts,
                    quick.DonglePid, quick.DongleDescription);
                return;
            }
            HandleOfflineStatus(fail, dongle);
        }
    }

    private void ApplyOnlineReading(
        int batteryPercent,
        bool isCharging,
        int? millivolts,
        ushort donglePid,
        string dongleDescription,
        string? firmwareVersion = null,
        EqPresetId? eqPreset = null,
        int[]? customEq = null,
        int? standbyMinutes = null,
        bool? gamingMode = null,
        bool? dnd = null)
    {
        HeadsetState snapshot;
        string? historyEvent = null;

        lock (_stateLock)
        {
            bool wasOnline = _state.ConnectionStatus is ConnectionStatus.Connected or ConnectionStatus.Charging;
            bool prevCharging = _state.IsCharging;
            int? prevBat = _state.BatteryPercent;

            _state.ConnectionStatus = isCharging ? ConnectionStatus.Charging : ConnectionStatus.Connected;
            _state.BatteryPercent = batteryPercent;
            _state.IsCharging = isCharging;
            if (millivolts.HasValue) _state.Millivolts = millivolts;
            _state.DonglePid = donglePid;
            _state.DongleDescription = dongleDescription;
            _state.LastSeenUtc = DateTime.UtcNow;
            if (!wasOnline || !_state.ConnectedSinceUtc.HasValue)
                _state.ConnectedSinceUtc = DateTime.UtcNow;

            if (firmwareVersion != null) _state.FirmwareVersion = firmwareVersion;
            if (eqPreset.HasValue) _state.EqPreset = eqPreset.Value;
            if (customEq != null) _state.CustomEqBands = (int[])customEq.Clone();
            if (standbyMinutes.HasValue) _state.StandbyMinutes = standbyMinutes.Value;
            if (gamingMode.HasValue) _state.GamingMode = gamingMode.Value;
            if (dnd.HasValue) _state.DoNotDisturb = dnd.Value;

            _state.StatusMessage = isCharging
                ? "2.4 GHz bağlı — USB-C ile şarj oluyor"
                : "2.4 GHz kablosuz bağlantı aktif";

            _everConnectedThisSession = true;

            if (!wasOnline)
                historyEvent = "Bağlandı";
            else if (!prevCharging && isCharging)
                historyEvent = "Şarj Başladı";
            else if (prevCharging && !isCharging)
                historyEvent = "Şarj Bitti";
            else if (prevBat != batteryPercent)
                historyEvent = isCharging ? "Şarj" : "Deşarj";

            snapshot = _state.Clone();
        }

        StateChanged?.Invoke(snapshot);

        if (historyEvent != null)
            BatteryEventRecorded?.Invoke(batteryPercent, isCharging, historyEvent, millivolts);
    }

    private void HandleOfflineStatus(ConnectionStatus status, HidDeviceInfo? dongle, bool explicitLinkDown = false)
    {
        HeadsetState snapshot;
        string? historyEvent = null;
        int? lastBat;
        int? lastMv;

        lock (_stateLock)
        {
            bool wasOnline = _state.ConnectionStatus is ConnectionStatus.Connected or ConnectionStatus.Charging;
            lastBat = _state.BatteryPercent;
            lastMv = _state.Millivolts;

            if (status == ConnectionStatus.DongleNotFound)
            {
                _state.ConnectionStatus = ConnectionStatus.DongleNotFound;
                _state.DonglePid = null;
                _state.DongleDescription = "2.4 GHz USB Alıcı Algılanmadı";
                _state.StatusMessage = "USB-C / USB-A 2.4 GHz alıcıyı bilgisayara takın";
                _hasLoadedSettingsOnce = false;
            }
            else if (status == ConnectionStatus.UnsupportedDongle)
            {
                ushort? other = BarracudaProtocol.FindUnsupportedKnownDongle();
                _state.ConnectionStatus = ConnectionStatus.UnsupportedDongle;
                _state.DonglePid = other;
                _state.DongleDescription = other.HasValue
                    ? BarracudaProtocol.GetDongleDescription(other.Value)
                    : "Desteklenmeyen Razer Alıcı";
                _state.StatusMessage = "Yalnızca Razer Barracuda X (2022) 0550/0552 alıcıları desteklenir";
                _hasLoadedSettingsOnce = false;
            }
            else
            {
                if (dongle != null)
                {
                    _state.DonglePid = dongle.ProductId;
                    _state.DongleDescription = BarracudaProtocol.GetDongleDescription(dongle.ProductId);
                }

                // Kulaklık bu oturumda daha önce bağlıysa ve alıcı hala takılıysa Uyku Modu veya Kapalı olarak ayırt et
                bool treatAsSleep = (wasOnline || _everConnectedThisSession) &&
                                    (explicitLinkDown || (_state.LastSeenUtc.HasValue && (DateTime.UtcNow - _state.LastSeenUtc.Value).TotalMinutes < 45));

                _state.ConnectionStatus = treatAsSleep ? ConnectionStatus.Sleeping : ConnectionStatus.DisconnectedOrOff;
                _state.IsCharging = false;
                _state.StatusMessage = treatAsSleep
                    ? "2.4 GHz alıcı hazır — Kulaklık uyku modunda veya kapatıldı"
                    : "2.4 GHz alıcı takılı — Kulaklık kapalı, Bluetooth modunda veya menzil dışında";
            }

            if (wasOnline)
                historyEvent = _state.ConnectionStatus == ConnectionStatus.Sleeping ? "Uyku / Bağlantı Kesildi" : "Bağlantı Kesildi";

            snapshot = _state.Clone();
        }

        StateChanged?.Invoke(snapshot);

        if (historyEvent != null && lastBat.HasValue)
            BatteryEventRecorded?.Invoke(lastBat.Value, false, historyEvent, lastMv);
    }

    private void UpdateErrorState(string msg)
    {
        HeadsetState snapshot;
        lock (_stateLock)
        {
            _state.StatusMessage = msg;
            snapshot = _state.Clone();
        }
        StateChanged?.Invoke(snapshot);
    }

    /// <summary>
    /// Ayrı salt-okunur HID tutamacı üzerinden kulaklıktan gelen anlık bildirimleri dinler
    /// (kablo tak/çıkar, pil yüzdesi değişimi, kablosuz link açıldı/kapandı).
    /// </summary>
    private void UnsolicitedEventListenerLoop(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            HidDeviceInfo? info = BarracudaProtocol.FindControlInterfaces().FirstOrDefault();
            if (info == null)
            {
                ct.WaitHandle.WaitOne(3000);
                continue;
            }

            byte reportId = BarracudaProtocol.GetReportId(info.ProductId);
            var assembler = new BarracudaProtocol.FrameAssembler();

            try
            {
                using var listener = new HidDeviceSession(info, readOnly: true);
                while (!ct.IsCancellationRequested)
                {
                    byte[]? report = listener.Read(5000, ct);
                    if (report == null) continue;

                    byte[] chunk = BarracudaProtocol.ExtractChunk(report, reportId);
                    if (chunk.Length == 0) continue;

                    foreach (byte[] frame in assembler.Feed(chunk))
                    {
                        UnsolicitedHeadsetEvent? ev = BarracudaProtocol.ParseUnsolicitedEvent(frame);
                        if (ev != null)
                            HandleUnsolicitedEvent(ev, info);
                    }
                }
            }
            catch (OperationCanceledException)
            {
                break;
            }
            catch (IOException)
            {
                // Alıcı çıkarıldıysa kısa süre bekle ve otomatik yeniden bağlan
                ct.WaitHandle.WaitOne(2500);
            }
            catch
            {
                ct.WaitHandle.WaitOne(3000);
            }
        }
    }

    private void HandleUnsolicitedEvent(UnsolicitedHeadsetEvent ev, HidDeviceInfo dongle)
    {
        switch (ev.CommandId)
        {
            case BarracudaProtocol.CmdBattery when ev.Value <= 100:
                ApplyOnlineReading(
                    ev.Value, CurrentState.IsCharging, CurrentState.Millivolts,
                    dongle.ProductId, BarracudaProtocol.GetDongleDescription(dongle.ProductId));
                break;

            case BarracudaProtocol.CmdCable:
                bool charging = ev.Value == 0x01;
                int pct = CurrentState.BatteryPercent ?? 0;
                if (CurrentState.BatteryPercent.HasValue)
                {
                    ApplyOnlineReading(
                        pct, charging, CurrentState.Millivolts,
                        dongle.ProductId, BarracudaProtocol.GetDongleDescription(dongle.ProductId));
                }
                else
                {
                    _ = RefreshNowAsync(fullSettings: true);
                }
                break;

            case BarracudaProtocol.CmdLinkEvent:
                if (ev.Value == 0x00)
                {
                    HandleOfflineStatus(ConnectionStatus.DisconnectedOrOff, dongle, explicitLinkDown: true);
                }
                else
                {
                    _hasLoadedSettingsOnce = false;
                    _ = RefreshNowAsync(fullSettings: true);
                }
                break;
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _deviceChangeDebounceTimer?.Dispose();
        _cts.Cancel();
        _cts.Dispose();
        _pollSemaphore.Dispose();
    }
}

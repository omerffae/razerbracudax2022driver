using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using RazerBarracudaXDriver.Models;

namespace RazerBarracudaXDriver.Services.Audio;

/// <summary>
/// Windows Core Audio (WASAPI) üzerinden "Razer Barracuda X" çıkış sesi ve mikrofonunu
/// gerçek zamanlı ve çift yönlü olarak kontrol eder; cihaz tak-çıkar olaylarında otomatik yeniden bağlanır.
/// </summary>
public sealed class AudioControlService : IDisposable
{
    private const uint CLSCTX_ALL = 23;
    private const uint STGM_READ = 0;
    private static readonly Guid IID_IAudioEndpointVolume = new("5CDF2C82-841E-4546-9722-0CF74078229A");
    private static readonly Guid EventContextGuid = new("D31A5E8A-4B8F-42B1-95D4-7345A91D0550");

    private readonly object _lock = new();
    private IMMDeviceEnumerator? _enumerator;
    private NotificationClient? _deviceCallback;

    private IAudioEndpointVolume? _outputVolume;
    private VolumeCallback? _outputVolCallback;
    private string _outputId = string.Empty;
    private string _outputName = "Razer Barracuda X Bulunamadı";
    private bool _isBarracudaOutput;

    private IAudioEndpointVolume? _inputVolume;
    private VolumeCallback? _inputVolCallback;
    private string _inputId = string.Empty;
    private string _inputName = "Razer Barracuda X Mikrofon Bulunamadı";
    private bool _isBarracudaInput;

    private string _preferredOutputId = string.Empty;
    private string _preferredInputId = string.Empty;

    private System.Threading.Timer? _rebindDebounceTimer;
    private bool _disposed;

    public event Action<AudioDeviceSnapshot>? AudioStateChanged;

    public AudioControlService()
    {
        try
        {
            _enumerator = (IMMDeviceEnumerator)new MMDeviceEnumeratorComObject();
            _deviceCallback = new NotificationClient(ScheduleRebind);
            _enumerator.RegisterEndpointNotificationCallback(_deviceCallback);
            RebindEndpoints();
        }
        catch
        {
            // Core Audio başlatılamazsa güvenli şekilde devre dışı bırak
        }
    }

    public void SetPreferredDevices(string? outputId, string? inputId)
    {
        lock (_lock)
        {
            _preferredOutputId = outputId ?? string.Empty;
            _preferredInputId = inputId ?? string.Empty;
        }
        RebindEndpoints();
    }

    public List<AudioEndpointItem> GetActiveEndpoints(bool isCapture)
    {
        var list = new List<AudioEndpointItem>();
        lock (_lock)
        {
            if (_enumerator == null) return list;
            try
            {
                EDataFlow flow = isCapture ? EDataFlow.eCapture : EDataFlow.eRender;
                if (_enumerator.EnumAudioEndpoints(flow, DeviceState.Active, out IMMDeviceCollection col) != 0 || col == null)
                    return list;

                try
                {
                    col.GetCount(out uint count);
                    for (uint i = 0; i < count; i++)
                    {
                        if (col.Item(i, out IMMDevice dev) != 0 || dev == null) continue;
                        try
                        {
                            dev.GetId(out string id);
                            string name = ReadDeviceName(dev);
                            list.Add(new AudioEndpointItem
                            {
                                Id = id ?? string.Empty,
                                Name = name,
                                IsBarracuda = IsBarracudaName(name)
                            });
                        }
                        finally
                        {
                            Marshal.ReleaseComObject(dev);
                        }
                    }
                }
                finally
                {
                    Marshal.ReleaseComObject(col);
                }
            }
            catch
            {
                // Sessizce boş liste dön
            }
        }
        return list.OrderByDescending(x => x.IsBarracuda).ThenBy(x => x.Name).ToList();
    }

    public AudioDeviceSnapshot GetSnapshot()
    {
        lock (_lock)
        {
            var snap = new AudioDeviceSnapshot
            {
                OutputAvailable = _outputVolume != null,
                OutputDeviceName = _outputName,
                OutputDeviceId = _outputId,
                IsBarracudaOutput = _isBarracudaOutput,
                InputAvailable = _inputVolume != null,
                InputDeviceName = _inputName,
                InputDeviceId = _inputId,
                IsBarracudaInput = _isBarracudaInput
            };

            if (_outputVolume != null)
            {
                try
                {
                    if (_outputVolume.GetMasterVolumeLevelScalar(out float vol) == 0)
                        snap.OutputVolumePercent = Math.Clamp((int)Math.Round(vol * 100f), 0, 100);
                    if (_outputVolume.GetMute(out bool muted) == 0)
                        snap.OutputMuted = muted;
                }
                catch { }
            }

            if (_inputVolume != null)
            {
                try
                {
                    if (_inputVolume.GetMasterVolumeLevelScalar(out float vol) == 0)
                        snap.InputVolumePercent = Math.Clamp((int)Math.Round(vol * 100f), 0, 100);
                    if (_inputVolume.GetMute(out bool muted) == 0)
                        snap.InputMuted = muted;
                }
                catch { }
            }

            return snap;
        }
    }

    public void SetOutputVolume(int percent, bool autoUnmuteIfPositive = true)
    {
        percent = Math.Clamp(percent, 0, 100);
        lock (_lock)
        {
            if (_outputVolume == null) return;
            try
            {
                Guid ctx = EventContextGuid;
                _outputVolume.SetMasterVolumeLevelScalar(percent / 100f, ref ctx);
                if (autoUnmuteIfPositive && percent > 0 &&
                    _outputVolume.GetMute(out bool muted) == 0 && muted)
                {
                    _outputVolume.SetMute(false, ref ctx);
                }
            }
            catch { }
        }
        RaiseChanged();
    }

    public void StepOutputVolume(int deltaPercent)
    {
        AudioDeviceSnapshot snap = GetSnapshot();
        if (!snap.OutputAvailable) return;
        SetOutputVolume(snap.OutputVolumePercent + deltaPercent, autoUnmuteIfPositive: deltaPercent > 0);
    }

    public bool ToggleOutputMute()
    {
        bool next = false;
        lock (_lock)
        {
            if (_outputVolume == null) return false;
            try
            {
                _outputVolume.GetMute(out bool current);
                next = !current;
                Guid ctx = EventContextGuid;
                _outputVolume.SetMute(next, ref ctx);
            }
            catch { }
        }
        RaiseChanged();
        return next;
    }

    public void SetOutputMute(bool mute)
    {
        lock (_lock)
        {
            if (_outputVolume == null) return;
            try
            {
                Guid ctx = EventContextGuid;
                _outputVolume.SetMute(mute, ref ctx);
            }
            catch { }
        }
        RaiseChanged();
    }

    public void SetInputVolume(int percent)
    {
        percent = Math.Clamp(percent, 0, 100);
        lock (_lock)
        {
            if (_inputVolume == null) return;
            try
            {
                Guid ctx = EventContextGuid;
                _inputVolume.SetMasterVolumeLevelScalar(percent / 100f, ref ctx);
            }
            catch { }
        }
        RaiseChanged();
    }

    public bool ToggleInputMute()
    {
        bool next = false;
        lock (_lock)
        {
            if (_inputVolume == null)
            {
                // Mikrofon henüz bağlanmadıysa yeniden bağlamayı dene
                if (_enumerator != null)
                {
                    BindFlow(EDataFlow.eCapture, _preferredInputId,
                        ref _inputVolume, ref _inputVolCallback,
                        ref _inputId, ref _inputName, ref _isBarracudaInput);
                }
            }

            if (_inputVolume == null) return false;
            try
            {
                _inputVolume.GetMute(out bool current);
                next = !current;
                Guid ctx = EventContextGuid;
                _inputVolume.SetMute(next, ref ctx);
                _inputVolume.GetMute(out next);
            }
            catch { }
        }
        RaiseChanged();
        return next;
    }

    public void SetInputMute(bool mute)
    {
        lock (_lock)
        {
            if (_inputVolume == null) return;
            try
            {
                Guid ctx = EventContextGuid;
                _inputVolume.SetMute(mute, ref ctx);
            }
            catch { }
        }
        RaiseChanged();
    }

    public void RebindEndpoints()
    {
        if (_disposed) return;

        lock (_lock)
        {
            ReleaseVolumeEndpoint(ref _outputVolume, ref _outputVolCallback);
            ReleaseVolumeEndpoint(ref _inputVolume, ref _inputVolCallback);

            _outputId = string.Empty;
            _outputName = "Razer Barracuda X Çıkışı Bulunamadı";
            _isBarracudaOutput = false;

            _inputId = string.Empty;
            _inputName = "Razer Barracuda X Mikrofon Bulunamadı";
            _isBarracudaInput = false;

            if (_enumerator != null)
            {
                BindFlow(EDataFlow.eRender, _preferredOutputId,
                    ref _outputVolume, ref _outputVolCallback,
                    ref _outputId, ref _outputName, ref _isBarracudaOutput);

                BindFlow(EDataFlow.eCapture, _preferredInputId,
                    ref _inputVolume, ref _inputVolCallback,
                    ref _inputId, ref _inputName, ref _isBarracudaInput);
            }
        }

        RaiseChanged();
    }

    private void BindFlow(
        EDataFlow flow,
        string preferredId,
        ref IAudioEndpointVolume? volumeSlot,
        ref VolumeCallback? callbackSlot,
        ref string idSlot,
        ref string nameSlot,
        ref bool isBarracudaSlot)
    {
        if (_enumerator == null) return;

        IMMDevice? selected = null;
        string selectedName = string.Empty;
        string selectedId = string.Empty;
        bool selectedIsBarracuda = false;

        try
        {
            if (_enumerator.EnumAudioEndpoints(flow, DeviceState.Active, out IMMDeviceCollection col) == 0 && col != null)
            {
                try
                {
                    col.GetCount(out uint count);
                    IMMDevice? preferredMatch = null;
                    string preferredName = string.Empty;
                    IMMDevice? barracudaMatch = null;
                    string barracudaName = string.Empty;
                    string barracudaId = string.Empty;

                    for (uint i = 0; i < count; i++)
                    {
                        if (col.Item(i, out IMMDevice dev) != 0 || dev == null) continue;
                        dev.GetId(out string id);
                        string name = ReadDeviceName(dev);

                        if (!string.IsNullOrEmpty(preferredId) &&
                            string.Equals(id, preferredId, StringComparison.OrdinalIgnoreCase))
                        {
                            preferredMatch = dev;
                            preferredName = name;
                            continue;
                        }

                        if (barracudaMatch == null && IsBarracudaName(name))
                        {
                            barracudaMatch = dev;
                            barracudaName = name;
                            barracudaId = id;
                            continue;
                        }

                        Marshal.ReleaseComObject(dev);
                    }

                    if (preferredMatch != null)
                    {
                        selected = preferredMatch;
                        selectedId = preferredId;
                        selectedName = preferredName;
                        selectedIsBarracuda = IsBarracudaName(preferredName);
                        if (barracudaMatch != null) Marshal.ReleaseComObject(barracudaMatch);
                    }
                    else if (barracudaMatch != null)
                    {
                        selected = barracudaMatch;
                        selectedId = barracudaId;
                        selectedName = barracudaName;
                        selectedIsBarracuda = true;
                    }
                }
                finally
                {
                    Marshal.ReleaseComObject(col);
                }
            }

            // Razer Barracuda X aktif değilse varsayılan Windows cihazına nazikçe bağlan (UI bilgisinde belirtilecek)
            if (selected == null &&
                _enumerator.GetDefaultAudioEndpoint(flow, ERole.eMultimedia, out IMMDevice defDev) == 0 &&
                defDev != null)
            {
                selected = defDev;
                defDev.GetId(out selectedId);
                selectedName = ReadDeviceName(defDev);
                selectedIsBarracuda = IsBarracudaName(selectedName);
            }

            if (selected != null)
            {
                Guid iid = IID_IAudioEndpointVolume;
                if (selected.Activate(ref iid, CLSCTX_ALL, IntPtr.Zero, out object volObj) == 0 &&
                    volObj is IAudioEndpointVolume endpointVol)
                {
                    volumeSlot = endpointVol;
                    callbackSlot = new VolumeCallback(RaiseChanged);
                    endpointVol.RegisterControlChangeNotify(callbackSlot);
                    idSlot = selectedId;
                    nameSlot = selectedName;
                    isBarracudaSlot = selectedIsBarracuda;
                }
            }
        }
        catch
        {
            // Cihaz bağlanamazsa güvenli şekilde atla
        }
        finally
        {
            if (selected != null)
                Marshal.ReleaseComObject(selected);
        }
    }

    private void ScheduleRebind()
    {
        if (_disposed) return;
        _rebindDebounceTimer?.Dispose();
        _rebindDebounceTimer = new System.Threading.Timer(_ => RebindEndpoints(), null, 500, Timeout.Infinite);
    }

    private void RaiseChanged()
    {
        if (_disposed) return;
        AudioStateChanged?.Invoke(GetSnapshot());
    }

    private static bool IsBarracudaName(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return false;
        return name.Contains("Barracuda X", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("Razer Barracuda", StringComparison.OrdinalIgnoreCase);
    }

    private static string ReadDeviceName(IMMDevice dev)
    {
        try
        {
            if (dev.OpenPropertyStore(STGM_READ, out IPropertyStore store) != 0 || store == null)
                return "Bilinmeyen Ses Cihazı";

            try
            {
                PROPERTYKEY key = PROPERTYKEY.PKEY_Device_FriendlyName;
                if (store.GetValue(ref key, out PROPVARIANT pv) == 0)
                {
                    string? val = pv.GetStringValue();
                    Ole32Native.PropVariantClear(ref pv);
                    if (!string.IsNullOrWhiteSpace(val)) return val;
                }

                PROPERTYKEY descKey = PROPERTYKEY.PKEY_Device_DeviceDesc;
                if (store.GetValue(ref descKey, out PROPVARIANT pv2) == 0)
                {
                    string? val2 = pv2.GetStringValue();
                    Ole32Native.PropVariantClear(ref pv2);
                    if (!string.IsNullOrWhiteSpace(val2)) return val2;
                }
            }
            finally
            {
                Marshal.ReleaseComObject(store);
            }
        }
        catch { }

        return "Ses Cihazı";
    }

    private static void ReleaseVolumeEndpoint(ref IAudioEndpointVolume? vol, ref VolumeCallback? cb)
    {
        if (vol != null)
        {
            try
            {
                if (cb != null) vol.UnregisterControlChangeNotify(cb);
                Marshal.ReleaseComObject(vol);
            }
            catch { }
            vol = null;
        }
        cb = null;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _rebindDebounceTimer?.Dispose();

        lock (_lock)
        {
            ReleaseVolumeEndpoint(ref _outputVolume, ref _outputVolCallback);
            ReleaseVolumeEndpoint(ref _inputVolume, ref _inputVolCallback);

            if (_enumerator != null)
            {
                try
                {
                    if (_deviceCallback != null)
                        _enumerator.UnregisterEndpointNotificationCallback(_deviceCallback);
                    Marshal.ReleaseComObject(_enumerator);
                }
                catch { }
                _enumerator = null;
            }
            _deviceCallback = null;
        }
    }

    private sealed class VolumeCallback(Action onChange) : IAudioEndpointVolumeCallback
    {
        public int OnNotify(IntPtr pNotifyData)
        {
            onChange();
            return 0;
        }
    }

    private sealed class NotificationClient(Action onTopologyChange) : IMMNotificationClient
    {
        public int OnDeviceStateChanged(string deviceId, DeviceState newState) { onTopologyChange(); return 0; }
        public int OnDeviceAdded(string pwstrDeviceId) { onTopologyChange(); return 0; }
        public int OnDeviceRemoved(string deviceId) { onTopologyChange(); return 0; }
        public int OnDefaultDeviceChanged(EDataFlow flow, ERole role, string defaultDeviceId) { onTopologyChange(); return 0; }
        public int OnPropertyValueChanged(string pwstrDeviceId, PROPERTYKEY key) => 0;
    }
}

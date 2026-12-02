using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;

namespace RazerBarracudaXDriver.Services.Audio;

/// <summary>
/// %100 pasif Windows WASAPI IAudioMeterInformation monitörü.
/// HİÇBİR waveIn / ses yakalama akışı açmaz — kulaklıkta tıp-tıp/çıtırtı sesi veya RF mod değişimi
/// kesinlikle oluşturmaz. Hem çıkış sesi canlı görselleştirici seviyesini hem de mikrofon aktifken
/// kulaklığın arkasındaki fiziksel mute tuşunu (dijital sıfır kesintisi) sıfır ses artefaktıyla izler.
/// </summary>
public sealed class PhysicalMicMonitor : IDisposable
{
    private const uint CLSCTX_ALL = 23;
    private static readonly Guid IID_IAudioMeterInformation = new("C02216F6-8C67-4B5B-9D00-D008E73E0064");

    private readonly object _lock = new();
    private readonly CancellationTokenSource _cts = new();

    private IMMDeviceEnumerator? _enumerator;
    private IAudioMeterInformation? _inputMeter;
    private IAudioMeterInformation? _outputMeter;
    private string _boundInputId = string.Empty;
    private string _boundOutputId = string.Empty;
    private string _targetInputId = string.Empty;
    private string _targetOutputId = string.Empty;

    private volatile bool _enabled = true;
    private volatile bool _headsetOnline;
    private volatile bool _softwareMicMuted;
    private volatile int _inputVolume = 100;
    private volatile bool _hardwareMuted;
    private double _liveMicLevel;
    private double _liveOutputLevel;
    private bool _hasObservedMicSignal;
    private int _consecutiveZeroTicks;
    private bool _disposed;

    public bool IsHardwareMuted => _hardwareMuted;
    public double LiveLevel => _liveMicLevel;
    public double LiveOutputLevel => _liveOutputLevel;

    /// <summary>Params: (hardwareMicMuted, liveMicLevel 0..1, liveOutputLevel 0..1)</summary>
    public event Action<bool, double, double>? LevelsUpdated;

    public void Start()
    {
        Task.Run(() => MonitorLoopAsync(_cts.Token));
    }

    public void UpdateContext(
        bool enabled,
        bool headsetOnline,
        bool softwareMicMuted,
        int inputVolumePercent,
        string? inputDeviceId,
        string? outputDeviceId)
    {
        _enabled = enabled;
        _headsetOnline = headsetOnline;
        _softwareMicMuted = softwareMicMuted;
        _inputVolume = inputVolumePercent;

        lock (_lock)
        {
            _targetInputId = inputDeviceId ?? string.Empty;
            _targetOutputId = outputDeviceId ?? string.Empty;
        }

        if (!enabled || !headsetOnline || softwareMicMuted || inputVolumePercent <= 0)
        {
            _consecutiveZeroTicks = 0;
            bool changed = _hardwareMuted || _liveMicLevel > 0.001;
            _hardwareMuted = false;
            _liveMicLevel = 0;
            if (changed)
                LevelsUpdated?.Invoke(false, 0, _liveOutputLevel);
        }
    }

    private async Task MonitorLoopAsync(CancellationToken ct)
    {
        try
        {
            _enumerator = (IMMDeviceEnumerator)new MMDeviceEnumeratorComObject();
        }
        catch
        {
            return;
        }

        while (!ct.IsCancellationRequested)
        {
            try
            {
                EnsureMetersBound();

                // 1. Pasif Çıkış Sesi Canlı Seviyesi (modern ses çizgileri için)
                double outLevel = 0;
                IAudioMeterInformation? outMeter;
                IAudioMeterInformation? inMeter;
                lock (_lock)
                {
                    outMeter = _outputMeter;
                    inMeter = _inputMeter;
                }

                if (outMeter != null)
                {
                    try
                    {
                        if (outMeter.GetPeakValue(out float outPeak) == 0)
                            outLevel = NormalizePeak(outPeak, sensitivity: 1.0);
                    }
                    catch
                    {
                        ReleaseMeter(isInput: false);
                    }
                }

                // 2. Pasif Mikrofon & Fiziksel Kulaklık Mute Tuşu Algılama
                double micLevel = 0;
                bool nextHwMuted = _hardwareMuted;

                if (_enabled && _headsetOnline && !_softwareMicMuted && _inputVolume > 0 && inMeter != null)
                {
                    try
                    {
                        if (inMeter.GetPeakValue(out float inPeak) == 0)
                        {
                            if (inPeak > 0.000001f)
                            {
                                _hasObservedMicSignal = true;
                                _consecutiveZeroTicks = 0;
                                nextHwMuted = false;
                                micLevel = NormalizePeak(inPeak, sensitivity: 2.2);
                            }
                            else
                            {
                                // Kulaklık mikrofon akışı canlı gürültü tabanı üretirken fiziksel mute tuşuna
                                // basıldığında peak değeri anında kesin 0.000000'a düşer.
                                if (_hasObservedMicSignal)
                                {
                                    _consecutiveZeroTicks++;
                                    if (_consecutiveZeroTicks >= 4) // ~480 ms kesin dijital sıfır
                                        nextHwMuted = true;
                                }
                                micLevel = 0;
                            }
                        }
                    }
                    catch
                    {
                        ReleaseMeter(isInput: true);
                    }
                }
                else
                {
                    _consecutiveZeroTicks = 0;
                    nextHwMuted = false;
                    micLevel = 0;
                }

                bool hwChanged = nextHwMuted != _hardwareMuted;
                bool micChanged = Math.Abs(micLevel - _liveMicLevel) >= 0.015 || (micLevel == 0 && _liveMicLevel > 0);
                bool outChanged = Math.Abs(outLevel - _liveOutputLevel) >= 0.015 || (outLevel == 0 && _liveOutputLevel > 0);

                _hardwareMuted = nextHwMuted;
                _liveMicLevel = micLevel;
                _liveOutputLevel = outLevel;

                if (hwChanged || micChanged || outChanged)
                    LevelsUpdated?.Invoke(nextHwMuted, micLevel, outLevel);
            }
            catch
            {
                // Cihaz çıkarılırsa sessizce bekle ve sonraki turda yeniden bağlan
            }

            try
            {
                await Task.Delay(120, ct).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                break;
            }
        }
    }

    private void EnsureMetersBound()
    {
        lock (_lock)
        {
            if (_enumerator == null) return;

            if (!string.Equals(_boundInputId, _targetInputId, StringComparison.OrdinalIgnoreCase))
            {
                ReleaseMeterLocked(isInput: true);
                _hasObservedMicSignal = false;
                _consecutiveZeroTicks = 0;
                if (!string.IsNullOrEmpty(_targetInputId))
                {
                    _inputMeter = ActivateMeterLocked(_targetInputId);
                    _boundInputId = _targetInputId;
                }
            }

            if (!string.Equals(_boundOutputId, _targetOutputId, StringComparison.OrdinalIgnoreCase))
            {
                ReleaseMeterLocked(isInput: false);
                if (!string.IsNullOrEmpty(_targetOutputId))
                {
                    _outputMeter = ActivateMeterLocked(_targetOutputId);
                    _boundOutputId = _targetOutputId;
                }
            }
        }
    }

    private IAudioMeterInformation? ActivateMeterLocked(string deviceId)
    {
        if (_enumerator == null || string.IsNullOrEmpty(deviceId)) return null;
        try
        {
            if (_enumerator.GetDevice(deviceId, out IMMDevice dev) != 0 || dev == null)
                return null;
            try
            {
                Guid iid = IID_IAudioMeterInformation;
                if (dev.Activate(ref iid, CLSCTX_ALL, IntPtr.Zero, out object obj) == 0 &&
                    obj is IAudioMeterInformation meter)
                {
                    return meter;
                }
            }
            finally
            {
                Marshal.ReleaseComObject(dev);
            }
        }
        catch { }
        return null;
    }

    private void ReleaseMeter(bool isInput)
    {
        lock (_lock) ReleaseMeterLocked(isInput);
    }

    private void ReleaseMeterLocked(bool isInput)
    {
        if (isInput)
        {
            if (_inputMeter != null)
            {
                try { Marshal.ReleaseComObject(_inputMeter); } catch { }
                _inputMeter = null;
            }
            _boundInputId = string.Empty;
        }
        else
        {
            if (_outputMeter != null)
            {
                try { Marshal.ReleaseComObject(_outputMeter); } catch { }
                _outputMeter = null;
            }
            _boundOutputId = string.Empty;
        }
    }

    private static double NormalizePeak(float peak, double sensitivity)
    {
        if (peak <= 0.00005f) return 0;
        double scaled = Math.Pow(Math.Clamp(peak * sensitivity, 0.0, 1.0), 0.55);
        return Math.Clamp(scaled, 0.0, 1.0);
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _cts.Cancel();
        _cts.Dispose();

        lock (_lock)
        {
            ReleaseMeterLocked(isInput: true);
            ReleaseMeterLocked(isInput: false);
            if (_enumerator != null)
            {
                try { Marshal.ReleaseComObject(_enumerator); } catch { }
                _enumerator = null;
            }
        }
    }
}

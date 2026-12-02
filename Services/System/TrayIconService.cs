using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Text;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using RazerBarracudaXDriver.Models;

namespace RazerBarracudaXDriver.Services.Platform;

/// <summary>
/// Sağ alt sistem tepsisinde canlı pil yüzdesi gösteren dinamik ikon, temaya uyumlu (Razer Koyu / Ceren Pembe)
/// sağ tık menüsü ve pil uyarı masaüstü bildirimlerini yönetir.
/// </summary>
public sealed class TrayIconService : IDisposable
{
    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool DestroyIcon(IntPtr hIcon);

    private readonly NotifyIcon _notifyIcon;
    private readonly ContextMenuStrip _menu;
    private readonly ToolStripMenuItem _headerItem;
    private readonly ToolStripMenuItem _eqMenu;
    private readonly ToolStripMenuItem _eqFlatItem;
    private readonly ToolStripMenuItem _eqGameItem;
    private readonly ToolStripMenuItem _eqMusicItem;
    private readonly ToolStripMenuItem _eqMovieItem;
    private readonly ToolStripMenuItem _eqCustomItem;
    private readonly ToolStripMenuItem _outputMuteItem;
    private readonly ToolStripMenuItem _micMuteItem;

    private IntPtr _currentIconHandle = IntPtr.Zero;
    private Icon? _currentIcon;

    private bool _lowBatteryNotified;
    private bool _fullChargeNotified;
    private bool _isCerenTheme;
    private bool _disposed;

    public event Action? ShowWindowRequested;
    public event Action? RefreshRequested;
    public event Action? ExitRequested;
    public event Action<EqPresetId>? EqPresetSelected;
    public event Action? ToggleOutputMuteRequested;
    public event Action? ToggleMicMuteRequested;

    public TrayIconService()
    {
        _menu = new ContextMenuStrip { ShowImageMargin = true };

        _headerItem = new ToolStripMenuItem("Razer Barracuda X • Bağlanıyor...")
        {
            Enabled = false,
            Font = new Font("Segoe UI", 9f, FontStyle.Bold)
        };

        var openItem = new ToolStripMenuItem("Kontrol Panelini Aç");
        openItem.Click += (_, _) => ShowWindowRequested?.Invoke();

        _eqMenu = new ToolStripMenuItem("Hazır EQ Profili");
        _eqFlatItem = CreateEqItem("Düz (Varsayılan)", EqPresetId.Flat);
        _eqGameItem = CreateEqItem("Oyun", EqPresetId.Game);
        _eqMusicItem = CreateEqItem("Müzik", EqPresetId.Music);
        _eqMovieItem = CreateEqItem("Sinema", EqPresetId.Movie);
        _eqCustomItem = CreateEqItem("Özel EQ", EqPresetId.Custom);
        _eqMenu.DropDownItems.AddRange([_eqFlatItem, _eqGameItem, _eqMusicItem, _eqMovieItem, _eqCustomItem]);

        _outputMuteItem = new ToolStripMenuItem("Çıkış Sesini Sessize Al");
        _outputMuteItem.Click += (_, _) => ToggleOutputMuteRequested?.Invoke();

        _micMuteItem = new ToolStripMenuItem("Mikrofonu Kapat");
        _micMuteItem.Click += (_, _) => ToggleMicMuteRequested?.Invoke();

        var refreshItem = new ToolStripMenuItem("Bağlantıyı Yenile");
        refreshItem.Click += (_, _) => RefreshRequested?.Invoke();

        var exitItem = new ToolStripMenuItem("Çıkış");
        exitItem.Click += (_, _) => ExitRequested?.Invoke();

        _menu.Items.Add(_headerItem);
        _menu.Items.Add(new ToolStripSeparator());
        _menu.Items.Add(openItem);
        _menu.Items.Add(_eqMenu);
        _menu.Items.Add(_outputMuteItem);
        _menu.Items.Add(_micMuteItem);
        _menu.Items.Add(refreshItem);
        _menu.Items.Add(new ToolStripSeparator());
        _menu.Items.Add(exitItem);

        ApplyMenuTheme(ceren: false);

        _notifyIcon = new NotifyIcon
        {
            Visible = true,
            Text = "Razer Barracuda X (2022) Driver",
            ContextMenuStrip = _menu
        };

        _notifyIcon.MouseClick += (_, e) =>
        {
            if (e.Button == MouseButtons.Left)
                ShowWindowRequested?.Invoke();
        };

        ApplyTrayIcon(null, false, ConnectionStatus.DongleNotFound, 20);
    }

    private ToolStripMenuItem CreateEqItem(string title, EqPresetId preset)
    {
        var item = new ToolStripMenuItem(title);
        item.Click += (_, _) => EqPresetSelected?.Invoke(preset);
        return item;
    }

    private void ApplyMenuTheme(bool ceren)
    {
        Color bg = ceren ? Color.FromArgb(255, 247, 250) : Color.FromArgb(20, 24, 31);
        Color fg = ceren ? Color.FromArgb(59, 24, 44) : Color.FromArgb(238, 242, 246);
        Color hover = ceren ? Color.FromArgb(252, 222, 236) : Color.FromArgb(35, 44, 56);
        Color border = ceren ? Color.FromArgb(243, 196, 215) : Color.FromArgb(42, 52, 66);

        _menu.Renderer = new ToolStripProfessionalRenderer(new ThemedMenuColorTable(bg, hover, border));
        _menu.BackColor = bg;
        _menu.ForeColor = fg;
        _eqMenu.DropDown.BackColor = bg;
        _eqMenu.DropDown.ForeColor = fg;
        foreach (ToolStripItem item in _eqMenu.DropDownItems)
        {
            item.BackColor = bg;
            item.ForeColor = fg;
        }
    }

    public void UpdateState(HeadsetState state, AudioDeviceSnapshot audio, AppSettings settings)
    {
        if (_disposed) return;

        bool ceren = string.Equals(settings.ThemeName, ThemeManager.Ceren, StringComparison.OrdinalIgnoreCase);
        if (_isCerenTheme != ceren)
        {
            _isCerenTheme = ceren;
            ApplyMenuTheme(ceren);
        }

        bool isOnline = state.ConnectionStatus is ConnectionStatus.Connected or ConnectionStatus.Charging;
        ApplyTrayIcon(isOnline ? state.BatteryPercent : null, state.IsCharging, state.ConnectionStatus, settings.LowBatteryThreshold);

        string statusLabel = state.ConnectionStatus switch
        {
            ConnectionStatus.Connected => $"%{state.BatteryPercent ?? 0} • Bağlı (2.4 GHz)",
            ConnectionStatus.Charging => $"%{state.BatteryPercent ?? 0} • Şarj Oluyor",
            ConnectionStatus.Sleeping => "Uyku Modunda",
            ConnectionStatus.DisconnectedOrOff => "Kapalı / Bağlı Değil",
            ConnectionStatus.UnsupportedDongle => "Desteklenmeyen Alıcı",
            _ => "USB Alıcı Takılı Değil"
        };

        _headerItem.Text = $"Barracuda X • {statusLabel}";

        string tooltip = $"Razer Barracuda X (2022)\n{statusLabel}";
        if (audio.OutputAvailable)
            tooltip += $"\nSes: {(audio.OutputMuted ? "Sessiz" : $"%{audio.OutputVolumePercent}")}";
        _notifyIcon.Text = tooltip.Length > 63 ? tooltip[..63] : tooltip;

        _eqMenu.Enabled = isOnline;
        _eqFlatItem.Checked = state.EqPreset == EqPresetId.Flat;
        _eqGameItem.Checked = state.EqPreset == EqPresetId.Game;
        _eqMusicItem.Checked = state.EqPreset == EqPresetId.Music;
        _eqMovieItem.Checked = state.EqPreset == EqPresetId.Movie;
        _eqCustomItem.Checked = state.EqPreset == EqPresetId.Custom;

        _outputMuteItem.Text = audio.OutputMuted ? "Çıkış Sesini Aç" : $"Çıkış Sesini Sessize Al (%{audio.OutputVolumePercent})";
        _micMuteItem.Text = audio.HardwareMicMuted
            ? "Mikrofon Kapalı (Kulaklık Tuşu)"
            : (audio.InputMuted ? "Mikrofonu Aç" : "Mikrofonu Sessize Al");

        EvaluateBatteryNotifications(state, settings);
    }

    public void ShowNotification(string title, string message, ToolTipIcon icon = ToolTipIcon.Info)
    {
        if (_disposed) return;
        _notifyIcon.ShowBalloonTip(5000, title, message, icon);
    }

    public void ResetNotificationLatches()
    {
        _lowBatteryNotified = false;
        _fullChargeNotified = false;
    }

    private void EvaluateBatteryNotifications(HeadsetState state, AppSettings settings)
    {
        if (state.ConnectionStatus is not (ConnectionStatus.Connected or ConnectionStatus.Charging) || !state.BatteryPercent.HasValue)
            return;

        int pct = state.BatteryPercent.Value;

        if (settings.LowBatteryNotificationsEnabled && !state.IsCharging && pct <= settings.LowBatteryThreshold)
        {
            if (!_lowBatteryNotified)
            {
                _lowBatteryNotified = true;
                ToolTipIcon icon = pct <= 10 ? ToolTipIcon.Error : ToolTipIcon.Warning;
                ShowNotification(
                    "Razer Barracuda X — Düşük Pil Uyarısı",
                    $"Kulaklık pili %{pct} seviyesine düştü. Şarj kablosunu bağlamanız önerilir.",
                    icon);
            }
        }
        else if (state.IsCharging || pct >= settings.LowBatteryThreshold + 5)
        {
            _lowBatteryNotified = false;
        }

        if (settings.FullChargeNotificationEnabled && state.IsCharging && pct >= 100)
        {
            if (!_fullChargeNotified)
            {
                _fullChargeNotified = true;
                ShowNotification(
                    "Razer Barracuda X — Şarj Tamamlandı",
                    "Kulaklığınız %100 şarj oldu. USB-C kablosunu çıkarabilirsiniz.",
                    ToolTipIcon.Info);
            }
        }
        else if (!state.IsCharging || pct < 95)
        {
            _fullChargeNotified = false;
        }
    }

    private void ApplyTrayIcon(int? batteryPercent, bool isCharging, ConnectionStatus status, int lowThreshold)
    {
        const int size = 32;
        using var bmp = new Bitmap(size, size);
        using (var g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
            g.Clear(Color.Transparent);

            Color healthyAccent = _isCerenTheme ? Color.FromArgb(236, 72, 153) : Color.FromArgb(68, 214, 44);
            Color chargingAccent = _isCerenTheme ? Color.FromArgb(2, 132, 199) : Color.FromArgb(56, 189, 248);
            Color accent = status switch
            {
                ConnectionStatus.Charging => chargingAccent,
                ConnectionStatus.Connected when batteryPercent.HasValue && batteryPercent.Value <= lowThreshold => Color.FromArgb(239, 68, 68),
                ConnectionStatus.Connected when batteryPercent.HasValue && batteryPercent.Value <= Math.Max(35, lowThreshold + 15) => Color.FromArgb(245, 158, 11),
                ConnectionStatus.Connected => healthyAccent,
                ConnectionStatus.Sleeping => Color.FromArgb(245, 158, 11),
                _ => Color.FromArgb(140, 130, 145)
            };

            Color bgColor = _isCerenTheme ? Color.FromArgb(248, 255, 245, 250) : Color.FromArgb(238, 15, 18, 23);
            Color trackColor = _isCerenTheme ? Color.FromArgb(95, 236, 72, 153) : Color.FromArgb(55, 255, 255, 255);
            Color fgTextColor = isCharging
                ? (_isCerenTheme ? Color.FromArgb(2, 132, 199) : Color.FromArgb(125, 211, 252))
                : (_isCerenTheme ? Color.FromArgb(59, 24, 44) : Color.White);

            using (var bgBrush = new SolidBrush(bgColor))
            using (var borderPen = new Pen(accent, 2.2f))
            using (var path = CreateRoundedRect(new RectangleF(1.5f, 1.5f, size - 3f, size - 3f), 7f))
            {
                g.FillPath(bgBrush, path);
                g.DrawPath(borderPen, path);
            }

            if (batteryPercent.HasValue)
            {
                float barMaxW = size - 10f;
                float barW = Math.Max(2f, barMaxW * Math.Clamp(batteryPercent.Value, 0, 100) / 100f);
                using var trackBrush = new SolidBrush(trackColor);
                using var fillBrush = new SolidBrush(accent);
                g.FillRectangle(trackBrush, 5f, size - 6.5f, barMaxW, 2.5f);
                g.FillRectangle(fillBrush, 5f, size - 6.5f, barW, 2.5f);
            }

            string label = batteryPercent.HasValue
                ? (batteryPercent.Value >= 100 ? "100" : batteryPercent.Value.ToString())
                : (status == ConnectionStatus.Sleeping ? "Zz" : "--");

            float fontSize = label.Length >= 3 ? 9.5f : 12.5f;
            using var font = new Font("Segoe UI", fontSize, FontStyle.Bold, GraphicsUnit.Pixel);
            using var textBrush = new SolidBrush(fgTextColor);
            using var sf = new StringFormat
            {
                Alignment = StringAlignment.Center,
                LineAlignment = StringAlignment.Center
            };

            g.DrawString(label, font, textBrush, new RectangleF(0, 1, size, size - 6), sf);

            if (isCharging)
            {
                using var boltBrush = new SolidBrush(chargingAccent);
                g.FillEllipse(boltBrush, size - 9, 4, 5, 5);
            }
        }

        IntPtr newHandle = bmp.GetHicon();
        Icon newIcon = Icon.FromHandle(newHandle);
        _notifyIcon.Icon = newIcon;

        if (_currentIcon != null)
        {
            _currentIcon.Dispose();
            _currentIcon = null;
        }
        if (_currentIconHandle != IntPtr.Zero)
            DestroyIcon(_currentIconHandle);

        _currentIcon = newIcon;
        _currentIconHandle = newHandle;
    }

    private static GraphicsPath CreateRoundedRect(RectangleF rect, float radius)
    {
        float d = radius * 2;
        var path = new GraphicsPath();
        path.AddArc(rect.X, rect.Y, d, d, 180, 90);
        path.AddArc(rect.Right - d, rect.Y, d, d, 270, 90);
        path.AddArc(rect.Right - d, rect.Bottom - d, d, d, 0, 90);
        path.AddArc(rect.X, rect.Bottom - d, d, d, 90, 90);
        path.CloseFigure();
        return path;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _notifyIcon.Visible = false;
        _notifyIcon.Dispose();
        _menu.Dispose();
        _currentIcon?.Dispose();
        if (_currentIconHandle != IntPtr.Zero)
        {
            DestroyIcon(_currentIconHandle);
            _currentIconHandle = IntPtr.Zero;
        }
    }

    private sealed class ThemedMenuColorTable(Color bg, Color hover, Color border) : ProfessionalColorTable
    {
        public override Color ToolStripDropDownBackground => bg;
        public override Color ImageMarginGradientBegin => bg;
        public override Color ImageMarginGradientMiddle => bg;
        public override Color ImageMarginGradientEnd => bg;
        public override Color MenuBorder => border;
        public override Color MenuItemBorder => hover;
        public override Color MenuItemSelected => hover;
        public override Color MenuItemSelectedGradientBegin => hover;
        public override Color MenuItemSelectedGradientEnd => hover;
        public override Color SeparatorDark => border;
        public override Color SeparatorLight => bg;
        public override Color CheckBackground => hover;
        public override Color CheckSelectedBackground => hover;
    }
}

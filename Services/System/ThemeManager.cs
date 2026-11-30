using System;
using System.Windows;
using MediaColor = System.Windows.Media.Color;

namespace RazerBarracudaXDriver.Services.Platform;

public static class ThemeManager
{
    public const string RazerDark = "RazerDark";
    public const string Ceren = "Ceren";

    public static string CurrentTheme { get; private set; } = RazerDark;
    public static bool IsCeren => string.Equals(CurrentTheme, Ceren, StringComparison.OrdinalIgnoreCase);

    public static MediaColor AccentMediaColor => IsCeren
        ? MediaColor.FromRgb(236, 72, 153) // Ceren Sakura Pink
        : MediaColor.FromRgb(68, 214, 44); // Razer Neon Green

    public static MediaColor ChargingMediaColor => IsCeren
        ? MediaColor.FromRgb(2, 132, 199)
        : MediaColor.FromRgb(56, 189, 248);

    public static void ApplyTheme(string? themeName)
    {
        bool useCeren = string.Equals(themeName, Ceren, StringComparison.OrdinalIgnoreCase);
        CurrentTheme = useCeren ? Ceren : RazerDark;

        var app = System.Windows.Application.Current;
        if (app == null) return;

        string paletteUri = useCeren
            ? "Themes/Palettes/CerenPinkPalette.xaml"
            : "Themes/Palettes/RazerDarkPalette.xaml";

        var merged = app.Resources.MergedDictionaries;
        var newPalette = new ResourceDictionary { Source = new Uri(paletteUri, UriKind.Relative) };

        int paletteIdx = -1;
        for (int i = 0; i < merged.Count; i++)
        {
            string? src = merged[i].Source?.OriginalString;
            if (src != null && src.Contains("Themes/Palettes/", StringComparison.OrdinalIgnoreCase))
            {
                paletteIdx = i;
                break;
            }
        }

        if (paletteIdx >= 0)
            merged[paletteIdx] = newPalette;
        else
            merged.Insert(0, newPalette);
    }
}

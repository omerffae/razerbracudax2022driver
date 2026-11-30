param(
    [switch]$SelfContained
)

$ErrorActionPreference = "Stop"

# version.json'daki surum numarasini otomatik olarak derlemeye aktar
$appVersion = "1.1.0"
if (Test-Path ".\version.json") {
    $vj = Get-Content ".\version.json" -Raw | ConvertFrom-Json
    if ($vj.version) { $appVersion = $vj.version }
}

Write-Host "==> Razer Barracuda X (2022) Driver v$appVersion derleniyor..." -ForegroundColor Green

if ($SelfContained) {
    dotnet publish RazerBarracudaXDriver.csproj -c Release -r win-x64 --self-contained true `
        -p:Version=$appVersion -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true `
        -p:DebugType=none -p:DebugSymbols=false -o .\publish\standalone
    Write-Host "==> Tek dosya (.NET dahili) hazir: .\publish\standalone\RazerBarracudaXDriver.exe" -ForegroundColor Cyan
}
else {
    dotnet build RazerBarracudaXDriver.csproj -c Release -p:Version=$appVersion
    Copy-Item -Force `
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.exe,
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.dll,
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.deps.json,
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.runtimeconfig.json `
        -Destination .
    Write-Host "==> Ana dizindeki RazerBarracudaXDriver.exe (v$appVersion) guncellendi." -ForegroundColor Cyan
}

Write-Host "==> Protokol birim testi calistiriliyor..." -ForegroundColor Green
$p = Start-Process -FilePath ".\bin\Release\net10.0-windows\RazerBarracudaXDriver.exe" -ArgumentList "--selftest" -Wait -PassThru -NoNewWindow
if ($p.ExitCode -ne 0) {
    throw "Self-test basarisiz oldu (ExitCode=$($p.ExitCode))"
}
Write-Host "==> Basarili! (v$appVersion)" -ForegroundColor Green

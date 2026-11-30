param(
    [switch]$SelfContained
)

$ErrorActionPreference = "Stop"

Write-Host "==> Razer Barracuda X (2022) Driver derleniyor..." -ForegroundColor Green

if ($SelfContained) {
    dotnet publish RazerBarracudaXDriver.csproj -c Release -r win-x64 --self-contained true `
        -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true `
        -p:DebugType=none -p:DebugSymbols=false -o .\publish\standalone
    Write-Host "==> Tek dosya (.NET dahili) hazir: .\publish\standalone\RazerBarracudaXDriver.exe" -ForegroundColor Cyan
}
else {
    dotnet build RazerBarracudaXDriver.csproj -c Release
    Copy-Item -Force `
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.exe,
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.dll,
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.deps.json,
        .\bin\Release\net10.0-windows\RazerBarracudaXDriver.runtimeconfig.json `
        -Destination .
    Write-Host "==> Ana dizindeki RazerBarracudaXDriver.exe guncellendi." -ForegroundColor Cyan
}

Write-Host "==> Protokol birim testi calistiriliyor..." -ForegroundColor Green
$p = Start-Process -FilePath ".\bin\Release\net10.0-windows\RazerBarracudaXDriver.exe" -ArgumentList "--selftest" -Wait -PassThru -NoNewWindow
if ($p.ExitCode -ne 0) {
    throw "Self-test basarisiz oldu (ExitCode=$($p.ExitCode))"
}
Write-Host "==> Basarili!" -ForegroundColor Green

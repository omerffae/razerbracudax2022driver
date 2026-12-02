param(
    [switch]$SelfContained,
    [switch]$NoRelaunch
)

$ErrorActionPreference = "Stop"

# version.json'daki surum numarasini otomatik olarak derlemeye aktar
$appVersion = "1.1.5"
if (Test-Path ".\version.json") {
    $vj = Get-Content ".\version.json" -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($vj.version) { $appVersion = $vj.version }
}

Write-Host "==> Razer Barracuda X (2022) Driver v$appVersion derleniyor..." -ForegroundColor Green

if ($SelfContained) {
    dotnet publish RazerBarracudaXDriver.csproj -c Release -r win-x64 --self-contained true `
        -p:Version=$appVersion -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true `
        -p:DebugType=none -p:DebugSymbols=false -o .\publish\standalone
    if ($LASTEXITCODE -ne 0) { throw "dotnet publish basarisiz oldu (ExitCode=$LASTEXITCODE)" }
    Write-Host "==> Tek dosya (.NET dahili) hazir: .\publish\standalone\RazerBarracudaXDriver.exe" -ForegroundColor Cyan
}
else {
    dotnet build RazerBarracudaXDriver.csproj -c Release -p:Version=$appVersion
    if ($LASTEXITCODE -ne 0) { throw "dotnet build basarisiz oldu (ExitCode=$LASTEXITCODE)" }

    # Uygulama aciksa (veya sistem tepsisindeyse) dosya kilidini acmak icin kapat
    $running = @(Get-Process -Name "RazerBarracudaXDriver" -ErrorAction SilentlyContinue)
    $wasRunning = $running.Count -gt 0
    if ($wasRunning) {
        Write-Host "==> Calisan uygulama kapatiliyor..." -ForegroundColor Yellow
        $running | Stop-Process -Force -ErrorAction SilentlyContinue
        for ($i = 0; $i -lt 20; $i++) {
            if (-not (Get-Process -Name "RazerBarracudaXDriver" -ErrorAction SilentlyContinue)) { break }
            Start-Sleep -Milliseconds 200
        }
        Start-Sleep -Milliseconds 300
    }

    $files = @(
        "RazerBarracudaXDriver.exe",
        "RazerBarracudaXDriver.dll",
        "RazerBarracudaXDriver.deps.json",
        "RazerBarracudaXDriver.runtimeconfig.json"
    )
    foreach ($f in $files) {
        $src = Join-Path ".\bin\Release\net10.0-windows" $f
        $dst = Join-Path "." $f
        $copied = $false
        for ($attempt = 1; $attempt -le 15; $attempt++) {
            try {
                [System.IO.File]::Copy((Resolve-Path $src).Path, (Join-Path $PWD $f), $true)
                $copied = $true
                break
            }
            catch {
                Start-Sleep -Milliseconds 250
            }
        }
        if (-not $copied) {
            throw "Dosya kopyalanamadi (kilitli): $f"
        }
    }

    Write-Host "==> Ana dizindeki RazerBarracudaXDriver.exe (v$appVersion) guncellendi." -ForegroundColor Cyan
}

Write-Host "==> Protokol birim testi calistiriliyor..." -ForegroundColor Green
$p = Start-Process -FilePath ".\bin\Release\net10.0-windows\RazerBarracudaXDriver.exe" -ArgumentList "--selftest" -Wait -PassThru -NoNewWindow
if ($p.ExitCode -ne 0) {
    throw "Self-test basarisiz oldu (ExitCode=$($p.ExitCode))"
}
Write-Host "==> Basarili! (v$appVersion)" -ForegroundColor Green

if (-not $SelfContained -and -not $NoRelaunch -and $wasRunning) {
    Write-Host "==> Uygulama yeniden baslatiliyor..." -ForegroundColor Cyan
    Start-Process -FilePath (Join-Path $PWD "RazerBarracudaXDriver.exe") -WorkingDirectory $PWD
}

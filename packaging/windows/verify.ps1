$ErrorActionPreference = 'Stop'
$installer = (Resolve-Path "target/dist/AeroCast-$env:VERSION-windows-x64-setup.exe").Path
$app = "$env:LOCALAPPDATA\Programs\AeroCast"
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\io.aerocast.AeroCast_is1'
if ((Test-Path $app) -or (Test-Path $key)) { throw 'Use a clean test account' }
function Invoke-Setup($exe) {
    $process = Start-Process -FilePath $exe -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART' -Wait -PassThru
    if ($process.ExitCode) { throw "$exe exited with $($process.ExitCode)" }
}
Invoke-Setup $installer
try {
    # Exercise the existing-install path with a stale executable.
    Set-Content "$app\aerocast.exe" 'replace me'
    Invoke-Setup $installer
    if ((Get-ItemProperty $key).DisplayVersion -ne $env:VERSION) { throw 'Wrong installed version' }
    if (@(Get-ChildItem "$app\unins*.exe").Count -ne 1) { throw 'Expected one uninstaller' }
    if (!(Test-Path "$app\aerocast-browser-host.exe")) { throw 'Missing browser host' }
    python packaging/smoke.py $app
    if ($LASTEXITCODE) { throw 'Installed desktop smoke failed' }
} finally {
    Invoke-Setup "$app\unins000.exe"
}
if ((Test-Path "$app\aerocast*.exe") -or (Test-Path $key)) { throw 'Uninstall failed' }

param(
    [string]$Bin = "target/release",
    [string]$Compiler = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
)
$ErrorActionPreference = 'Stop'
if (!$env:VERSION) { throw 'Set VERSION to the workspace version' }
$Bin = (Resolve-Path $Bin).Path
$executables = @("$Bin\aerocast.exe", "$Bin\aerocast-daemon.exe", "$Bin\aerocast-browser-host.exe")
$icon = (Resolve-Path 'target/icons/AeroCast.ico').Path
$out = (New-Item -ItemType Directory -Path target/dist -Force).FullName
$flags = @("/DVersion=$env:VERSION", "/DBin=$Bin", "/DIcon=$icon", "/O$out")
$setup = "$out\AeroCast-$env:VERSION-windows-x64-setup.exe"
$pfx = Join-Path ([IO.Path]::GetTempPath()) "$(New-Guid).pfx"
$cert = $null
try {
    if ($env:WIN_CERTIFICATE_BASE64 -or $env:WIN_CERTIFICATE_PASSWORD) {
        if (!$env:WIN_CERTIFICATE_BASE64 -or !$env:WIN_CERTIFICATE_PASSWORD) {
            throw 'Provide both Windows certificate secrets'
        }
        $sdk = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
        $tool = (Get-ChildItem "$sdk\*\x64\signtool.exe" | Sort-Object FullName -Descending | Select-Object -First 1).FullName
        if (!$tool) { throw 'Windows SDK SignTool not found' }
        [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WIN_CERTIFICATE_BASE64))
        $password = ConvertTo-SecureString $env:WIN_CERTIFICATE_PASSWORD -AsPlainText -Force
        $leaf = Get-PfxCertificate -FilePath $pfx -Password $password
        if (Test-Path "Cert:\CurrentUser\My\$($leaf.Thumbprint)") {
            throw 'Use a clean signing account; this certificate is already installed'
        }
        $cert = Import-PfxCertificate -FilePath $pfx -CertStoreLocation Cert:\CurrentUser\My -Password $password |
            Where-Object HasPrivateKey
        if (@($cert).Count -ne 1) { throw 'Expected one code signing identity' }
        $sign = @('sign', '/sha1', $cert.Thumbprint, '/fd', 'SHA256',
                  '/tr', 'http://timestamp.digicert.com', '/td', 'SHA256')
        foreach ($file in $executables) {
            & $tool @sign $file
            if ($LASTEXITCODE) { throw "Signing $file failed" }
        }
        # Inno substitutes $q (quote) and $f (quoted filename). Never pass a PFX password to ISCC.
        $flags += '/DSigned'
        $flags += '/Sauthenticode=$q' + $tool + '$q ' + ($sign -join ' ') + ' $f'
    }
    & $Compiler @flags "$PSScriptRoot\AeroCast.iss"
    if ($LASTEXITCODE -or !(Test-Path $setup)) { throw 'Installer compilation failed' }
    if ($cert) {
        foreach ($file in (@($setup) + $executables)) {
            $signature = Get-AuthenticodeSignature -FilePath $file
            if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate) {
                throw "Invalid or untimestamped signature: $file"
            }
        }
    }
} finally {
    if (Test-Path $pfx) { Remove-Item $pfx -Force }
    foreach ($imported in $cert) { Remove-Item "Cert:\CurrentUser\My\$($imported.Thumbprint)" -DeleteKey }
}

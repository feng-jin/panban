param()
$ErrorActionPreference = 'Stop'
$Version = if ($env:PANBAN_VERSION) { $env:PANBAN_VERSION.TrimStart('v') } else { '__PANBAN_VERSION__' }
$PublicKeySsh = '__PANBAN_RELEASE_PUBLIC_KEY_SSH__'
if ($Version.StartsWith('__') -or $PublicKeySsh.StartsWith('__')) {
    throw 'Unresolved installer metadata; use a release asset.'
}
function Write-InstallTrace([string]$Message) {
    if ($env:PANBAN_INSTALL_TRACE) { Write-Host "install: $Message" }
}
$BaseUrl = if ($env:PANBAN_RELEASE_BASE_URL) { $env:PANBAN_RELEASE_BASE_URL } else { "https://github.com/feng-jin/panban/releases/download/v$Version" }
$InstallDir = if ($env:PANBAN_INSTALL_DIR) { $env:PANBAN_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\PanBan\bin' }
$ManagedCandidates = @((Join-Path $InstallDir 'panban.exe'))
$ExistingCli = Get-Command panban.exe -ErrorAction SilentlyContinue
if ($ExistingCli -and $ExistingCli.CommandType -eq 'Application') {
    $ManagedCandidates += $ExistingCli.Source
}
foreach ($Candidate in $ManagedCandidates | Select-Object -Unique) {
    $CandidateDirectory = Split-Path $Candidate -Parent
    if (Test-Path (Join-Path $CandidateDirectory 'PanBanDesktop.exe')) {
        throw "The CLI at $Candidate is managed by PanBan Desktop. Update or remove it from Desktop settings."
    }
}
$Asset = 'panban-cli-windows-x64.zip'
$Temp = Join-Path ([IO.Path]::GetTempPath()) "panban-install-$PID"
Remove-Item -Recurse -Force $Temp -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Temp | Out-Null
try {
    Write-InstallTrace 'downloading signed release metadata and package'
    foreach ($Name in @('SHA256SUMS', 'SHA256SUMS.sshsig', $Asset)) {
        if ($BaseUrl.StartsWith('file://')) {
            $Source = Join-Path ([Uri]::new($BaseUrl).LocalPath) $Name
            Copy-Item $Source (Join-Path $Temp $Name)
        } else {
            Invoke-WebRequest -Uri "$BaseUrl/$Name" -OutFile (Join-Path $Temp $Name)
        }
    }
    Write-InstallTrace 'downloads complete; verifying OpenSSH signature'
    $AllowedSigners = Join-Path $Temp 'allowed_signers'
    Set-Content -Path $AllowedSigners -Value "release@panban $PublicKeySsh" -Encoding ascii
    $SshKeygen = Get-Command ssh-keygen -ErrorAction SilentlyContinue
    if (-not $SshKeygen) { throw 'OpenSSH ssh-keygen is required to verify the release signature.' }
    $Arguments = @('-Y', 'verify', '-f', $AllowedSigners, '-I', 'release@panban', '-n', 'file', '-s', (Join-Path $Temp 'SHA256SUMS.sshsig'))
    $Verification = Start-Process -FilePath $SshKeygen.Source -ArgumentList $Arguments -RedirectStandardInput (Join-Path $Temp 'SHA256SUMS') -Wait -PassThru
    if ($Verification.ExitCode -ne 0) { throw 'Release checksum signature verification failed.' }
    Write-InstallTrace 'signature verified; checking package SHA-256'
    $Line = Get-Content (Join-Path $Temp 'SHA256SUMS') | Where-Object { $_ -match "\s+$([regex]::Escape($Asset))$" }
    if (-not $Line) { throw "Release manifest does not contain $Asset." }
    $Expected = ($Line -split '\s+')[0].ToLowerInvariant()
    $Actual = (Get-FileHash -Algorithm SHA256 (Join-Path $Temp $Asset)).Hash.ToLowerInvariant()
    if ($Expected -ne $Actual) { throw 'Terminal package checksum mismatch.' }
    Write-InstallTrace 'checksum verified; extracting package'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $Temp $Asset), $Temp)
    Write-InstallTrace 'package extracted; checking executable'
    $Binary = Join-Path $Temp 'panban-cli-windows-x64\panban.exe'
    & $Binary --version | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Downloaded panban.exe failed its version check.' }
    New-Item -ItemType Directory -Force $InstallDir | Out-Null
    Copy-Item $Binary (Join-Path $InstallDir 'panban.exe') -Force
    Write-Output "installed PanBan $Version to $(Join-Path $InstallDir 'panban.exe')"
    Write-Output "Ensure $InstallDir is in PATH, then run: panban --help"
} catch {
    Write-Host ($_.Exception.ToString())
    throw
} finally {
    Remove-Item -Recurse -Force $Temp -ErrorAction SilentlyContinue
}

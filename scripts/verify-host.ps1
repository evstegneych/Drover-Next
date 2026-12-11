[CmdletBinding()]
param([switch] $VerifyDownload)

$ErrorActionPreference = 'Stop'
$programFiles = [Environment]::GetFolderPath('ProgramFiles')
$system = [Environment]::SystemDirectory
$engine = Get-Item -LiteralPath (Join-Path $programFiles 'ProxiFyre/ProxiFyre.exe')
$service = Get-CimInstance Win32_Service -Filter "Name='ProxiFyreService'"
$driver = Get-CimInstance Win32_SystemDriver -Filter "Name='ndisrd'"
$signature = Get-AuthenticodeSignature -LiteralPath (Join-Path $system 'drivers/ndisrd.sys')
$framework = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\NET Framework Setup\NDP\v4\Full' -Name Release
$runtime = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64' -Name Version

if (!$service -or !$driver -or $signature.Status -ne 'Valid' -or
    $framework -lt 461808 -or ([version]$runtime.TrimStart('v')) -lt [version]'14.44.35211.0') {
    throw 'The installed ProxiFyre dependency chain did not pass verification.'
}

[pscustomobject]@{
    ProxiFyre = $engine.VersionInfo.ProductVersion
    Service = $service.State
    StartMode = $service.StartMode
    Driver = $driver.State
    DriverSignature = $signature.SignerCertificate.Subject
    DotNetRelease = $framework
    VCRuntime = $runtime
} | Format-List

if ($VerifyDownload) {
    $source = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../src/engine.rs')
    $url = [regex]::Match($source, 'const DOWNLOAD: &str = "([^"]+)"').Groups[1].Value
    $pin = [regex]::Match($source, 'const SHA256: &str = "([a-f0-9]{64})"').Groups[1].Value
    $length = [long]([regex]::Match($source, 'const INSTALLER_SIZE: u64 = ([0-9_]+)').Groups[1].Value.Replace('_', ''))
    $packages = @(
        @{ Name='ProxiFyre setup'; Url=$url; Sha256=$pin; Bytes=$length; Signed=$false; Extension='.exe' },
        @{
            Name='Visual C++ runtime'; Extension='.exe'; Signed=$true; Bytes=25635768
            Url='https://download.visualstudio.microsoft.com/download/pr/0b44c2d1-8944-4834-a01a-c9a225f8088a/CC0FF0EB1DC3F5188AE6300FAEF32BF5BEEBA4BDD6E8E445A9184072096B713B/VC_redist.x64.exe'
            Sha256='cc0ff0eb1dc3f5188ae6300faef32bf5beeba4bdd6e8e445a9184072096b713b'
        },
        @{
            Name='Windows Packet Filter'; Extension='.msi'; Signed=$true; Bytes=819200
            Url='https://github.com/wiresock/ndisapi/releases/download/v3.6.2/Windows.Packet.Filter.3.6.2.1.x64.msi'
            Sha256='9c388c0b7f189f7fa98720bae2caecf7d64f30910838b80b438ecf8956b8502c'
        }
    )
    foreach ($package in $packages) {
        $download = Join-Path ([IO.Path]::GetTempPath()) ('drover-upstream-' + [guid]::NewGuid().ToString('N') + $package.Extension)
        try {
            & (Join-Path $system 'curl.exe') --disable --fail --location --proto '=https' --proto-redir '=https' --silent --show-error --max-time 120 --max-filesize $package.Bytes --output $download $package.Url
            if ($LASTEXITCODE -ne 0 -or (Get-Item -LiteralPath $download).Length -ne $package.Bytes -or
                (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash -ine $package.Sha256) {
                throw "$($package.Name) failed size or digest verification."
            }
            if ($package.Signed -and (Get-AuthenticodeSignature -LiteralPath $download).Status -ne 'Valid') {
                throw "$($package.Name) failed Authenticode verification."
            }
            Write-Output "$($package.Name) verified: $($package.Sha256)"
        } finally {
            if (Test-Path -LiteralPath $download) { Remove-Item -LiteralPath $download }
        }
    }
}

#Requires -Version 7.0
#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    [string] $Executable = (Join-Path $PSScriptRoot '..\target\release\drover-next.exe'),
    [string] $Driver = (Join-Path $PSScriptRoot '..\target\wfp\DroverNextWfp.sys'),
    [string] $DiscordDirectory = (Join-Path $env:LOCALAPPDATA 'Discord'),
    [string] $Proxy = '127.0.0.1:10808',
    [switch] $Uninstall
)

$ErrorActionPreference = 'Stop'
$service = 'DroverNext'
$kernel = 'DroverNextWfp'
$destination = Join-Path $env:ProgramFiles $service
$installedExe = Join-Path $destination 'drover-next.exe'
$installedDriver = Join-Path $destination 'DroverNextWfp.sys'
$registration = Get-CimInstance Win32_Service -Filter "Name='$service'"
$driverRegistration = Get-CimInstance Win32_SystemDriver -Filter "Name='$kernel'"

function Invoke-Sc {
    & sc.exe @args | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "sc.exe returned $LASTEXITCODE for $($args[0]) $($args[1])" }
}

if ($Uninstall) {
    if ($registration -and !$registration.PathName.StartsWith(('"' + $installedExe + '" '), [StringComparison]::OrdinalIgnoreCase)) {
        throw 'DroverNext points to an unexpected executable'
    }
    if ($driverRegistration -and $driverRegistration.PathName.Trim('"') -ine $installedDriver) {
        throw 'DroverNextWfp points to an unexpected driver'
    }
    if ($registration) {
        Stop-Service -Name $service
        Invoke-Sc delete $service
    }
    if ($driverRegistration) {
        if ($driverRegistration.State -ne 'Stopped') { Invoke-Sc stop $kernel }
        Invoke-Sc delete $kernel
    }
    foreach ($file in $installedExe, $installedDriver) {
        if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file }
    }
    return
}

if ($registration -or $driverRegistration) { throw 'A Drover Next service already exists.' }
$Executable = (Resolve-Path -LiteralPath $Executable).ProviderPath
$Driver = (Resolve-Path -LiteralPath $Driver).ProviderPath
$DiscordDirectory = (Resolve-Path -LiteralPath $DiscordDirectory).ProviderPath
if ((Get-AuthenticodeSignature -LiteralPath $Driver).Status -eq 'NotSigned') {
    throw 'The WFP driver is unsigned. Use a driver signed for this Windows installation.'
}
$proxySocket = $null
if (![System.Net.IPEndPoint]::TryParse($Proxy, [ref]$proxySocket) -or $proxySocket.Port -eq 0) {
    throw 'Proxy must be a socket address such as 127.0.0.1:10808.'
}
$Proxy = $proxySocket.ToString()

New-Item -ItemType Directory -Path $destination -Force | Out-Null
foreach ($file in $installedExe, $installedDriver) {
    if (Test-Path -LiteralPath $file) { throw "Existing file in installation directory: $file" }
}

$createdService = $false
$createdDriver = $false
$startedDriver = $false
try {
    Copy-Item -LiteralPath $Executable -Destination $installedExe
    Copy-Item -LiteralPath $Driver -Destination $installedDriver
    Invoke-Sc create $kernel type= kernel start= demand binPath= ('"{0}"' -f $installedDriver)
    $createdDriver = $true
    Invoke-Sc start $kernel
    $startedDriver = $true
    & $installedExe driver-check
    if ($LASTEXITCODE -ne 0) { throw 'The WFP driver opened with an unexpected status.' }

    $command = '"{0}" service "{1}" {2}' -f $installedExe, $DiscordDirectory.TrimEnd('\'), $Proxy
    New-Service -Name $service -BinaryPathName $command -DisplayName 'Drover Next' -StartupType Automatic -DependsOn @('BFE', $kernel) | Out-Null
    $createdService = $true
    Invoke-Sc failure $service reset= 86400 actions= 'restart/5000/restart/15000'
    Invoke-Sc failureflag $service 1
    Start-Service -Name $service
    Get-CimInstance Win32_Service -Filter "Name='$service'" | Select-Object Name, StartMode, State, ProcessId
} catch {
    if ($createdService) {
        Stop-Service -Name $service -ErrorAction SilentlyContinue
        & sc.exe delete $service | Out-Host
    }
    if ($startedDriver) { & sc.exe stop $kernel | Out-Host }
    if ($createdDriver) { & sc.exe delete $kernel | Out-Host }
    foreach ($file in $installedExe, $installedDriver) {
        if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file -ErrorAction Continue }
    }
    throw
}

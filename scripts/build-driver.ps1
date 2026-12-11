#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Clang,
    [Parameter(Mandatory)] [string] $SdkInclude,
    [Parameter(Mandatory)] [string] $WdkInclude,
    [Parameter(Mandatory)] [string] $WdkLibrary,
    [string] $OutputDirectory = (Join-Path $PSScriptRoot '..\target\wfp')
)

$ErrorActionPreference = 'Stop'
$Clang = (Resolve-Path -LiteralPath $Clang).ProviderPath
$linker = Join-Path (Split-Path -Parent $Clang) 'lld-link.exe'
$flavor = @()
if (!(Test-Path -LiteralPath $linker)) {
    $linker = Join-Path (Split-Path -Parent $Clang) 'ld.lld.exe'
    $flavor = '-flavor', 'link'
}
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$OutputDirectory = (Resolve-Path -LiteralPath $OutputDirectory).ProviderPath
$sourceRoot = Join-Path $PSScriptRoot '..\driver'

$flags = @(
    '--target=x86_64-pc-windows-msvc', '-std=c17', '-O2', '-gcodeview', '-fms-extensions',
    '-ffreestanding', '-fstack-protector-strong', '-Werror=implicit-function-declaration', '-Wno-sizeof-array-div',
    '-D_AMD64_', '-DAMD64', '-D_KERNEL_MODE', '-DWINVER=0x0A00', '-D_WIN32_WINNT=0x0A00',
    '-DNTDDI_VERSION=0x0A00000C', '-DNDIS_SUPPORT_NDIS6=1',
    '-isystem', (Join-Path $WdkInclude 'km'),
    '-isystem', (Join-Path $WdkInclude 'km\crt'),
    '-isystem', (Join-Path $SdkInclude 'shared'),
    '-isystem', (Join-Path $SdkInclude 'ucrt')
)
$objects = foreach ($name in 'wfp', 'packet') {
    $object = Join-Path $OutputDirectory "$name.obj"
    & $Clang @flags -c (Join-Path $sourceRoot "$name.c") -o $object | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Compilation failed for $name.c" }
    $object
}
$driver = Join-Path $OutputDirectory 'DroverNextWfp.sys'
$symbols = Join-Path $OutputDirectory 'DroverNextWfp.pdb'
$linkFlags = @(
    '/machine:x64', '/driver', '/subsystem:native,10.00', '/entry:GsDriverEntry', '/nodefaultlib', '/nxcompat',
    '/dynamicbase', '/debug', "/pdb:$symbols", "/out:$driver", "/libpath:$WdkLibrary"
)
& $linker @flavor @linkFlags @objects ntoskrnl.lib fwpkclnt.lib ndis.lib wdmsec.lib BufferOverflowFastFailK.lib
if ($LASTEXITCODE -ne 0) { throw 'Driver linking failed' }
Get-Item -LiteralPath $driver

<#
.SYNOPSIS
    Runs the test programs "cargo xtask test-bundle" copied to a directory.

.DESCRIPTION
    A machine without a Rust toolchain, such as the ARM64 runner of the CI, tests with the programs another machine
    built. Without -Dll every program runs, with the codecs that are linked into it. With -Dll only the integration
    tests run, against that DLL: a release build, or the ARM64X forwarder with the DLLs it forwards to next to it.

    The script runs in Windows PowerShell 5.1 and in PowerShell 7.

.PARAMETER Directory
    The directory with the test programs, named <package>__<target>.exe.

.PARAMETER Dll
    The WicCodecsRs.dll to test in place of the codecs linked into the test programs.

.PARAMETER Filter
    Runs only the programs whose name matches this wildcard, such as wic-codecs-tests__registered.

.PARAMETER Arguments
    Arguments for the test programs, such as the option "ignored" of the test harness.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Directory,
    [string] $Dll,
    [string] $Filter = '*',
    [string[]] $Arguments = @()
)

$ErrorActionPreference = 'Stop'
$programs = @(Get-ChildItem -Path $Directory -Filter '*.exe' | Where-Object { $_.BaseName -like $Filter } | Sort-Object Name)
if ($Dll) {
    $Dll = (Resolve-Path $Dll).Path
    $programs = @($programs | Where-Object { $_.BaseName -like 'wic-codecs-tests__*' })
    $env:WICCODECSRS_DLL = $Dll
    Write-Host "Testing $Dll"
} else {
    Remove-Item Env:WICCODECSRS_DLL -ErrorAction SilentlyContinue
}
if ($programs.Count -eq 0) { throw "No test programs in $Directory match." }

$failed = @()
foreach ($program in $programs) {
    Write-Host "== $($program.BaseName)"
    & $program.FullName @Arguments
    if ($LASTEXITCODE -ne 0) { $failed += $program.BaseName }
}
if ($failed.Count -gt 0) {
    Write-Host "FAILED: $($failed -join ', ')"
    exit 1
}
Write-Host "All $($programs.Count) test programs passed."

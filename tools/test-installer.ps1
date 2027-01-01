<#
.SYNOPSIS
    Installs an installer of the codecs on this machine, checks what it registered, and removes it again.

.DESCRIPTION
    The installer is installed without user interface for the current user, then (with -AllUsers, which needs an
    elevated prompt) for all users, then for all users with a selection of formats and with settings. After every step the test
    program wic-codecs-tests__registered.exe of each given directory asks COM and WIC for the codecs: the formats the
    step selected must be there and every other format must not. After every removal the registry is searched for
    what the product may have left behind.

    With -Upgrade the installer is also installed with settings and then replaced by that second installer, which
    is given no settings: the ones the first installation stored must still be there, also after a repair.

    Pass one directory of test programs per kind of program to check: on 64-bit Windows the x64 (or arm64) programs
    see what 64-bit programs see, the x86 programs what 32-bit programs see. "cargo xtask test-bundle" makes them.

    The script changes the machine it runs on, and leaves it as it found it when every step succeeds. It runs in
    Windows PowerShell 5.1 and in PowerShell 7.

.PARAMETER Installer
    The MSI file.

.PARAMETER Tests
    Directories with the test programs of "cargo xtask test-bundle".

.PARAMETER AllUsers
    Also installs for all users.

.PARAMETER Selection
    The formats of the installation with a selection, as keys of the format table.

.PARAMETER Upgrade
    An MSI file that replaces the installer: a later version of it, which "cargo xtask dist --upgrade-installer"
    builds.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Installer,
    [Parameter(Mandatory)] [string[]] $Tests,
    [switch] $AllUsers,
    [string[]] $Selection = @('Jpeg', 'Avif'),
    [string] $Upgrade
)

$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path $Installer).Path
if ($Upgrade) { $Upgrade = (Resolve-Path $Upgrade).Path }
# "powershell -File" hands a list over as one string with commas in it
$Tests = @($Tests | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$Selection = @($Selection | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$logs = Join-Path ([IO.Path]::GetTempPath()) 'WicCodecsRs-installer-test'
New-Item -ItemType Directory -Force $logs | Out-Null

# Every class of the project has a GUID that ends like this (crates/wic-codecs-core/src/formats)
$guidTail = '-C462-495D-95EB-C7EB4D4158AB}'

function Invoke-Installer([string] $Name, [string[]] $Arguments) {
    $log = Join-Path $logs "$Name.log"
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")
    Write-Host "> msiexec $($all -join ' ')"
    $process = Start-Process msiexec.exe -ArgumentList $all -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        if (Test-Path $log) { Get-Content $log -Tail 40 | Write-Host }
        throw "msiexec failed with exit code $($process.ExitCode): see $log"
    }
}

function Test-Registration([string] $Expected) {
    $env:WICCODECSRS_EXPECT_FORMATS = $Expected
    Remove-Item Env:WICCODECSRS_DLL -ErrorAction SilentlyContinue
    foreach ($directory in $Tests) {
        $program = Join-Path $directory 'wic-codecs-tests__registered.exe'
        if (-not (Test-Path $program)) { throw "$program does not exist." }
        Write-Host "== $program expects: $Expected"
        & $program --ignored the_registered_codecs_are_the_expected_ones
        if ($LASTEXITCODE -ne 0) { throw "The registration is not the expected one ($Expected) for $program." }
    }
}

function Get-Leftovers {
    $found = @()
    foreach ($root in 'HKEY_CURRENT_USER', 'HKEY_LOCAL_MACHINE') {
        foreach ($view in 'Software\Classes', 'Software\Classes\WOW6432Node') {
            $classes = "Registry::$root\$view\CLSID"
            if (-not (Test-Path $classes)) { continue }
            $found += @(Get-ChildItem $classes -ErrorAction SilentlyContinue |
                Where-Object { $_.PSChildName.ToUpperInvariant().EndsWith($guidTail) } | ForEach-Object { $_.Name })
            # The categories of WIC: bitmap decoders and bitmap encoders
            foreach ($category in '{7ED96837-96F0-4812-B211-F13C24117ED3}', '{AC757296-3522-4E11-9862-C17BE5A1767E}') {
                $instances = "$classes\$category\Instance"
                if (-not (Test-Path $instances)) { continue }
                $found += @(Get-ChildItem $instances -ErrorAction SilentlyContinue |
                    Where-Object { $_.PSChildName.ToUpperInvariant().EndsWith($guidTail) } | ForEach-Object { $_.Name })
            }
        }
    }
    $found
}

function Assert-Removed([string] $Step) {
    Test-Registration 'none'
    $left = @(Get-Leftovers)
    foreach ($root in 'HKCU:', 'HKLM:') {
        if (Test-Path "$root\Software\WicCodecsRs") { $left += "$root\Software\WicCodecsRs" }
    }
    if ($left.Count -gt 0) {
        $left | ForEach-Object { Write-Host "left behind: $_" }
        throw "Removing the product after '$Step' left $($left.Count) registry keys behind."
    }
    Write-Host "Nothing is left in the registry after '$Step'."
}

$before = @(Get-Leftovers)
if ($before.Count -gt 0) {
    throw "The codecs are already registered on this machine ($($before[0]) ...): remove them before running this test."
}

# The settings the installer stores are where the codecs read them: in the 64-bit view of the registry, of the
# machine (LocalMachine) or of the user (CurrentUser), and as numbers
function Test-Settings([string] $Hive, [string] $After) {
    $view = if ([Environment]::Is64BitOperatingSystem) { 'Registry64' } else { 'Registry32' }
    $root = [Microsoft.Win32.RegistryKey]::OpenBaseKey($Hive, $view)
    $key = $root.OpenSubKey('Software\WicCodecsRs')
    if (-not $key) { throw "Software\WicCodecsRs of $Hive does not exist after $After." }
    $threads = $key.GetValue('Threads')
    $memory = $key.GetValue('MemoryLimitMB')
    if ($threads -ne 3 -or $memory -ne 512) {
        throw "After $After the settings are Threads=$threads and MemoryLimitMB=$memory, not 3 and 512."
    }
    foreach ($name in 'Threads', 'MemoryLimitMB') {
        $kind = $key.GetValueKind($name)
        if ($kind -ne 'DWord') { throw "After $After the setting $name is stored as $kind, not as a number." }
    }
    Write-Host "The settings are stored after $After."
}

# Installs, checks what is registered, removes the product whatever the check said, and checks that it is gone
function Test-Installation([string] $Name, [string] $Step, [string[]] $Properties, [string] $Expected) {
    Invoke-Installer "install-$Name" (@('/i', "`"$Installer`"") + $Properties)
    try {
        Test-Registration $Expected
        if ($Properties -contains 'THREADS=3') { Test-Settings 'LocalMachine' 'the installation' }
    }
    finally {
        Invoke-Installer "remove-$Name" @('/x', "`"$Installer`"")
    }
    Assert-Removed $Step
}

# Installs with settings and replaces the product by a later version that is given none. Replacing removes the
# first product, and the settings it stored with it: the later version must have stored them again. A repair
# writes them once more, and removing the later version leaves nothing of either.
function Test-Upgrade([string] $Name, [string] $Step, [string[]] $Scope, [string] $Hive) {
    Invoke-Installer "install-$Name" (@('/i', "`"$Installer`"") + $Scope + @('THREADS=3', 'MEMORYLIMITMB=512'))
    $installed = $Installer
    try {
        Test-Settings $Hive 'the installation'
        Invoke-Installer "upgrade-$Name" (@('/i', "`"$Upgrade`"") + $Scope)
        $installed = $Upgrade
        Test-Registration 'default'
        Test-Settings $Hive 'the later version replaced it'
        Invoke-Installer "repair-$Name" @('/fomus', "`"$Upgrade`"")
        Test-Settings $Hive 'a repair'
    }
    finally {
        Invoke-Installer "remove-$Name" @('/x', "`"$installed`"")
    }
    Assert-Removed $Step
}

Test-Installation 'user' 'an installation for the current user' @() 'default'
if ($Upgrade) {
    Test-Upgrade 'user-upgrade' 'a later version replaced an installation for the current user' @() 'CurrentUser'
}

if ($AllUsers) {
    Test-Installation 'machine' 'an installation for all users' @('ALLUSERS=1') 'default'

    $features = @('Codecs') + @($Selection | ForEach-Object { "Format$_" })
    Test-Installation 'selection' 'an installation of selected formats' `
        @('ALLUSERS=1', "ADDLOCAL=$($features -join ',')", 'THREADS=3', 'MEMORYLIMITMB=512') ($Selection -join ',')

    if ($Upgrade) {
        Test-Upgrade 'machine-upgrade' 'a later version replaced an installation for all users' @('ALLUSERS=1') 'LocalMachine'
    }
}

Write-Host 'The installer registers and removes the codecs as expected.'

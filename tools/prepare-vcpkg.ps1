<#
.SYNOPSIS
    Prepares vcpkg on a runner of the CI for "cargo xtask deps".

.DESCRIPTION
    The libraries are pinned by the baseline of vcpkg.json, a commit of the vcpkg repository the checkout of the
    runner may be older than: the checkout is updated, or made when the runner has none, and VCPKG_ROOT is set for the
    steps that follow. The archives of the libraries vcpkg builds are kept in .vcpkg-cache, which the workflow caches.
#>
$ErrorActionPreference = 'Stop'

$cache = Join-Path (Get-Location) '.vcpkg-cache'
New-Item -ItemType Directory -Force $cache | Out-Null

$root = $env:VCPKG_INSTALLATION_ROOT
if ($root -and (Test-Path (Join-Path $root '.git'))) {
    git -C $root pull --quiet origin master
    if ($LASTEXITCODE -ne 0) { throw 'The vcpkg checkout of the runner could not be updated.' }
} else {
    $root = Join-Path $env:RUNNER_TEMP 'vcpkg'
    git clone --quiet https://github.com/microsoft/vcpkg $root
    if ($LASTEXITCODE -ne 0) { throw 'vcpkg could not be cloned.' }
}
& (Join-Path $root 'bootstrap-vcpkg.bat') -disableMetrics
if ($LASTEXITCODE -ne 0) { throw 'vcpkg could not be bootstrapped.' }

if ($env:GITHUB_ENV) {
    "VCPKG_ROOT=$root" | Add-Content $env:GITHUB_ENV
    "VCPKG_DEFAULT_BINARY_CACHE=$cache" | Add-Content $env:GITHUB_ENV
}
Write-Host "vcpkg: $root"

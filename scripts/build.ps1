#Requires -Version 7
<#
.SYNOPSIS
Builds Kova Screen.
.EXAMPLE
scripts/build.ps1            # check and release build: build/KovaScreen.exe
scripts/build.ps1 -Dev       # debug build with symbols: build/KovaScreen-dev.exe
scripts/build.ps1 -Test      # tests as well
scripts/build.ps1 -Package   # setup, portable zip and SHA256SUMS.txt in build/dist
#>
param([switch]$Dev, [switch]$Test, [switch]$Package)
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$tools = Join-Path $root '.toolchain'
$blood = Get-Item "$tools/blood-*/bin/blood.exe" -ErrorAction Ignore
$clang = Get-Item "$tools/llvm-*/bin/clang.exe" -ErrorAction Ignore
if (-not $blood -or -not $clang) { throw 'Run scripts/setup.ps1 first.' }
$env:PATH = "$($blood.DirectoryName);$($clang.DirectoryName);$env:PATH"
$env:BLOOD_CC = $clang.FullName

function Invoke-Blood { blood @args; if ($LASTEXITCODE) { throw "blood $args failed" } }

Push-Location $root
try {
    & "$PSScriptRoot/sync-ffi.ps1"
    New-Item -ItemType Directory -Force build | Out-Null
    Invoke-Blood check --all-errors
    if ($Test) { Invoke-Blood test }
    if ($Dev) { Invoke-Blood build kova.main --dev -o build/KovaScreen-dev.exe; return }
    Invoke-Blood build kova.main --release -o build/KovaScreen.exe
    if (-not $Package) { return }

    $version = [regex]::Match((Get-Content package.blood -Raw), '(?m)^\s*version: "([^"]+)"').Groups[1].Value
    if ((Get-Content src/app/main.blood -Raw) -notmatch "VERSION: str = `"$([regex]::Escape($version))`"") { throw 'package.blood and src/app/main.blood disagree about the version.' }
    $dist = Join-Path $root 'build/dist'
    if (Test-Path $dist) { Remove-Item $dist -Recurse }
    New-Item -ItemType Directory $dist | Out-Null
    $texts = 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md'

    # The layout is described in src/setup/payload.blood.
    $setup = "Kova-Screen_${version}_x64-setup.exe"
    Copy-Item build/KovaScreen.exe "$dist/$setup"
    $out = [IO.BinaryWriter]::new([IO.File]::Open("$dist/$setup", 'Append'))
    try {
        $start = [uint64](Get-Item build/KovaScreen.exe).Length
        foreach ($name in $texts) {
            $data = [IO.File]::ReadAllBytes("$root/$name")
            $out.Write([uint32]$name.Length)
            $out.Write([uint64]$data.Length)
            $out.Write([Text.Encoding]::ASCII.GetBytes($name))
            $out.Write($data)
        }
        $out.Write($start)
        $out.Write([Text.Encoding]::ASCII.GetBytes('KOVASET1'))
    } finally { $out.Dispose() }

    $portable = "Kova-Screen_${version}_x64-portable.zip"
    $folder = New-Item -ItemType Directory "$dist/portable"
    Copy-Item build/KovaScreen.exe "$folder/kova-screen.exe"
    Copy-Item ($texts + 'README.md') $folder
    Compress-Archive "$folder/*" "$dist/$portable"
    Remove-Item $folder -Recurse

    $sums = foreach ($f in $setup, $portable) { "$((Get-FileHash "$dist/$f").Hash.ToLower())  $f`n" }
    [IO.File]::WriteAllText("$dist/SHA256SUMS.txt", -join $sums)
    Get-ChildItem $dist | Select-Object Name, Length | Out-Host
} finally { Pop-Location }

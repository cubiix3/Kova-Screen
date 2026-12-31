#Requires -Version 7
# Installs the pinned Blood compiler and LLVM into .toolchain/ (no admin rights, no PATH changes).
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$bloodVersion = '0.0.28'
$bloodSha = '096ab95093b94792736121437f43f5eed7a240d14030196c126db79dd1f6aa0b'
$llvmVersion = '21.1.8'
$llvmSha = '749d22f565fcd5718dbed06512572d0e5353b502c03fe1f7f17ee8b8aca21a47'

$root = Join-Path (Split-Path $PSScriptRoot) '.toolchain'
New-Item -ItemType Directory -Force $root | Out-Null

function Get-Verified([string]$Url, [string]$Sha, [string]$Out) {
    if (-not ((Test-Path $Out) -and (Get-FileHash $Out).Hash -eq $Sha)) {
        curl.exe -fL --retry 3 -sS -o $Out $Url
        if ($LASTEXITCODE) { throw "download failed: $Url" }
        if ((Get-FileHash $Out).Hash -ne $Sha) { Remove-Item $Out; throw "SHA-256 mismatch: $Url" }
    }
}

$blood = Join-Path $root "blood-$bloodVersion"
if (-not (Test-Path "$blood\bin\blood.exe")) {
    $zip = Join-Path $root 'blood.zip'
    Get-Verified "https://github.com/anomalyco/blood/releases/download/v$bloodVersion/blood-$bloodVersion-windows-x86_64.zip" $bloodSha $zip
    Expand-Archive $zip $blood -Force
    Remove-Item $zip
}

$llvm = Join-Path $root "llvm-$llvmVersion"
if (-not (Test-Path "$llvm\bin\lld-link.exe")) {
    $name = "clang+llvm-$llvmVersion-x86_64-pc-windows-msvc"
    $tar = Join-Path $root 'llvm.tar.xz'
    Get-Verified "https://github.com/llvm/llvm-project/releases/download/llvmorg-$llvmVersion/$name.tar.xz" $llvmSha $tar
    New-Item -ItemType Directory -Force $llvm | Out-Null
    # The full archive unpacks to several GB; Blood only runs these two and Clang's own headers.
    tar.exe -xf $tar --strip-components=1 -C $llvm "$name/bin/clang.exe" "$name/bin/lld-link.exe" "$name/lib/clang"
    if ($LASTEXITCODE) { throw 'LLVM extraction failed' }
    Remove-Item $tar
}
& "$blood\bin\blood.exe" --version
& "$llvm\bin\clang.exe" --version

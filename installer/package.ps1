# Builds the Windows release artifacts:
#   dist\amux-<version>-<slug>.msi            安装包（按用户安装，无 UAC）
#   dist\amux-<version>-<slug>-portable.zip   便携版
#   slug = win64 (x64) 或 win-arm64 (arm64)
#
# Run from the repository root:
#   powershell -ExecutionPolicy Bypass -File installer\package.ps1                   # 本机架构
#   powershell -ExecutionPolicy Bypass -File installer\package.ps1 -Arch arm64       # x64 机器上交叉编出 ARM64
#
# Needs: MSVC toolchain (found through vswhere, or whatever this shell has),
# Rust (with the aarch64-pc-windows-msvc target when -Arch arm64 is cross-built)
# and the WiX CLI:
#   dotnet tool install --global wix --version 5.0.2

param(
    [ValidateSet("x64", "arm64")]
    [string]$Arch = $(if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq "Arm64") { "arm64" } else { "x64" }),
    [switch]$SkipUpx    # 不压缩 amux.exe（调试用，或者机器上没有 upx）
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
Write-Host "amux version: $version"

# --- Target ------------------------------------------------------------------
# Rust triple, the -arch value WiX understands, and the artifact slug. UPX
# cannot compress ARM64 PE files, so that build stays uncompressed.
$rustTarget = switch ($Arch) {
    "x64"   { "x86_64-pc-windows-msvc" }
    "arm64" { "aarch64-pc-windows-msvc" }
}
$slug = switch ($Arch) {
    "x64"   { "win64" }
    "arm64" { "win-arm64" }
}
$hostArch = switch ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLower()) {
    "arm64" { "arm64" }
    default { "x64" }   # x86 hosts take the x64 build; there is no 32-bit target
}
$crossBuilding = $hostArch -ne $Arch
$cargoArgs = @("build", "--release")
if ($crossBuilding) { $cargoArgs += @("--target", $rustTarget) }
$binDir = if ($crossBuilding) { "target\$rustTarget\release" } else { "target\release" }
Write-Host "building $Arch ($rustTarget)$(if ($crossBuilding) { ', cross from ' + $hostArch } else { ', native' })"

# --- MSVC environment --------------------------------------------------------
# Enter-VsDevShell puts the MSVC header/library paths into this process, which
# the toolchain needs for windows.h, resource compilation (rc.exe) and the
# final link. `-arch=arm64` selects the ARM64 cross tools on an x64 host.
$vswhere = Join-Path ((${env:ProgramFiles(x86)}, $env:ProgramFiles |
                        Where-Object { $_ -and (Test-Path (Join-Path $_ "Microsoft Visual Studio\Installer\vswhere.exe")) } |
                        Select-Object -First 1)) "Microsoft Visual Studio\Installer\vswhere.exe"
if ($vswhere -and (Test-Path $vswhere)) {
    $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    $devShell = Join-Path $vsPath "Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
    if (Test-Path $devShell) {
        Import-Module $devShell
        Enter-VsDevShell -VsInstallPath $vsPath -SkipAutomaticLocation -DevCmdArguments "-arch=$Arch" | Out-Null
    } else {
        Write-Warning "找不到 DevShell 模块，假设当前 shell 已有 MSVC 环境"
    }
} else {
    Write-Warning "找不到 vswhere.exe，假设当前 shell 已有 MSVC 环境"
}

# --- Linker for cross builds -------------------------------------------------
# When the target arch differs from the host, rustc's own MSVC tool discovery
# can miss the cross toolchain and fall back to the first `link.exe` on PATH —
# Git for Windows ships a Unix `link` under usr\bin that then gets picked and
# fails with "returned an unexpected error". Point cargo at the MSVC linker
# explicitly. link.exe is arch-agnostic for its output (it honours the
# /machine:ARM64 rustc passes); prefer the cross toolchain's copy when the
# image has VC.Tools.ARM64 installed, otherwise use the host one.
if ($crossBuilding) {
    $linkerCandidates = @()
    if ($env:VCToolsInstallDir) {
        $linkerCandidates += Join-Path $env:VCToolsInstallDir "bin\HostX64\$Arch\link.exe"
        $linkerCandidates += Join-Path $env:VCToolsInstallDir "bin\HostX64\$hostArch\link.exe"
    }
    $linker = $linkerCandidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if ($linker) {
        $linkerVar = "CARGO_TARGET_" + ($rustTarget -replace '-', '_').ToUpper() + "_LINKER"
        Set-Item -Path "env:$linkerVar" -Value $linker
        Write-Host "linker for ${rustTarget}: $linker"
    } else {
        Write-Warning "找不到 MSVC 的 link.exe（VCToolsInstallDir=$env:VCToolsInstallDir），rustc 可能选到 Git 自带的 link"
    }
}

# --- Release binary ----------------------------------------------------------
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { throw "cargo $($cargoArgs -join ' ') 失败" }

New-Item -ItemType Directory -Force -Path dist | Out-Null

# release 产物 19 MB 左右，全是真实的代码和数据（.text ~11.5 MB、.rdata ~6.9 MB，
# 内嵌了 JetBrains Mono / Nerd Font 和 ghostty 静态库），没有可剥的调试段。
# 体积靠 UPX 压：19.8 MB -> 6.5 MB（约 55 秒）。不想压就传 -SkipUpx。
$exe = "dist\amux.exe"
Copy-Item (Join-Path $binDir "amux.exe") $exe -Force
Write-Host ("未压缩 exe: {0:N1} MB" -f ((Get-Item $exe).Length / 1MB))

if (-not $SkipUpx -and $Arch -ne "x64") {
    Write-Host "UPX 不支持 ARM64 PE，按未压缩的 exe 打包"
} elseif (-not $SkipUpx) {
    $upx = (Get-Command upx, upx.exe -ErrorAction SilentlyContinue |
            Select-Object -First 1 -ExpandProperty Source)
    if (-not $upx) {
        $upx = "$env:USERPROFILE\scoop\shims\upx.exe", "D:\WinTools\cmdtools\upx.exe" |
               Where-Object { Test-Path $_ } | Select-Object -First 1
    }
    if ($upx) {
        Write-Host "UPX 压缩（约 1 分钟）…"
        & $upx -9 $exe | Out-Null
        if ($LASTEXITCODE -ne 0) { Write-Warning "UPX 失败，按未压缩的 exe 打包" }
    } else {
        Write-Warning "找不到 upx，按未压缩的 exe 打包（体积约 19 MB）"
    }
    Write-Host ("发布 exe: {0:N1} MB" -f ((Get-Item $exe).Length / 1MB))
}

# --- MSI ---------------------------------------------------------------------
wix build installer\amux.wxs -arch $Arch `
    -d SourceExe=$exe `
    -d SourceIcon=assets\icon.ico `
    -d Version=$version `
    -o "dist\amux-$version-$slug.msi"
if ($LASTEXITCODE -ne 0) { throw "wix build 失败" }

# --- Portable zip ------------------------------------------------------------
$staging = "dist\portable-$version-$slug"
if (Test-Path $staging) { Remove-Item -Recurse -Force $staging }
New-Item -ItemType Directory -Force -Path $staging | Out-Null
Copy-Item $exe $staging
Copy-Item installer\PORTABLE-README.txt $staging\README.txt
Compress-Archive -Path "$staging\*" -DestinationPath "dist\amux-$version-$slug-portable.zip" -Force
Remove-Item -Recurse -Force $staging

Get-ChildItem dist | Where-Object { $_.Name -notlike "_*" -and $_.Extension -in ".msi", ".zip" } |
    Format-Table Name, @{ n = "Size (MB)"; e = { "{0:N1}" -f ($_.Length / 1MB) } } -AutoSize

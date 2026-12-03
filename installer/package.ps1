# Builds the Windows release artifacts:
#   dist\amux-<version>-win64.msi            安装包（按用户安装，无 UAC）
#   dist\amux-<version>-win64-portable.zip   便携版
#
# Run from the repository root:
#   powershell -ExecutionPolicy Bypass -File installer\package.ps1
#
# Needs: MSVC toolchain (found through vswhere), Rust, and the WiX CLI:
#   dotnet tool install --global wix --version 5.0.2

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
Write-Host "amux version: $version"

# --- MSVC environment --------------------------------------------------------
# Enter-VsDevShell puts the MSVC header/library paths into this process, which
# libghostty-vt-sys's cc-rs build needs for windows.h.
$vswhere = Join-Path ((${env:ProgramFiles(x86)}, $env:ProgramFiles |
                        Where-Object { $_ -and (Test-Path (Join-Path $_ "Microsoft Visual Studio\Installer\vswhere.exe")) } |
                        Select-Object -First 1)) "Microsoft Visual Studio\Installer\vswhere.exe"
if ($vswhere -and (Test-Path $vswhere)) {
    $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    $devShell = Join-Path $vsPath "Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
    if (Test-Path $devShell) {
        Import-Module $devShell
        Enter-VsDevShell -VsInstallPath $vsPath -SkipAutomaticLocation -DevCmdArguments "-arch=x64" | Out-Null
    } else {
        Write-Warning "找不到 DevShell 模块，假设当前 shell 已有 MSVC 环境"
    }
} else {
    Write-Warning "找不到 vswhere.exe，假设当前 shell 已有 MSVC 环境"
}

# --- Release binary ----------------------------------------------------------
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build --release 失败" }

New-Item -ItemType Directory -Force -Path dist | Out-Null

# 约 19 MB：静态链接进来的 Ghostty 目标文件带着 DWARF 调试信息，llvm-strip /
# llvm-objcopy 对已链接的 PE 都不做剥离，这是 release 产物的正常体积。
# MSI 的 cab 会把它压到 6 MB 出头，安装后的磁盘占用就是这个大小。
$exe = "dist\amux.exe"
Copy-Item target\release\amux.exe $exe -Force
Write-Host ("发布 exe: {0:N1} MB" -f ((Get-Item $exe).Length / 1MB))

# --- MSI ---------------------------------------------------------------------
wix build installer\amux.wxs -arch x64 `
    -d SourceExe=$exe `
    -d SourceIcon=assets\icon.ico `
    -d Version=$version `
    -o "dist\amux-$version-win64.msi"
if ($LASTEXITCODE -ne 0) { throw "wix build 失败" }

# --- Portable zip ------------------------------------------------------------
$staging = "dist\portable-$version"
if (Test-Path $staging) { Remove-Item -Recurse -Force $staging }
New-Item -ItemType Directory -Force -Path $staging | Out-Null
Copy-Item $exe $staging
Copy-Item installer\PORTABLE-README.txt $staging\README.txt
Compress-Archive -Path "$staging\*" -DestinationPath "dist\amux-$version-win64-portable.zip" -Force
Remove-Item -Recurse -Force $staging

Get-ChildItem dist | Where-Object { $_.Name -notlike "_*" -and $_.Extension -in ".msi", ".zip" } |
    Format-Table Name, @{ n = "Size (MB)"; e = { "{0:N1}" -f ($_.Length / 1MB) } } -AutoSize

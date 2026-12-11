# amux 安装包

Windows 用 [WiX Toolset v5](https://wixtoolset.org/) 把 release 版的 `amux.exe` 打包成 MSI，
macOS 用 `installer/macos.sh` 打包出 `.app` 和 `.dmg`。两个安装包都是**单文件**应用：
字体、图标和 Ghostty 引擎都已静态链接进二进制，不需要额外的运行库或 VC++ 运行时。

Windows 打包见下文；macOS 的 `.app` / `.dmg` 打包见文末「macOS（.dmg）」一节。

## Windows

## 安装内容

| 项目 | 位置 |
|------|------|
| 程序本体 | `%LOCALAPPDATA%\Programs\amux\amux.exe` |
| 开始菜单 | `%APPDATA%\Microsoft\Windows\Start Menu\Programs\amux\amux.lnk` |
| 桌面快捷方式 | `%USERPROFILE%\Desktop\amux.lnk` |
| 用户 PATH | 追加 `%LOCALAPPDATA%\Programs\amux`（卸载时移除） |
| 控制面板卸载项 | `amux` 0.10.0 |

安装是**按用户**的（`Scope="perUser"`），不需要管理员权限，也不弹 UAC。
amux 自己的配置本来就在 `%APPDATA%\amux`，安装/卸载都不会删除它。

## 前置条件

```powershell
dotnet tool install --global wix --version 5.0.2
wix extension add -g WixToolset.UI.wixext/5.0.2   # 仅为兼容性预留，当前未使用向导 UI
```

WiX v7 需要接受 OSMF EULA，所以这里固定用 5.0.2。

## 构建

MSVC 环境（`libghostty-vt-sys` 需要 `windows.h`），先出 release 版 exe：

```bat
call "D:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat"
cargo build --release
```

`cargo build --release` 的产物约 19 MB，**里面没有任何可剥的调试段**（`llvm-objdump -h`
只有 `.text` 11.5 MB、`.rdata` 6.9 MB、`.pdata`、`.rsrc`、`.reloc`）：体积来自真实代码和内嵌资源的静态链接
——JetBrains Mono、Nerd Font 符号字体、ghostty 静态库都在 exe 里。

所以体积靠 UPX 压：`upx -9` 把 19.8 MB 压到约 6.5 MB（55 秒左右），
`D:\WinTools\DevTools\amux` 里那份常年运行的 exe 就是 UPX 压过的（PE 段名是 `UPX0`/`UPX1`）。
`package.ps1` 默认做这一步，传 `-SkipUpx` 可以跳过。注意 UPX 壳偶尔会被杀软误报，
启动时也要多解压一次（十几毫秒）。

手工打包（先把 `target\release\amux.exe` 压好放到 `dist\amux.exe`）：

```bash
upx -9 dist/amux.exe
wix build installer/amux.wxs -arch x64 ^
    -d SourceExe=dist/amux.exe ^
    -d SourceIcon=assets/icon.ico ^
    -d Version=0.10.0 ^
    -o dist/amux-0.10.0-win64.msi
```

或者直接跑脚本，它会依次完成 release 构建、UPX、MSI 和便携 zip：

```powershell
powershell -ExecutionPolicy Bypass -File installer\package.ps1              # x64
powershell -ExecutionPolicy Bypass -File installer\package.ps1 -Arch arm64  # ARM64（x64 机器上交叉编）
```

`-Arch` 决定 Rust target（`aarch64-pc-windows-msvc`）、WiX 的 `-arch` 和产物名
（`win-arm64`）。ARM64 版在 x64 机器上构建时，需要 VS 安装器里勾上 ARM64 的 MSVC
工具链组件（`MSVC v143 - VS 2022 C++ ARM64/ARM64EC build tools`）并
`rustup target add aarch64-pc-windows-msvc`；`libghostty-vt-sys` 那边由 zig 交叉编译，
不需要额外处理。UPX 不支持 ARM64 PE，那一版永远按未压缩的 exe 打包。

### Zig 版本和 MSVC STL 的关系（CI 的补丁）

`libghostty-vt-sys` 只能跑 Zig 0.15.2（ghostty 的 `build.zig.zon` 写死，0.16/0.17
会被 `requireZig` 直接拒绝），而 0.15.2 内置的 Clang 是 20.1。GitHub runner 上的
MSVC 工具集是持续更新到最新 servising 版本，其 STL 的 `yvals_core.h` 里有
STL1000 检查，要求 Clang 22+：

```
error STL1000: Unexpected compiler version, expected Clang 22 or newer.
```

于是 Ghostty 的 C++ 依赖（simdutf、highway）编不过。解决办法不是在 CI 上换工具集
（zig 只认通过 vswhere 检测到的最新工具集，并不会读 vcvars 设置的 INCLUDE 环境变量，
换旧工具集无效），而是在 `setup-build` action 里给这两个依赖加一个 STL 官方留的口子：

```zig
lib.root_module.addCMacro("_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH", "1");
```

`_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH` 是 Microsoft 给非支持编译器（比如较旧的
CUDA 工具链）用的开关，定义了就直接跳过 STL1000 检查。这一步只作用于 Windows 和
vendored Ghostty 那一份 checkout（SHA 固定，所以补丁能一直应用）。

## 安装包设计要点

- **没有安装向导**：WixUI 预置的向导（Minimal / InstallDir / Advanced / ProgressOnly）都
  要求 EULA 页面，而本仓库没有 LICENSE 文件；WiX v5 的 UI 扩展也不再提供
  `ui:DialogRef`，自绘对话框还得自己排 `InstallUISequence`。所以 `amux.wxs` 干脆不挂 UI，
  双击后由 Windows Installer 自己显示进度和错误对话框。要加引导页时，先在
  `amux.wxs` 里补 `<WixVariable Id="WixUILicenseRtf" Value="installer\license.rtf" />`，
  再挂 `ui:WixUI`。
- **没有 Windows 版本 LaunchCondition**：非 Windows 10 清单的进程里，Windows Installer 把
  `VersionNT` 报成 6.3（603），`VersionNT >= 1000` 会误杀正常机器。系统要求在 README 里
  说明，不在这里卡。
- **升级**：`UpgradeCode` 固定，`AllowSameVersionUpgrades="yes"`，同版本重装和升级都能覆盖。
- **已知小坑**：`msiexec /qn` 静默安装时，Windows Installer 的服务端会把这个 per-user 包
  在 HKLM 里也注册一份卸载项。文件、快捷方式、PATH 都是按用户写的，卸载仍然干净；
  多用户机器上其他账号可能看到一条多余的“amux”卸载记录。

## 验证过的流程

```powershell
# 静默安装（不需要管理员）
Start-Process msiexec.exe -ArgumentList '/i','dist\amux-0.10.0-win64.msi','/qn','/l*v','dist\install.log' -Wait
# 验证：%LOCALAPPDATA%\Programs\amux\amux.exe、开始菜单与桌面快捷方式、
#       HKCU PATH 末尾出现安装目录、（可选）在"应用和功能"里看到 amux
Start-Process msiexec.exe -ArgumentList '/x','dist\amux-0.10.0-win64.msi','/qn' -Wait
# 验证：以上内容全部清理，只剩 %APPDATA%\amux（用户配置，故意保留）
```

剥离后的 exe 也做过冒烟测试：启动进程，单实例检测（`%APPDATA%\amux\single-instance.json`）
命中后以 0 退出，与已有实例共存正常。

## 便携版

`dist/amux-0.10.0-win64-portable.zip` 只包含 `amux.exe` 和一份说明，解压即用，
配置仍然写到 `%APPDATA%\amux`。

## macOS（.dmg）

macOS 产物是一个 `.app` 加一个可拖拽安装的 `.dmg`，由 `installer/macos.sh` 生成：

```bash
bash installer/macos.sh            # 构建 release 并打包
bash installer/macos.sh --no-build # 复用 target/release/amux，只打包
```

需要 macOS（脚本用到 `sips` / `iconutil` / `hdiutil`）、Rust、Zig 0.15.2
（`libghostty-vt-sys` 用它编译 Ghostty 引擎）。

脚本做四件事：把 `assets/icon.png`（1024×1024）经 `sips` + `iconutil` 转成
`Resources/amux.icns`；按 `Contents/MacOS/amux` + `Info.plist` 组装 `.app`；对 bundle
做 ad-hoc 签名；把 `.app` 和一个指向 `/Applications` 的软链接放进 staging，用
`hdiutil -format UDZO` 打成压缩 DMG。

产物（`<arch>` 为 `arm64` 或 `x64`，由 `--target` 决定，默认本机架构）：

| 文件 | 说明 |
|------|------|
| `dist/amux.app` | 应用包（已签名，可直接双击运行） |
| `dist/amux-<version>-macos-<arch>.dmg` | 拖到 `/Applications` 安装的磁盘映像 |
| `dist/amux-<version>-macos-<arch>.zip` | `.app` 的 zip（用 `ditto` 保留签名/资源分支） |

默认是 ad-hoc 签名（`codesign -s -`）：本机可以运行，但 Gatekeeper 会提示
“无法验证开发者”。正式分发时设置 `CODESIGN_IDENTITY="Developer ID Application: …"`，
签名后自行用 `notarytool` 公证（脚本不含公证步骤）。`BUNDLE_ID` 可覆盖默认的
`com.stxh.amux`。`LSMinimumSystemVersion` 设为 11.0。

Intel 版可以在 Apple Silicon 机器上交叉构建：

```bash
rustup target add x86_64-apple-darwin
bash installer/macos.sh --target x86_64-apple-darwin
```

## Linux（.tar.gz）

`installer/linux.sh` 打出一个 tarball：`amux` 二进制、`amux.desktop`、图标和一个
`install.sh`（默认装到 `~/.local`，可用 `PREFIX` 覆盖）。二进制和 Windows/macOS
一样是单文件，Ghostty 引擎、字体和图标都静态链进去了；运行期只依赖 glibc 和 GPU 驱动。

构建机需要 wayland / xkbcommon / fontconfig 的开发头文件（pkg-config 要用）：

```bash
sudo apt-get install -y libwayland-dev libxkbcommon-dev libfontconfig1-dev libegl-dev libgl-dev
rustup target add aarch64-unknown-linux-gnu   # 仅在交叉构建时需要
bash installer/linux.sh --target aarch64-unknown-linux-gnu
```

产物是 `dist/amux-<version>-linux-<arch>.tar.gz`。二进制链接的是构建机的 glibc，
在 Ubuntu 24.04 上构建就需要目标机 glibc ≥ 2.39；要支持更老的发行版，就在更老的
发行版上构建。

### CI

两个 workflow：

| 文件 | 触发 | 内容 |
|------|------|------|
| `.github/workflows/release.yml` | 任意 tag 推送 / 手动 | 六个平台的 release 包，附加到该 tag 的 GitHub Release |
| `.github/workflows/ci.yml` | push 到 `main` / PR / 手动 | 三个 OS 上 `cargo test --release`，不做打包 |

`release.yml` 的矩阵：

| job | runner | 产物 |
|-----|--------|------|
| `windows-x64` | `windows-latest` | `amux-<ver>-win64.msi`、`-win64-portable.zip`（UPX 压缩） |
| `windows-arm64` | `windows-latest` | `amux-<ver>-win-arm64.msi`、`-win-arm64-portable.zip`（ARM64 不支持 UPX） |
| `macos-arm64` | `macos-15` | `amux-<ver>-macos-arm64.dmg` / `.zip` |
| `macos-x64` | `macos-15` | `amux-<ver>-macos-x64.dmg` / `.zip`（交叉编译） |
| `linux-x64` | `ubuntu-24.04` | `amux-<ver>-linux-x64.tar.gz` |
| `linux-arm64` | `ubuntu-24.04-arm` | `amux-<ver>-linux-arm64.tar.gz` |

每个 job 都会克隆 pinned 的 Ghostty 源码（`--filter=blob:none`，按 OS + commit 缓存）、
装 Zig 0.15.2 并缓存 Zig 的全局 package cache、缓存 Rust 构建目录，然后调用对应的
installer 脚本。`release` job 汇总所有 artifact、生成 `SHA256SUMS.txt` 再创建 Release。
`workflow_dispatch` 只上传 artifact、不建 Release，适合验证打包改动。

几个注意点：

- Windows 两个 job 都靠 `setup-build` 里那处 `_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH`
  补丁才能编译 Ghostty 的 C++ 依赖（原因见上面“Zig 版本和 MSVC STL 的关系”），WiX 用
  `dotnet tool install --global wix` 装 5.0.2，UPX 用 choco 装。
- `windows-arm64` 是 x64 runner 上交叉编译：`package.ps1` 用 `vcvars -arch=arm64`
  切到 ARM64 交叉工具链，runner 自带（`aarch64-pc-windows-msvc` 由 rustup 装）。
  zig 交叉编 Ghostty 到 `aarch64-windows-msvc` 需要完整的 ARM64 CRT（`VC.Tools.ARM64`
  组件）；本地机器上只装了部分 ARM64 文件时，`zig cc -target aarch64-windows-msvc`
  会报 `failed to find libc installation`，装齐该组件即可。
- 交叉构建时 `package.ps1` 还会把 `CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_LINKER`
  显式指向 MSVC 的 `link.exe`。不设的话 rustc 的 MSVC 工具探测有时会错过交叉工具链，
  退回到 PATH 里第一个 `link.exe` —— Git for Windows 的 `usr\bin\link.exe` 是个 Unix
  `link`，会以 “returned an unexpected error” 失败。优先用 `HostX64\arm64`，
  镜像没装 ARM64 工具时退回 `HostX64\x64`（link.exe 按 `/machine:ARM64` 输出）。
- macOS job 固定在 `macos-15`，而不是 `macos-latest`：后者现在是 macOS 26（Xcode 26），
  其 SDK 的 libSystem 与 Zig 0.15.2 自带的 stub 不匹配，链接会报
  `undefined symbol: __availability_version_check`。
- `macos-x64` 用同一个 Apple Silicon runner 交叉编译；Xcode 和 zig 都能直接出 Intel 产物。
- `linux-arm64` 用 GitHub 的 ARM runner 原生构建，而不是在 x64 上交叉：wayland /
  xkbcommon / fontconfig 走 pkg-config，交叉 sysroot 很难配平。私有仓库取消该 runner
  的话，去掉矩阵里这一项，或换成 `runs-on: ubuntu-latest` 再自行搭 aarch64 sysroot。
- `ubuntu-24.04` / `ubuntu-24.04-arm` 是显式固定的（不用 `ubuntu-latest`），这样
  tarball 链接的 glibc 下限可预期；`macos-15` 同理。
- Ghostty 源码克隆和 Zig package cache 都是纯缓存：第一次运行要下载 Ghostty 和 Zig 的
  依赖，之后命中缓存后构建基本不依赖网络。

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
powershell -ExecutionPolicy Bypass -File installer\package.ps1
```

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

产物：

| 文件 | 说明 |
|------|------|
| `dist/amux.app` | 应用包（已签名，可直接双击运行） |
| `dist/amux-<version>-macos.dmg` | 拖到 `/Applications` 安装的磁盘映像 |
| `dist/amux-<version>-macos.zip` | `.app` 的 zip（用 `ditto` 保留签名/资源分支） |

默认是 ad-hoc 签名（`codesign -s -`）：本机可以运行，但 Gatekeeper 会提示
“无法验证开发者”。正式分发时设置 `CODESIGN_IDENTITY="Developer ID Application: …"`，
签名后自行用 `notarytool` 公证（脚本不含公证步骤）。`BUNDLE_ID` 可覆盖默认的
`com.stxh.amux`。`LSMinimumSystemVersion` 设为 11.0。

### CI

`.github/workflows/macos-release.yml` 在**任意 tag** 推送时于 `macos-latest` 上构建
DMG：克隆 pinned 的 Ghostty 源码（`--filter=blob:none`，带缓存）、装 Zig 0.15.2、
跑 `installer/macos.sh`，上传 artifact 并把 `.dmg` / `.zip` 附加到该 tag 的 GitHub
Release。`workflow_dispatch` 可手动重跑（只上传 artifact，不建 Release）。

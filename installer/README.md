# amux Windows 安装包

用 [WiX Toolset v5](https://wixtoolset.org/) 把 release 版的 `amux.exe` 打包成 MSI。
安装包是**单文件**应用安装：字体、图标和 Ghostty 引擎都已静态链接进 `amux.exe`，
不需要额外的运行库或 VC++ 运行时。

## 安装内容

| 项目 | 位置 |
|------|------|
| 程序本体 | `%LOCALAPPDATA%\Programs\amux\amux.exe` |
| 开始菜单 | `%APPDATA%\Microsoft\Windows\Start Menu\Programs\amux\amux.lnk` |
| 桌面快捷方式 | `%USERPROFILE%\Desktop\amux.lnk` |
| 用户 PATH | 追加 `%LOCALAPPDATA%\Programs\amux`（卸载时移除） |
| 控制面板卸载项 | `amux` 0.9.0 |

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

`cargo build --release` 的产物约 19 MB：静态链接进来的 Ghostty 目标文件带着 DWARF
调试信息，而 `llvm-strip` / `llvm-objcopy` 对**已链接的 PE** 都是空操作，剥不掉。
这是 release 产物的正常体积，MSI 的 cab 会把它压到 6 MB 出头，安装后的磁盘占用就是它。

然后打包（工程根目录执行）：

```bash
wix build installer/amux.wxs -arch x64 ^
    -d SourceExe=target/release/amux.exe ^
    -d SourceIcon=assets/icon.ico ^
    -d Version=0.9.0 ^
    -o dist/amux-0.9.0-win64.msi
```

或者直接跑脚本，它会依次完成 release 构建、剥离、MSI 和便携 zip：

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
Start-Process msiexec.exe -ArgumentList '/i','dist\amux-0.9.0-win64.msi','/qn','/l*v','dist\install.log' -Wait
# 验证：%LOCALAPPDATA%\Programs\amux\amux.exe、开始菜单与桌面快捷方式、
#       HKCU PATH 末尾出现安装目录、（可选）在"应用和功能"里看到 amux
Start-Process msiexec.exe -ArgumentList '/x','dist\amux-0.9.0-win64.msi','/qn' -Wait
# 验证：以上内容全部清理，只剩 %APPDATA%\amux（用户配置，故意保留）
```

剥离后的 exe 也做过冒烟测试：启动进程，单实例检测（`%APPDATA%\amux\single-instance.json`）
命中后以 0 退出，与已有实例共存正常。

## 便携版

`dist/amux-0.9.0-win64-portable.zip` 只包含 `amux.exe` 和一份说明，解压即用，
配置仍然写到 `%APPDATA%\amux`。

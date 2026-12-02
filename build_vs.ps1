$ErrorActionPreference = "Continue"
Import-Module "D:\Program Files\Microsoft Visual Studio\18\Community\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
Enter-VsDevShell -VsInstallPath "D:\Program Files\Microsoft Visual Studio\18\Community" -SkipAutomaticLocation -DevCmdArguments "-arch=x64"
Set-Location "G:\src\NewCode\amux"
cargo build --release 2>&1
exit $LASTEXITCODE
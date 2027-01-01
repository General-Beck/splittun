Unicode true
Target amd64-unicode
RequestExecutionLevel user
!include "MUI2.nsh"
Name "SplitTun 0.14.0-rc1"
OutFile "..\target\SplitTun-Setup-Windows11-x64.exe"
InstallDir "$LOCALAPPDATA\Programs\SplitTun"
SetCompressor /SOLID lzma
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\splittun-win.exe"
!define MUI_FINISHPAGE_RUN_PARAMETERS "tray"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Russian"
!macro CloseTray
  FindWindow $0 "SplitTunTray"
  IntCmp $0 0 +3
  SendMessage $0 0x10 0 0 /TIMEOUT=3000
  Sleep 1000
!macroend
Section
  !insertmacro CloseTray
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  File "target\x86_64-pc-windows-gnu\release\splittun-win.exe"
  File "README.ru.md"
  File "README.en.md"
  File "example.json"
  File "https-example.json"
  File "..\LICENSE"
  File "..\NOTICE.md"
  File "..\target\ThirdParty.zip"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\SplitTun.lnk" "$INSTDIR\splittun-win.exe" "tray"
  CreateShortcut "$SMPROGRAMS\SplitTun Console.lnk" "$INSTDIR\splittun-win.exe"
  CreateShortcut "$SMPROGRAMS\SplitTun Web.lnk" "$INSTDIR\splittun-win.exe" "web"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SplitTun" "DisplayName" "SplitTun 0.14.0-rc1"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SplitTun" "DisplayVersion" "0.14.0-rc1"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SplitTun" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd
Section "Uninstall"
  !insertmacro CloseTray
  SetShellVarContext current
  Delete "$SMPROGRAMS\SplitTun.lnk"
  Delete "$SMPROGRAMS\SplitTun Web.lnk"
  Delete "$SMPROGRAMS\SplitTun Console.lnk"
  Delete "$INSTDIR\splittun-win.exe"
  Delete "$INSTDIR\README.ru.md"
  Delete "$INSTDIR\README.en.md"
  Delete "$INSTDIR\example.json"
  Delete "$INSTDIR\https-example.json"
  Delete "$INSTDIR\NOTICE.md"
  Delete "$INSTDIR\ThirdParty.zip"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SplitTun"
SectionEnd

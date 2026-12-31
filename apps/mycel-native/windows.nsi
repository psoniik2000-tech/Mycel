Unicode true
RequestExecutionLevel user
!include "MUI2.nsh"
!include "LogicLib.nsh"
!define ProtocolKey "Software\Classes\mycel"
!define UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\MycelNative"
!define LegacyCommand '"$LOCALAPPDATA\Mycel\mycel-app.exe" "%1"'
!define NativeCommand '"$INSTDIR\mycel-native.exe" "%1"'
!define MUI_ICON "..\mycel-app\src-tauri\icons\icon.ico"
Name "Mycel Native"
OutFile "..\..\target\release\bundle\nsis\Mycel-Native_0.8.0_x64-setup.exe"
InstallDir "$LOCALAPPDATA\Mycel Native"
VIProductVersion "0.8.0.0"
VIAddVersionKey "ProductName" "Mycel Native"
VIAddVersionKey "FileDescription" "Mycel Native"
VIAddVersionKey "FileVersion" "0.8.0"
VIAddVersionKey "LegalCopyright" "Mycel"
SetCompressor /SOLID lzma
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\mycel-native.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
Section "Mycel"
    SetShellVarContext current
    SetOutPath "$INSTDIR"
    File "..\..\target\release\mycel-native.exe"
    File /oname=mycel.ico "..\mycel-app\src-tauri\icons\icon.ico"
    CreateShortcut "$SMPROGRAMS\Mycel Native.lnk" "$INSTDIR\mycel-native.exe" "" "$INSTDIR\mycel.ico"
    CreateShortcut "$DESKTOP\Mycel Native.lnk" "$INSTDIR\mycel-native.exe" "" "$INSTDIR\mycel.ico"
    ; Only replace the standard legacy registration. Keep custom handlers.
    ReadRegStr $0 HKCU "${ProtocolKey}\shell\open\command" ""
    ${If} $0 == '${LegacyCommand}'
        WriteRegDWORD HKCU "${UninstallKey}" "ReplacedLegacy" 1
        StrCpy $0 ""
    ${EndIf}
    ${If} $0 == ""
        WriteRegStr HKCU "${ProtocolKey}" "" "URL:Mycel"
        WriteRegStr HKCU "${ProtocolKey}" "URL Protocol" ""
        WriteRegStr HKCU "${ProtocolKey}\shell\open\command" "" '${NativeCommand}'
    ${EndIf}
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    WriteRegStr HKCU "${UninstallKey}" "DisplayName" "Mycel Native"
    WriteRegStr HKCU "${UninstallKey}" "DisplayVersion" "0.8.0"
    WriteRegStr HKCU "${UninstallKey}" "DisplayIcon" "$INSTDIR\mycel.ico"
    WriteRegStr HKCU "${UninstallKey}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd
Section "Uninstall"
    SetShellVarContext current
    ReadRegStr $0 HKCU "${ProtocolKey}\shell\open\command" ""
    ${If} $0 == '${NativeCommand}'
        ReadRegDWORD $1 HKCU "${UninstallKey}" "ReplacedLegacy"
        ${If} $1 == 1
        ${AndIf} ${FileExists} "$LOCALAPPDATA\Mycel\mycel-app.exe"
            WriteRegStr HKCU "${ProtocolKey}\shell\open\command" "" '${LegacyCommand}'
        ${Else}
            DeleteRegKey HKCU "${ProtocolKey}"
        ${EndIf}
    ${EndIf}
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "MycelNative"
    Delete "$SMPROGRAMS\Mycel Native.lnk"
    Delete "$DESKTOP\Mycel Native.lnk"
    Delete "$INSTDIR\mycel-native.exe"
    Delete "$INSTDIR\mycel.ico"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "${UninstallKey}"
SectionEnd

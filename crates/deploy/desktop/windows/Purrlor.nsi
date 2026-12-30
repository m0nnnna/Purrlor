!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"

; The install folder, uninstall key, file name and the /S /RELAUNCH /TRAY switches are those of the
; installers before this one (apps/desktop/installer/Purrlor.nsi), so that an installed app updates
; itself straight onto this. build.sh gives APPVERSION, SOURCE, ICON and OUTFILE.

!define EXE_NAME "Purrlor.exe"
; Programs go under Programs\; %LOCALAPPDATA%\Purrlor is the app's settings and data, which an upgrade
; or uninstall must leave alone (that's where people's sign-ins live).
!define INSTALLDIR "$LOCALAPPDATA\Programs\Purrlor"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Purrlor"
; What Microsoft's WebView2 is installed as, and where its installer comes from.
!define WEBVIEW "Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define WEBVIEW_SETUP "https://go.microsoft.com/fwlink/p/?LinkId=2124703"

Name "Purrlor"
OutFile "${OUTFILE}"
InstallDir "${INSTALLDIR}"
RequestExecutionLevel user
Unicode True
SetCompressor /SOLID lzma

VIProductVersion "${APPVERSION}.0"
VIAddVersionKey "ProductName" "Purrlor"
VIAddVersionKey "CompanyName" "MeowOps"
VIAddVersionKey "FileDescription" "Purrlor Desktop Installer"
VIAddVersionKey "FileVersion" "${APPVERSION}"
VIAddVersionKey "ProductVersion" "${APPVERSION}"
VIAddVersionKey "LegalCopyright" "MeowOps"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE_NAME}"
!define MUI_FINISHPAGE_RUN_TEXT "Start Purrlor"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Purrlor keeps running in the tray after its window is closed, so an upgrade or uninstall has to stop it
; first or its files are locked. By name only, not the tree under it (/T): an update is started by
; Purrlor itself, and that would stop this installer too.
!macro StopPurrlor
  nsExec::Exec 'taskkill /IM "${EXE_NAME}" /F'
  Pop $0
  Sleep 800
!macroend

; Whether WebView2 is here, for everyone or for this person: its version in $0, or nothing.
Function FindWebView
  ${If} ${RunningX64}
    ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\${WEBVIEW}" "pv"
  ${Else}
    ReadRegStr $0 HKLM "SOFTWARE\${WEBVIEW}" "pv"
  ${EndIf}
  ${If} $0 == "0.0.0.0"
    StrCpy $0 ""
  ${EndIf}
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\${WEBVIEW}" "pv"
    ${If} $0 == "0.0.0.0"
      StrCpy $0 ""
    ${EndIf}
  ${EndIf}
FunctionEnd

; Windows 11 has it, Windows 10 mostly. Without it the window can't be drawn, so Microsoft's own small
; installer is fetched, and run only if Microsoft signed it. This comes before anything is changed: if it
; can't be had, what was installed stays as it was.
Section "-WebView2"
  Call FindWebView
  ${If} $0 == ""
    DetailPrint "Getting Microsoft Edge WebView2, which Purrlor needs..."
    InitPluginsDir
    System::Call 'kernel32::SetEnvironmentVariable(t "PURRLOR_WEBVIEW", t "$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe")'
    nsExec::Exec `powershell -NoProfile -NonInteractive -Command "$$ErrorActionPreference = 'Stop'; [Net.ServicePointManager]::SecurityProtocol = 'Tls12'; Invoke-WebRequest -UseBasicParsing -Uri '${WEBVIEW_SETUP}' -OutFile $$env:PURRLOR_WEBVIEW; $$s = Get-AuthenticodeSignature -LiteralPath $$env:PURRLOR_WEBVIEW; if ($$s.Status -ne 'Valid' -or $$s.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') { Remove-Item -LiteralPath $$env:PURRLOR_WEBVIEW; exit 1 }"`
    Pop $1
    ${If} $1 == "0"
    ${AndIf} ${FileExists} "$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe"
      ExecWait '"$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe" /silent /install'
    ${EndIf}
    Call FindWebView
    ${If} $0 == ""
      MessageBox MB_OK|MB_ICONSTOP "Purrlor needs the Microsoft Edge WebView2 Runtime, which isn't on this computer and couldn't be fetched.$\n$\nInstall it from https://developer.microsoft.com/microsoft-edge/webview2/ and run this again." /SD IDOK
      SetErrorLevel 2
      Abort "Purrlor was not installed: WebView2 is missing."
    ${EndIf}
  ${EndIf}
SectionEnd

Section "Purrlor" SEC_MAIN
  SectionIn RO
  SetShellVarContext current
  !insertmacro StopPurrlor
  ; Replace, don't merge: files of an older kind of app shouldn't linger. $INSTDIR is always the fixed
  ; Programs\Purrlor folder (there's no directory page), so this only ever removes our files.
  RMDir /r "$INSTDIR"
  SetOutPath "$INSTDIR"
  File "${SOURCE}\Purrlor.exe"
  File "${SOURCE}\WebView2Loader.dll"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Purrlor"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APPVERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "MeowOps"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${EXE_NAME},0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section /o "Desktop Shortcut" SEC_DESKTOP
  SetShellVarContext current
  CreateShortCut "$DESKTOP\Purrlor.lnk" "$INSTDIR\${EXE_NAME}" "" "$INSTDIR\${EXE_NAME}" 0
SectionEnd

; Not optional: it is how the app is opened again, and how Windows knows whose notifications they are.
Section "Start Menu Shortcut" SEC_STARTMENU
  SectionIn RO
  SetShellVarContext current
  CreateDirectory "$SMPROGRAMS\Purrlor"
  CreateShortCut "$SMPROGRAMS\Purrlor\Purrlor.lnk" "$INSTDIR\${EXE_NAME}" "" "$INSTDIR\${EXE_NAME}" 0
  Delete "$SMPROGRAMS\Purrlor\Uninstall Purrlor.lnk"
SectionEnd

; An update runs this silently: /S, plus /RELAUNCH to start the new version afterwards (/TRAY: in the
; tray, as at sign-in).
Function Relaunch
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/RELAUNCH" $1
  ${IfNot} ${Errors}
  ${AndIf} ${FileExists} "$INSTDIR\${EXE_NAME}"
    ClearErrors
    ${GetOptions} $0 "/TRAY" $1
    ${If} ${Errors}
      Exec '"$INSTDIR\${EXE_NAME}"'
    ${Else}
      Exec '"$INSTDIR\${EXE_NAME}" --tray'
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  Call Relaunch
FunctionEnd

; An update that couldn't be made brings back what was there.
Function .onInstFailed
  Call Relaunch
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  !insertmacro StopPurrlor
  Delete "$DESKTOP\Purrlor.lnk"
  Delete "$SMPROGRAMS\Purrlor\Purrlor.lnk"
  Delete "$SMPROGRAMS\Purrlor\Uninstall Purrlor.lnk"
  RMDir "$SMPROGRAMS\Purrlor"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Purrlor"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; What it is registered as for its notifications.
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\Purrlor"
  RMDir /r "$INSTDIR"
SectionEnd

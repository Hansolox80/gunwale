; mBrowser Windows Installer (NSIS 3.x + MUI2 + MultiUser)
;
; Build from repo root:
;   makensis packaging\windows\installer.nsi
; Or with overrides:
;   makensis /DVERSION=0.1.0 /DBINARY=target\release\mbrowser.exe /DOUTFILE=dist\mbrowser-v0.1.0-windows-x64-setup.exe packaging\windows\installer.nsi

Unicode True
SetCompressor /SOLID lzma

!define APP_NAME "mBrowser"
!define APP_EXE "mbrowser.exe"
!define APP_ID "dev.mbrowser.Browser"
!define APP_PUBLISHER "mBrowser Project"
!define APP_URL "https://github.com/Hansolox80/mbrowser"
!define APP_DESC "A lightweight, minimalist desktop web browser."
!define PROGID "mBrowserHTML"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef VI_VERSION
  !define VI_VERSION "${VERSION}.0"
!endif
!ifndef BINARY
  !define BINARY "..\..\target\release\mbrowser.exe"
!endif
!ifndef ICON_FILE
  !define ICON_FILE "..\..\assets\icons\mbrowser.ico"
!endif
!ifndef LICENSE_FILE
  !define LICENSE_FILE "..\..\LICENSE"
!endif
!ifndef OUTFILE
  !define OUTFILE "..\..\mbrowser-v${VERSION}-windows-x64-setup.exe"
!endif

; MultiUser configuration:
;   - Defaults to CurrentUser (%LOCALAPPDATA%\Programs\mBrowser, no admin required).
;   - Supports AllUsers ($PROGRAMFILES64\mBrowser) when run with elevation or /AllUsers.
!define MULTIUSER_EXECUTIONLEVEL Highest
!define MULTIUSER_MUI
!define MULTIUSER_INSTALLMODE_COMMANDLINE
!define MULTIUSER_INSTALLMODE_DEFAULT_CURRENTUSER
!define MULTIUSER_INSTALLMODE_INSTDIR "${APP_NAME}"
!define MULTIUSER_INSTALLMODE_FUNCTION SetInstallDir
!define MULTIUSER_INSTALLMODE_UNFUNCTION un.SetInstallDir
!define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_KEY "${UNINST_KEY}"
!define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_VALUENAME "InstallMode"
!define MULTIUSER_INSTALLMODE_INSTDIR_REGISTRY_KEY "${UNINST_KEY}"
!define MULTIUSER_INSTALLMODE_INSTDIR_REGISTRY_VALUENAME "InstallLocation"

!include "MultiUser.nsh"
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
BrandingText "${APP_NAME} ${VERSION}"
ShowInstDetails show
ShowUnInstDetails show

; Modern UI configuration
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"

; Installer pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
!insertmacro MULTIUSER_PAGE_INSTALLMODE
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; Uninstaller pages
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; Languages
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "PortugueseBR"

; Version info on the installer executable itself
VIProductVersion "${VI_VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "${APP_NAME} Installer"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "Copyright (c) 2026 The mBrowser Contributors"

Function .onInit
  SetRegView 64
  !insertmacro MULTIUSER_INIT
FunctionEnd

Function un.onInit
  SetRegView 64
  !insertmacro MULTIUSER_UNINIT
FunctionEnd

Function SetInstallDir
  SetRegView 64
  ${If} $MultiUser.InstallMode == "CurrentUser"
    ${If} $INSTDIR == "$LOCALAPPDATA\${APP_NAME}"
      StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${APP_NAME}"
    ${EndIf}
  ${Else}
    ${If} $INSTDIR == "$PROGRAMFILES\${APP_NAME}"
      StrCpy $INSTDIR "$PROGRAMFILES64\${APP_NAME}"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.SetInstallDir
  SetRegView 64
  ${If} $MultiUser.InstallMode == "CurrentUser"
    SetShellVarContext current
  ${Else}
    SetShellVarContext all
  ${EndIf}
FunctionEnd

; ---------------------------------------------------------------------------
; Installer Sections
; ---------------------------------------------------------------------------

Section "${APP_NAME} (required)" SecCore
  SectionIn RO
  SetRegView 64
  SetOutPath "$INSTDIR"

  File "/oname=${APP_EXE}" "${BINARY}"
  File "/oname=LICENSE" "${LICENSE_FILE}"
  File "/oname=mbrowser.ico" "${ICON_FILE}"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\mbrowser.ico" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe" "/$MultiUser.InstallMode" "$INSTDIR\mbrowser.ico" 0

  ; Add/Remove Programs registration
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr SHCTX "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr SHCTX "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\mbrowser.ico"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallMode" "$MultiUser.InstallMode"
  WriteRegStr SHCTX "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe" /$MultiUser.InstallMode'
  WriteRegStr SHCTX "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /$MultiUser.InstallMode /S'
  WriteRegDWORD SHCTX "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD SHCTX "${UNINST_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD SHCTX "${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Desktop Shortcut" SecDesktop
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\mbrowser.ico" 0
SectionEnd

Section "Register as Default Web Browser (http / https)" SecDefaultBrowser
  SetRegView 64

  ; StartMenuInternet client registration
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}" "" "${APP_NAME}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities" "ApplicationName" "${APP_NAME}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities" "ApplicationDescription" "${APP_DESC}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities" "ApplicationIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\Startmenu" "StartMenuInternet" "${APP_NAME}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\URLAssociations" "http" "${PROGID}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\URLAssociations" "https" "${PROGID}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\FileAssociations" ".htm" "${PROGID}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\FileAssociations" ".html" "${PROGID}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\FileAssociations" ".shtml" "${PROGID}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\FileAssociations" ".xht" "${PROGID}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities\FileAssociations" ".xhtml" "${PROGID}"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\DefaultIcon" "" "$INSTDIR\${APP_EXE},0"
  WriteRegStr SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}\shell\open\command" "" '"$INSTDIR\${APP_EXE}"'

  ; RegisteredApplications entry so Windows Default Apps lists mBrowser
  WriteRegStr SHCTX "Software\RegisteredApplications" "${APP_NAME}" "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities"

  ; ProgID handler for http/https URLs and HTML documents
  WriteRegStr SHCTX "Software\Classes\${PROGID}" "" "${APP_NAME} HTML Document"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "AppUserModelId" "${APP_ID}"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "ApplicationName" "${APP_NAME}"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "ApplicationDescription" "${APP_DESC}"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "ApplicationIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\${APP_EXE},0"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\${APP_EXE}" "%1"'

  ; Notify Windows Shell of association changes (SHCNE_ASSOCCHANGED)
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

; Section descriptions
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "Installs the ${APP_NAME} browser executable, icon, license, and Start Menu shortcuts."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Adds a ${APP_NAME} shortcut to your Desktop."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDefaultBrowser} "Registers ${APP_NAME} as a web browser handler for http and https links in Windows Default Apps."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------------------
; Uninstaller
; ---------------------------------------------------------------------------

Section "Uninstall"
  SetRegView 64

  ; Remove shortcuts
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; Remove installed files
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\mbrowser.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  ; Remove Default Web Browser registry entries cleanly
  DeleteRegKey SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}"
  DeleteRegValue SHCTX "Software\RegisteredApplications" "${APP_NAME}"
  DeleteRegKey SHCTX "Software\Classes\${PROGID}"

  ; Remove Add/Remove Programs entry
  DeleteRegKey SHCTX "${UNINST_KEY}"

  ; Notify Windows Shell of association changes
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

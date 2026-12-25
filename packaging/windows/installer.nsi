; Gunwale Windows Installer (NSIS 3.x + MUI2 + MultiUser)
;
; Build from repo root:
;   makensis packaging\windows\installer.nsi
; Or with overrides:
;   makensis /DVERSION=1.0.0-beta.2 /DVI_VERSION=1.0.0.0 /DBINARY=target\release\gunwale.exe /DOUTFILE=dist\gunwale-v1.0.0-beta.2-windows-x64-setup.exe packaging\windows\installer.nsi

Unicode True
SetCompressor /SOLID lzma

!define APP_NAME "Gunwale"
!define APP_EXE "gunwale.exe"
!define APP_ID "dev.gunwale.Browser"
!define APP_PUBLISHER "Gunwale Project"
!define APP_URL "https://github.com/Hansolox80/gunwale"
!define APP_DESC "A lightweight, minimalist desktop web browser."
!define PROGID "GunwaleHTML"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef VI_VERSION
  ; Strip pre-release (-beta.2) and build metadata (+meta) suffixes so VIProductVersion
  ; always receives a valid four-part numeric version (e.g. 1.0.0.0).
  !searchparse "${VERSION}-" "" _VI_NO_DASH "-"
  !searchparse "${_VI_NO_DASH}+" "" _VI_BASE "+"
  !define VI_VERSION "${_VI_BASE}.0"
!endif
!ifndef BINARY
  !define BINARY "..\..\target\release\gunwale.exe"
!endif
!ifndef ICON_FILE
  !define ICON_FILE "..\..\assets\icons\gunwale.ico"
!endif
!ifndef LICENSE_FILE
  !define LICENSE_FILE "..\..\LICENSE"
!endif
!ifndef NOTICES_FILE
  !define NOTICES_FILE "..\..\THIRD-PARTY-NOTICES.md"
!endif
!ifndef OUTFILE
  !define OUTFILE "..\..\gunwale-v${VERSION}-windows-x64-setup.exe"
!endif

; MultiUser configuration:
;   - Defaults to CurrentUser (%LOCALAPPDATA%\Programs\Gunwale, no admin required).
;   - Supports AllUsers ($PROGRAMFILES64\Gunwale) when run with elevation or /AllUsers.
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
!include "Sections.nsh"

Var UpdateMode

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
BrandingText "${APP_NAME} ${VERSION}"
ShowInstDetails show
ShowUnInstDetails show

; Modern UI 2 configuration
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"

; Language selector dialog shown at startup (English & Português (Brasil))
!define MUI_LANGDLL_ALLLANGUAGES
!define MUI_LANGDLL_WINDOWTITLE "${APP_NAME} ${VERSION}"
!define MUI_LANGDLL_INFO "Select the installer language / Selecione o idioma do instalador:"

; Localized Welcome & Finish copy
!define MUI_WELCOMEPAGE_TITLE "$(WelcomeTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(WelcomeText)"
!define MUI_FINISHPAGE_TITLE "$(FinishTitle)"
!define MUI_FINISHPAGE_TEXT "$(FinishText)"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION OpenApp
!define MUI_FINISHPAGE_RUN_TEXT "$(FinishRunText)"

; Installer pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
!insertmacro MULTIUSER_PAGE_INSTALLMODE
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; Uninstaller pages
!define MUI_UNCONFIRMPAGE_TEXT_TOP "$(UninstConfirmText)"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; Languages
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "PortugueseBR"

; Version info embedded on the installer executable
VIProductVersion "${VI_VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "${APP_NAME} Installer"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "Copyright (c) 2026 The Gunwale Contributors"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "FileDescription" "Instalador do ${APP_NAME}"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "LegalCopyright" "Copyright (c) 2026 The Gunwale Contributors"

; ---------------------------------------------------------------------------
; Localized Strings (English & Português (Brasil))
; ---------------------------------------------------------------------------

LangString WelcomeTitle ${LANG_ENGLISH} "Welcome to ${APP_NAME} ${VERSION}"
LangString WelcomeTitle ${LANG_PORTUGUESEBR} "Bem-vindo ao ${APP_NAME} ${VERSION}"

LangString WelcomeText ${LANG_ENGLISH} "This wizard will install ${APP_NAME}, a lightweight, minimalist desktop web browser powered by WebView2.$\r$\n$\r$\nChoose whether to install just for you (no administrator privileges required) or for everyone on this computer, then click Next to continue."
LangString WelcomeText ${LANG_PORTUGUESEBR} "Este assistente instalará o ${APP_NAME}, um navegador web leve e minimalista baseado no WebView2.$\r$\n$\r$\nEscolha se deseja instalar apenas para você (sem precisar de privilégios de administrador) ou para todos os usuários deste computador e clique em Avançar."

LangString FinishTitle ${LANG_ENGLISH} "${APP_NAME} is ready"
LangString FinishTitle ${LANG_PORTUGUESEBR} "${APP_NAME} está pronto"

LangString FinishText ${LANG_ENGLISH} "${APP_NAME} ${VERSION} has been installed on your computer.$\r$\n$\r$\nClick Finish to close Setup."
LangString FinishText ${LANG_PORTUGUESEBR} "O ${APP_NAME} ${VERSION} foi instalado no seu computador.$\r$\n$\r$\nClique em Concluir para fechar o instalador."

LangString FinishRunText ${LANG_ENGLISH} "Launch ${APP_NAME}"
LangString FinishRunText ${LANG_PORTUGUESEBR} "Iniciar o ${APP_NAME}"

LangString SecCoreTitle ${LANG_ENGLISH} "${APP_NAME} (required)"
LangString SecCoreTitle ${LANG_PORTUGUESEBR} "${APP_NAME} (obrigatório)"

LangString SecDesktopTitle ${LANG_ENGLISH} "Desktop shortcut"
LangString SecDesktopTitle ${LANG_PORTUGUESEBR} "Atalho na Área de Trabalho"

LangString SecStartMenuTitle ${LANG_ENGLISH} "Start Menu shortcut"
LangString SecStartMenuTitle ${LANG_PORTUGUESEBR} "Atalho no Menu Iniciar"

LangString SecDefaultBrowserTitle ${LANG_ENGLISH} "Register as default browser (http, https, .html, .htm)"
LangString SecDefaultBrowserTitle ${LANG_PORTUGUESEBR} "Registrar como navegador padrão (http, https, .html, .htm)"

LangString DescSecCore ${LANG_ENGLISH} "Installs the ${APP_NAME} browser executable, icon, license, and uninstaller."
LangString DescSecCore ${LANG_PORTUGUESEBR} "Instala o executável do ${APP_NAME}, o ícone, a licença e o desinstalador."

LangString DescSecDesktop ${LANG_ENGLISH} "Creates a ${APP_NAME} shortcut on your Desktop."
LangString DescSecDesktop ${LANG_PORTUGUESEBR} "Cria um atalho do ${APP_NAME} na sua Área de Trabalho."

LangString DescSecStartMenu ${LANG_ENGLISH} "Adds ${APP_NAME} and its uninstaller to the Start Menu."
LangString DescSecStartMenu ${LANG_PORTUGUESEBR} "Adiciona o ${APP_NAME} e o seu desinstalador ao Menu Iniciar."

LangString DescSecDefaultBrowser ${LANG_ENGLISH} "Registers ${APP_NAME} for http, https, .html, and .htm in Windows Default Apps."
LangString DescSecDefaultBrowser ${LANG_PORTUGUESEBR} "Registra o ${APP_NAME} para http, https, .html e .htm nos Aplicativos Padrão do Windows."

LangString ShortUninstallName ${LANG_ENGLISH} "Uninstall ${APP_NAME}"
LangString ShortUninstallName ${LANG_PORTUGUESEBR} "Desinstalar o ${APP_NAME}"

LangString UninstConfirmText ${LANG_ENGLISH} "${APP_NAME} will be removed from the following folder. Your browsing data and bookmarks will be kept unless you choose to remove them."
LangString UninstConfirmText ${LANG_PORTUGUESEBR} "O ${APP_NAME} será removido da pasta abaixo. Seus dados de navegação e favoritos serão mantidos, a menos que você escolha removê-los."

LangString UninstRemoveDataPrompt ${LANG_ENGLISH} "Do you also want to delete your browsing data, bookmarks, and settings?$\r$\n$\r$\nThis will remove:$\r$\n  $APPDATA\Gunwale Project$\r$\n  $LOCALAPPDATA\Gunwale Project$\r$\n$\r$\nSelect No to keep your data for a future reinstall."
LangString UninstRemoveDataPrompt ${LANG_PORTUGUESEBR} "Deseja também excluir seus dados de navegação, favoritos e configurações?$\r$\n$\r$\nIsso removerá:$\r$\n  $APPDATA\Gunwale Project$\r$\n  $LOCALAPPDATA\Gunwale Project$\r$\n$\r$\nSelecione Não para manter seus dados para uma futura reinstalação."

; ---------------------------------------------------------------------------
; Initialization & MultiUser Callbacks
; ---------------------------------------------------------------------------

Function .onInit
  SetRegView 64
  !insertmacro MULTIUSER_INIT
  !insertmacro MUI_LANGDLL_DISPLAY
  Call RollBack
  Call PrepareUpdate
FunctionEnd

Function un.onInit
  SetRegView 64
  !insertmacro MULTIUSER_UNINIT
  ReadRegStr $0 SHCTX "${UNINST_KEY}" "InstallerLanguage"
  ${If} $0 != ""
    StrCpy $LANGUAGE $0
  ${EndIf}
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

Section "$(SecCoreTitle)" SecCore
  SectionIn RO
  SetRegView 64
  SetOutPath "$INSTDIR"

  Call MoveOldProgram
  File "/oname=${APP_EXE}" "${BINARY}"
  ${If} ${Errors}
    ; Not written, or removed by an antivirus in the same moment.
    Call RestoreOldProgram
    SetErrorLevel 4
    Abort
  ${EndIf}
  Call DropOldProgram
  File "/oname=LICENSE" "${LICENSE_FILE}"
  File "/oname=THIRD-PARTY-NOTICES.md" "${NOTICES_FILE}"
  File "/oname=gunwale.ico" "${ICON_FILE}"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Add/Remove Programs registration
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr SHCTX "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr SHCTX "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr SHCTX "${UNINST_KEY}" "URLUpdateInfo" "${APP_URL}/releases"
  WriteRegStr SHCTX "${UNINST_KEY}" "HelpLink" "${APP_URL}/issues"
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\gunwale.ico"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallMode" "$MultiUser.InstallMode"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallerLanguage" "$LANGUAGE"
  WriteRegStr SHCTX "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe" /$MultiUser.InstallMode'
  WriteRegStr SHCTX "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /$MultiUser.InstallMode /S'
  WriteRegDWORD SHCTX "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD SHCTX "${UNINST_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD SHCTX "${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "$(SecDesktopTitle)" SecDesktop
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\gunwale.ico" 0
SectionEnd

Section "$(SecStartMenuTitle)" SecStartMenu
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\gunwale.ico" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\$(ShortUninstallName).lnk" "$INSTDIR\uninstall.exe" "/$MultiUser.InstallMode" "$INSTDIR\gunwale.ico" 0
SectionEnd

Section "$(SecDefaultBrowserTitle)" SecDefaultBrowser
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

  ; RegisteredApplications entry so Windows Default Apps lists Gunwale
  WriteRegStr SHCTX "Software\RegisteredApplications" "${APP_NAME}" "Software\Clients\StartMenuInternet\${APP_NAME}\Capabilities"

  ; ProgID handler for http/https URLs and HTML documents
  WriteRegStr SHCTX "Software\Classes\${PROGID}" "" "${APP_NAME} HTML Document"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "AppUserModelId" "${APP_ID}"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "ApplicationName" "${APP_NAME}"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "ApplicationDescription" "${APP_DESC}"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\Application" "ApplicationIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\${APP_EXE},0"
  WriteRegStr SHCTX "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\${APP_EXE}" "%1"'

  ; OpenWithProgids entries (adds Gunwale to "Open with" without overriding existing defaults)
  WriteRegNone SHCTX "Software\Classes\.htm\OpenWithProgids" "${PROGID}"
  WriteRegNone SHCTX "Software\Classes\.html\OpenWithProgids" "${PROGID}"

  ; Notify Windows Shell of association changes (SHCNE_ASSOCCHANGED)
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

; Windows lets a running program be renamed, but not replaced. The browser that updates itself runs
; this installer from ${APP_EXE}, and it keeps ${APP_EXE}.old to go back to if the new version does
; not start. Exit codes for the browser (update_install.rs): 3 the program is in use, 4 the new one
; was not written. In both cases the old one stays.
Function MoveOldProgram
  ClearErrors
  ${IfNot} ${FileExists} "$INSTDIR\${APP_EXE}"
    Return
  ${EndIf}
  ; An antivirus can hold the file for some seconds.
  StrCpy $2 0
  ${Do}
    ClearErrors
    Delete "$INSTDIR\${APP_EXE}.old"
    ClearErrors
    Rename "$INSTDIR\${APP_EXE}" "$INSTDIR\${APP_EXE}.old"
    ${IfNot} ${Errors}
      Return
    ${EndIf}
    IntOp $2 $2 + 1
    Sleep 250
  ${LoopUntil} $2 >= 40
  ${If} ${Silent}
    SetErrorLevel 3
    Abort
  ${EndIf}
  ; With a window, the installer asks to close the program and try again.
  ClearErrors
FunctionEnd

Function RestoreOldProgram
  ${If} ${FileExists} "$INSTDIR\${APP_EXE}.old"
    Delete "$INSTDIR\${APP_EXE}"
    Rename "$INSTDIR\${APP_EXE}.old" "$INSTDIR\${APP_EXE}"
  ${EndIf}
  ClearErrors
FunctionEnd

; The browser removes the old program at its next start, when it is allowed to. For an installation
; for everyone it is not, so Windows does it at the next start of the computer.
Function DropOldProgram
  ${If} $UpdateMode != "1"
    Delete "$INSTDIR\${APP_EXE}.old"
  ${ElseIf} $MultiUser.InstallMode == "AllUsers"
    Delete /REBOOTOK "$INSTDIR\${APP_EXE}.old"
  ${EndIf}
  ClearErrors
FunctionEnd

; "/S /ROLLBACK=1.0.0": the new version did not start. For an installation for everyone the browser
; needs the installer to put the old one back, and to list that version (1.0.0) again.
Function RollBack
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} "$0" "/ROLLBACK" $1
  ${IfNot} ${Errors}
    ${IfNot} ${FileExists} "$INSTDIR\${APP_EXE}.old"
      SetErrorLevel 4
      Quit
    ${EndIf}
    Call RestoreOldProgram
    ${If} ${FileExists} "$INSTDIR\${APP_EXE}.old"
      SetErrorLevel 3
    ${Else}
      ${GetOptions} "$0" "/ROLLBACK=" $1
      ${IfNot} ${Errors}
        WriteRegStr SHCTX "${UNINST_KEY}" "DisplayVersion" "$1"
      ${EndIf}
      SetErrorLevel 0
    ${EndIf}
    Quit
  ${EndIf}
  ClearErrors
FunctionEnd

; The installer can be running as administrator, and the browser must not be: the Explorer, which
; runs as the person, opens it.
Function OpenApp
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\${APP_EXE}"'
FunctionEnd

; The browser updates itself with "/S /UPDATE": only the program files change. Shortcuts the person
; removed do not come back, the default browser entries stay as they are, and so does the language.
Function PrepareUpdate
  ClearErrors
  ${GetParameters} $0
  ${GetOptions} "$0" "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $UpdateMode "1"
    !insertmacro UnselectSection ${SecDesktop}
    !insertmacro UnselectSection ${SecStartMenu}
    !insertmacro UnselectSection ${SecDefaultBrowser}
    ReadRegStr $1 SHCTX "${UNINST_KEY}" "InstallerLanguage"
    ${If} $1 != ""
      StrCpy $LANGUAGE $1
    ${EndIf}
  ${EndIf}
  ClearErrors
FunctionEnd

; Localized section descriptions
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "$(DescSecCore)"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "$(DescSecDesktop)"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} "$(DescSecStartMenu)"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDefaultBrowser} "$(DescSecDefaultBrowser)"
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
  Delete "$SMPROGRAMS\${APP_NAME}\Desinstalar o ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; Remove installed files
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\${APP_EXE}.old"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  Delete "$INSTDIR\gunwale.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  ; Remove only the Default Web Browser registry keys/values written by this installer
  DeleteRegKey SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}"
  DeleteRegValue SHCTX "Software\RegisteredApplications" "${APP_NAME}"
  DeleteRegKey SHCTX "Software\Classes\${PROGID}"
  DeleteRegValue SHCTX "Software\Classes\.htm\OpenWithProgids" "${PROGID}"
  DeleteRegValue SHCTX "Software\Classes\.html\OpenWithProgids" "${PROGID}"

  ; Remove Add/Remove Programs entry
  DeleteRegKey SHCTX "${UNINST_KEY}"

  ; Optionally remove user data; honor /REMOVE_DATA=1 or /REMOVE_DATA=0 from in-app uninstaller.
  ; Default to interactive prompt (or keep data when silent) when /REMOVE_DATA= is not specified.
  ; Switch shell context to current user so AllUsers uninstalls never target ProgramData.
  SetShellVarContext current
  ClearErrors
  ${un.GetParameters} $0
  ${un.GetOptions} "$0" "/REMOVE_DATA=" $1
  ${If} ${Errors}
    IfSilent restore_context
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(UninstRemoveDataPrompt)" /SD IDNO IDYES remove_userdata IDNO restore_context
  ${ElseIf} $1 == "1"
    Goto remove_userdata
  ${ElseIf} $1 == "0"
    Goto restore_context
  ${Else}
    IfSilent restore_context
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(UninstRemoveDataPrompt)" /SD IDNO IDYES remove_userdata IDNO restore_context
  ${EndIf}
  remove_userdata:
    ; The web engine keeps its files open for a moment after the browser closes, so try for up to
    ; 5 seconds. An empty base folder would point at the root of the drive: never delete then.
    StrCpy $2 0
    ${Do}
      ${If} $APPDATA != ""
        RMDir /r "$APPDATA\Gunwale Project"
      ${EndIf}
      ${If} $LOCALAPPDATA != ""
        RMDir /r "$LOCALAPPDATA\Gunwale Project"
      ${EndIf}
      ${IfNot} ${FileExists} "$APPDATA\Gunwale Project\*.*"
      ${AndIfNot} ${FileExists} "$LOCALAPPDATA\Gunwale Project\*.*"
        ${ExitDo}
      ${EndIf}
      IntOp $2 $2 + 1
      Sleep 500
    ${LoopUntil} $2 >= 10
  restore_context:
    ${If} $MultiUser.InstallMode == "AllUsers"
      SetShellVarContext all
    ${EndIf}

  ; Notify Windows Shell of association changes (SHCNE_ASSOCCHANGED)
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

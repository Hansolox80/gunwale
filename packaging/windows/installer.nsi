; Gunwale Windows Installer (NSIS 3.x + MUI2)
;
; Build from repo root:
;   makensis packaging\windows\installer.nsi
; Or with overrides:
;   makensis /DVERSION=1.0.0-beta.2 /DVI_VERSION=1.0.0.0 /DBINARY=target\release\gunwale.exe /DOUTFILE=dist\gunwale-v1.0.0-beta.2-windows-x64-setup.exe packaging\windows\installer.nsi
; For a test next to a real copy, give it a name, a kind of file and a data folder of its own:
;   /DAPP_NAME="Gunwale Test" /DPROGID=GunwaleTestHTML /DDATA_FOLDER="Gunwale Test Data"
;
; Command line: /S (no windows), /CurrentUser or /AllUsers, /D=<folder> (last), /UPDATE, /ROLLBACK=<version>.
; The uninstaller takes /S, /CurrentUser or /AllUsers, and /REMOVE_DATA=1 or 0.
; Exit codes: 3 the program is in use, 4 the new one was not written, 740 needs administrator rights.

Unicode True
SetCompressor /SOLID lzma

!ifndef APP_NAME
  !define APP_NAME "Gunwale"
!endif
!define APP_EXE "gunwale.exe"
!define APP_ID "dev.gunwale.Browser"
!define APP_PUBLISHER "Gunwale Project"
!define APP_URL "https://github.com/Hansolox80/gunwale"
!define APP_DESC "A lightweight, minimalist desktop web browser."
!ifndef PROGID
  !define PROGID "GunwaleHTML"
!endif
; Both in %APPDATA% and in %LOCALAPPDATA%.
!ifndef DATA_FOLDER
  !define DATA_FOLDER "Gunwale Project"
!endif
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define RUN_APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
; Windows' own code for "the requested operation requires elevation".
!define NEEDS_ADMIN 740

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

; An installation in the person's own folder needs no more rights than the person has, and neither does
; removing it. Only one for everyone on the computer needs an administrator, and only then is Windows
; asked for one (AskForAdmin). "highest" asked every administrator each time, and the browser, which has
; no such rights, could not open the uninstaller at all (error 740).
RequestExecutionLevel user

!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "Sections.nsh"

Var UpdateMode
; Who the installation is for: "CurrentUser" or "AllUsers", as in the registry.
Var Mode
; "1" when this installer started itself again as administrator: what was answered isn't asked again.
Var Raised
; From /D=.
Var GivenFolder
Var JustMe
Var Everyone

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
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfRaised
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfRaised
!insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
Page custom ModePage ModePageLeave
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

LangString ModeTitle ${LANG_ENGLISH} "Who is it for?"
LangString ModeTitle ${LANG_PORTUGUESEBR} "Para quem é?"

LangString ModeSubtitle ${LANG_ENGLISH} "Choose who will be able to use ${APP_NAME} on this computer."
LangString ModeSubtitle ${LANG_PORTUGUESEBR} "Escolha quem vai poder usar o ${APP_NAME} neste computador."

LangString ModeCurrentUser ${LANG_ENGLISH} "Just me (no administrator needed)"
LangString ModeCurrentUser ${LANG_PORTUGUESEBR} "Só eu (não precisa de administrador)"

LangString ModeAllUsers ${LANG_ENGLISH} "Everyone (Windows asks for an administrator)"
LangString ModeAllUsers ${LANG_PORTUGUESEBR} "Todos os usuários (o Windows pede um administrador)"

LangString NeedsAdmin ${LANG_ENGLISH} "Installing for everyone needs an administrator, and Windows did not get the permission.$\r$\n$\r$\nTry again, or choose to install it just for you."
LangString NeedsAdmin ${LANG_PORTUGUESEBR} "Instalar para todos os usuários precisa de um administrador, e o Windows não recebeu a permissão.$\r$\n$\r$\nTente de novo ou escolha instalar só para você."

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

LangString DescSecCore ${LANG_ENGLISH} "Installs the ${APP_NAME} browser executable, icon, license, and uninstaller."
LangString DescSecCore ${LANG_PORTUGUESEBR} "Instala o executável do ${APP_NAME}, o ícone, a licença e o desinstalador."

LangString DescSecDesktop ${LANG_ENGLISH} "Creates a ${APP_NAME} shortcut on your Desktop."
LangString DescSecDesktop ${LANG_PORTUGUESEBR} "Cria um atalho do ${APP_NAME} na sua Área de Trabalho."

LangString DescSecStartMenu ${LANG_ENGLISH} "Adds ${APP_NAME} and its uninstaller to the Start Menu."
LangString DescSecStartMenu ${LANG_PORTUGUESEBR} "Adiciona o ${APP_NAME} e o seu desinstalador ao Menu Iniciar."

LangString ShortUninstallName ${LANG_ENGLISH} "Uninstall ${APP_NAME}"
LangString ShortUninstallName ${LANG_PORTUGUESEBR} "Desinstalar o ${APP_NAME}"

LangString UninstConfirmText ${LANG_ENGLISH} "${APP_NAME} will be removed from the following folder. Your browsing data and bookmarks will be kept unless you choose to remove them."
LangString UninstConfirmText ${LANG_PORTUGUESEBR} "O ${APP_NAME} será removido da pasta abaixo. Seus dados de navegação e favoritos serão mantidos, a menos que você escolha removê-los."

LangString UninstRemoveDataPrompt ${LANG_ENGLISH} "Do you also want to delete your browsing data, bookmarks, and settings?$\r$\n$\r$\nThis will remove:$\r$\n  $APPDATA\${DATA_FOLDER}$\r$\n  $LOCALAPPDATA\${DATA_FOLDER}$\r$\n$\r$\nSelect No to keep your data for a future reinstall."
LangString UninstRemoveDataPrompt ${LANG_PORTUGUESEBR} "Deseja também excluir seus dados de navegação, favoritos e configurações?$\r$\n$\r$\nIsso removerá:$\r$\n  $APPDATA\${DATA_FOLDER}$\r$\n  $LOCALAPPDATA\${DATA_FOLDER}$\r$\n$\r$\nSelecione Não para manter seus dados para uma futura reinstalação."

LangString UninstNeedsAdmin ${LANG_ENGLISH} "${APP_NAME} was installed for everyone on this computer, so only an administrator can remove it. Windows did not get the permission, and nothing was removed."
LangString UninstNeedsAdmin ${LANG_PORTUGUESEBR} "O ${APP_NAME} foi instalado para todos os usuários deste computador, então só um administrador pode removê-lo. O Windows não recebeu a permissão, e nada foi removido."

LangString UninstStillOpen ${LANG_ENGLISH} "${APP_NAME} is still open.$\r$\n$\r$\nClose all of its windows, private ones too, and try again. Nothing was removed yet."
LangString UninstStillOpen ${LANG_PORTUGUESEBR} "O ${APP_NAME} ainda está aberto.$\r$\n$\r$\nFeche todas as janelas dele, inclusive as privadas, e tente de novo. Nada foi removido ainda."

LangString UninstStopped ${LANG_ENGLISH} "${APP_NAME} is open. Nothing was removed."
LangString UninstStopped ${LANG_PORTUGUESEBR} "O ${APP_NAME} está aberto. Nada foi removido."

; ---------------------------------------------------------------------------
; Who the installation is for, and administrator rights
; ---------------------------------------------------------------------------

!macro MODE_FUNCTIONS UN
  ; Shortcuts, registry and folders follow $Mode.
  Function ${UN}UseMode
    ${If} $Mode == "AllUsers"
      SetShellVarContext all
    ${Else}
      StrCpy $Mode "CurrentUser"
      SetShellVarContext current
    ${EndIf}
  FunctionEnd

  ; $0 is "1" when this is for everyone and Windows has given no administrator rights yet.
  Function ${UN}LacksRights
    StrCpy $0 ""
    ${If} $Mode == "AllUsers"
      UserInfo::GetAccountType
      Pop $1
      ${If} $1 != "Admin"
        StrCpy $0 "1"
      ${EndIf}
    ${EndIf}
  FunctionEnd
!macroend
!insertmacro MODE_FUNCTIONS ""
!insertmacro MODE_FUNCTIONS "un."

; The folder of /D=, the one of the copy that is already there, or the usual one.
Function UseFolder
  ${If} $GivenFolder != ""
    StrCpy $INSTDIR $GivenFolder
    Return
  ${EndIf}
  ReadRegStr $INSTDIR SHCTX "${UNINST_KEY}" "InstallLocation"
  ClearErrors
  ${If} $INSTDIR == ""
    ${If} $Mode == "AllUsers"
      StrCpy $INSTDIR "$PROGRAMFILES64\${APP_NAME}"
    ${Else}
      StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${APP_NAME}"
    ${EndIf}
  ${EndIf}
FunctionEnd

; Windows asks for an administrator, and this installer starts again with those rights. After a "no" it
; goes on where it was.
Function AskForAdmin
  StrCpy $1 "/AllUsers /RAISED /LANGUAGE=$LANGUAGE"
  ${If} $GivenFolder != ""
    StrCpy $1 "$1 /D=$GivenFolder"
  ${EndIf}
  ClearErrors
  ExecShell "runas" "$EXEPATH" "$1"
  ${IfNot} ${Errors}
    Quit
  ${EndIf}
  ClearErrors
  MessageBox MB_OK|MB_ICONEXCLAMATION "$(NeedsAdmin)"
FunctionEnd

Function SkipIfRaised
  ${If} $Raised == "1"
    Abort
  ${EndIf}
FunctionEnd

Function ModePage
  Call SkipIfRaised
  !insertmacro MUI_HEADER_TEXT "$(ModeTitle)" "$(ModeSubtitle)"
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateRadioButton} 10u 12u -10u 12u "$(ModeCurrentUser)"
  Pop $JustMe
  ${NSD_CreateRadioButton} 10u 32u -10u 12u "$(ModeAllUsers)"
  Pop $Everyone
  ${If} $Mode == "AllUsers"
    ${NSD_Check} $Everyone
  ${Else}
    ${NSD_Check} $JustMe
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function ModePageLeave
  ${NSD_GetState} $Everyone $0
  ${If} $0 = ${BST_CHECKED}
    StrCpy $Mode "AllUsers"
  ${Else}
    StrCpy $Mode "CurrentUser"
  ${EndIf}
  Call UseMode
  Call UseFolder
  Call LacksRights
  ${If} $0 == "1"
    Call AskForAdmin
    Abort
  ${EndIf}
FunctionEnd

; ---------------------------------------------------------------------------
; Initialization
; ---------------------------------------------------------------------------

Function .onInit
  SetRegView 64
  StrCpy $GivenFolder $INSTDIR
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} "$R0" "/AllUsers" $R1
  ${IfNot} ${Errors}
    StrCpy $Mode "AllUsers"
  ${Else}
    ClearErrors
    ${GetOptions} "$R0" "/CurrentUser" $R1
    ${If} ${Errors}
      ; As the copy that is already there.
      ReadRegStr $R1 HKCU "${UNINST_KEY}" "InstallMode"
      ReadRegStr $R2 HKLM "${UNINST_KEY}" "InstallMode"
      ${If} $R1 == ""
      ${AndIf} $R2 != ""
        StrCpy $Mode "AllUsers"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Call UseMode
  Call UseFolder
  ClearErrors
  ${GetOptions} "$R0" "/RAISED" $R1
  ${IfNot} ${Errors}
    StrCpy $Raised "1"
  ${EndIf}

  Call LacksRights
  ${If} $0 == "1"
    ${If} ${Silent}
      SetErrorLevel ${NEEDS_ADMIN}
      Quit
    ${EndIf}
    StrCpy $Raised ""
  ${EndIf}

  ClearErrors
  ${GetOptions} "$R0" "/LANGUAGE=" $R1
  ${If} ${Errors}
    !insertmacro MUI_LANGDLL_DISPLAY
  ${Else}
    StrCpy $LANGUAGE $R1
  ${EndIf}
  Call RollBack
  Call PrepareUpdate
FunctionEnd

Function un.onInit
  SetRegView 64
  ${un.GetParameters} $R0
  ClearErrors
  ${un.GetOptions} "$R0" "/REST" $R1
  ${IfNot} ${Errors}
    SetOutPath "$TEMP"
    Call un.RemoveFolder
    Quit
  ${EndIf}
  ClearErrors
  ${un.GetOptions} "$R0" "/AllUsers" $R1
  ${IfNot} ${Errors}
    StrCpy $Mode "AllUsers"
  ${Else}
    ClearErrors
    ${un.GetOptions} "$R0" "/CurrentUser" $R1
    ${If} ${Errors}
      ; Opened by hand: this folder is in one of the two lists.
      ReadRegStr $R1 HKLM "${UNINST_KEY}" "InstallLocation"
      ${If} $R1 == $INSTDIR
        StrCpy $Mode "AllUsers"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Call un.UseMode
  ReadRegStr $0 SHCTX "${UNINST_KEY}" "InstallerLanguage"
  ${If} $0 != ""
    StrCpy $LANGUAGE $0
  ${EndIf}

  Call un.LacksRights
  ${If} $0 == "1"
    ${If} ${Silent}
      SetErrorLevel ${NEEDS_ADMIN}
      Quit
    ${EndIf}
    ; The administrator can be somebody else, so the data is not theirs to erase: this copy of the
    ; uninstaller, which runs as the person, does that afterwards.
    ; This copy ($EXEPATH) lies in the temporary folder of the person, who could put another program in
    ; its place while the question of Windows is open. The one that gets the rights is the one that was
    ; installed, in the folder that an administrator wrote to the registry.
    ReadRegStr $R1 HKLM "${UNINST_KEY}" "InstallLocation"
    ClearErrors
    ${If} $R1 == $INSTDIR
    ${AndIf} ${FileExists} "$INSTDIR\uninstall.exe"
      ExecShellWait "runas" "$INSTDIR\uninstall.exe" "/AllUsers /REMOVE_DATA=0 /RAISED _?=$INSTDIR"
    ${Else}
      SetErrors
    ${EndIf}
    ${If} ${Errors}
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(UninstNeedsAdmin)"
    ${ElseIfNot} ${FileExists} "$INSTDIR\${APP_EXE}"
      Call un.ForgetStart
      Call un.RemoveData
    ${EndIf}
    Quit
  ${EndIf}
  ClearErrors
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
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallMode" "$Mode"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallerLanguage" "$LANGUAGE"
  WriteRegStr SHCTX "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe" /$Mode'
  WriteRegStr SHCTX "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /$Mode /S'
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
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\$(ShortUninstallName).lnk" "$INSTDIR\uninstall.exe" "/$Mode" "$INSTDIR\gunwale.ico" 0
SectionEnd

; Windows lists the program among the browsers that a person can choose. That changes no choice, and
; without it there is none to make: it was an option once, and who had left it out never found the browser
; in the settings of Windows again. So an update writes it too.
Section "-Browser"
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
  WriteRegStr SHCTX "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\${APP_EXE}" -- "%1"'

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
  ${ElseIf} $Mode == "AllUsers"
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
; removed do not come back, and the language stays.
Function PrepareUpdate
  ClearErrors
  ${GetParameters} $0
  ${GetOptions} "$0" "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $UpdateMode "1"
    !insertmacro UnselectSection ${SecDesktop}
    !insertmacro UnselectSection ${SecStartMenu}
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
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------------------
; Uninstaller
; ---------------------------------------------------------------------------

; The program goes first: while it is open Windows keeps its file, and then everything else stays too, so
; that the person can try again. The browser that opens this uninstaller is closing at this moment.
Function un.RemoveProgram
  StrCpy $3 4
  ${un.GetParameters} $0
  ClearErrors
  ${un.GetOptions} "$0" "/REMOVE_DATA=" $1
  ${IfNot} ${Errors}
  ${OrIf} ${Silent}
    StrCpy $3 60
  ${EndIf}
  ${Do}
    StrCpy $2 0
    ${Do}
      ClearErrors
      Delete "$INSTDIR\${APP_EXE}"
      ${IfNot} ${FileExists} "$INSTDIR\${APP_EXE}"
        ClearErrors
        Return
      ${EndIf}
      IntOp $2 $2 + 1
      Sleep 250
    ${LoopUntil} $2 >= $3
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(UninstStillOpen)" /SD IDCANCEL IDRETRY again
    SetErrorLevel 3
    Abort "$(UninstStopped)"
    again:
  ${Loop}
FunctionEnd

; "Start with Windows" of this copy and this person, not of another one.
Function un.ForgetStart
  ReadRegStr $0 HKCU "${RUN_KEY}" "${APP_NAME}"
  StrCpy $1 '"$INSTDIR\${APP_EXE}"'
  StrLen $2 $1
  StrCpy $0 $0 $2
  ${If} $0 == $1
    DeleteRegValue HKCU "${RUN_KEY}" "${APP_NAME}"
    DeleteRegValue HKCU "${RUN_APPROVED_KEY}" "${APP_NAME}"
  ${EndIf}
FunctionEnd

; /REMOVE_DATA=1 or 0 from the browser, where it was answered already. Without it this asks, and with
; /S the data stays.
Function un.RemoveData
  ${un.GetParameters} $0
  ClearErrors
  ${un.GetOptions} "$0" "/REMOVE_DATA=" $1
  ${If} $1 == "0"
    Return
  ${ElseIf} $1 != "1"
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(UninstRemoveDataPrompt)" /SD IDNO IDYES erase
    Return
    erase:
  ${EndIf}
  ; Of this person, also after an installation for everyone: that would be ProgramData.
  SetShellVarContext current
  ; The web engine keeps its files open for a moment after the browser closes, so try for up to
  ; 5 seconds. An empty base folder would point at the root of the drive: never delete then.
  ; `rd` removes a junction and leaves alone what it leads to. `RMDir /r` goes in and deletes there, and
  ; after an installation for everyone this runs with the rights of an administrator.
  StrCpy $2 0
  ${Do}
    ${If} $APPDATA != ""
      nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rd /s /q "$APPDATA\${DATA_FOLDER}"'
      Pop $3
    ${EndIf}
    ${If} $LOCALAPPDATA != ""
      nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rd /s /q "$LOCALAPPDATA\${DATA_FOLDER}"'
      Pop $3
    ${EndIf}
    ${IfNot} ${FileExists} "$APPDATA\${DATA_FOLDER}\*.*"
    ${AndIfNot} ${FileExists} "$LOCALAPPDATA\${DATA_FOLDER}\*.*"
      ${ExitDo}
    ${EndIf}
    IntOp $2 $2 + 1
    Sleep 500
  ${LoopUntil} $2 >= 10
  Call un.UseMode
FunctionEnd

; The folder goes when nothing else is in it. What the browser had opened can hold it for a moment.
Function un.RemoveFolder
  StrCpy $2 0
  ${Do}
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"
    ${IfNot} ${FileExists} "$INSTDIR\uninstall.exe"
    ${AndIfNot} ${FileExists} "$INSTDIR\*.*"
      ${ExitDo}
    ${EndIf}
    IntOp $2 $2 + 1
    Sleep 250
  ${LoopUntil} $2 >= 12
  ClearErrors
FunctionEnd

; The uninstaller that got administrator rights runs from its own folder and can't remove itself: it keeps
; its file open. So it is started once more when it ends, without `_?=`: that one makes a copy in a
; folder that only administrators can write to (NSIS 3.09 or newer), and the copy removes the rest.
Function un.onUninstSuccess
  ${If} $EXEDIR == $INSTDIR
    Exec '"$INSTDIR\uninstall.exe" /S /REST'
  ${EndIf}
FunctionEnd

Section "Uninstall"
  SetRegView 64
  ; The browser runs in its own folder and so does what it opens. Windows keeps such a folder.
  SetOutPath "$TEMP"
  Call un.RemoveProgram

  ; Remove shortcuts
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Desinstalar o ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; Remove installed files
  Delete "$INSTDIR\${APP_EXE}.old"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  Delete "$INSTDIR\gunwale.ico"
  ${If} $EXEDIR != $INSTDIR
    Call un.RemoveFolder
  ${EndIf}

  ; Remove only the Default Web Browser registry keys/values written by this installer
  DeleteRegKey SHCTX "Software\Clients\StartMenuInternet\${APP_NAME}"
  DeleteRegValue SHCTX "Software\RegisteredApplications" "${APP_NAME}"
  DeleteRegKey SHCTX "Software\Classes\${PROGID}"
  DeleteRegValue SHCTX "Software\Classes\.htm\OpenWithProgids" "${PROGID}"
  DeleteRegValue SHCTX "Software\Classes\.html\OpenWithProgids" "${PROGID}"

  ; Remove Add/Remove Programs entry
  DeleteRegKey SHCTX "${UNINST_KEY}"

  Call un.ForgetStart
  Call un.RemoveData

  ; Notify Windows Shell of association changes (SHCNE_ASSOCCHANGED)
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

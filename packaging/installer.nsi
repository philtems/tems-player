; TeMS Player Windows installer.
; Built with NSIS (MUI2). All user-facing text is English.

!ifndef APP_NAME
  !define APP_NAME "TeMS Player"
!endif
!ifndef APP_ID
  !define APP_ID "tems-player"
!endif
!ifndef APP_VERSION
  !define APP_VERSION "1.0.0"
!endif
!ifndef APP_VERSION_QUAD
  !define APP_VERSION_QUAD "1.0.0.0"
!endif
!ifndef APP_PUBLISHER
  !define APP_PUBLISHER "Philippe TEMESI"
!endif
!ifndef APP_COPYRIGHT
  !define APP_COPYRIGHT "Copyright (c) ${APP_PUBLISHER}"
!endif
!ifndef APP_EXE
  !define APP_EXE "tems-player.exe"
!endif
!ifndef APP_URL
  !define APP_URL "https://github.com/philtems/tems-player"
!endif
!ifndef PAYLOAD_DIR
  !define PAYLOAD_DIR "payload"
!endif
!ifndef OUTFILE
  !define OUTFILE "TeMS-Player-Setup-${APP_VERSION}.exe"
!endif
!ifndef APP_LANGUAGE
  !define APP_LANGUAGE "English"
!endif

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
!define APP_ICON_DEST "tems-player.ico"

!ifdef APP_ICON
  !define MUI_ICON "${APP_ICON}"
  !define MUI_UNICON "${APP_ICON}"
!endif

!include "MUI2.nsh"
!include "LogicLib.nsh"

Name "${APP_NAME}"
Caption "${APP_NAME} ${APP_VERSION}"
BrandingText "${APP_NAME} ${APP_VERSION}"
OutFile "${OUTFILE}"
Unicode True
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
ShowInstDetails show
ShowUnInstDetails show
SetCompressor /SOLID lzma

VIProductVersion "${APP_VERSION_QUAD}"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey "FileDescription" "${APP_NAME} installer"
VIAddVersionKey "FileVersion" "${APP_VERSION_QUAD}"
VIAddVersionKey "LegalCopyright" "${APP_COPYRIGHT}"

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "${APP_LANGUAGE}"

Function .onInit
  SetShellVarContext current
FunctionEnd

Function un.onInit
  SetShellVarContext current
FunctionEnd

Section "Application files" SEC_APP
  SectionIn RO
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  File /r "${PAYLOAD_DIR}/*"
!ifdef APP_ICON
  File "/oname=${APP_ICON_DEST}" "${APP_ICON}"
!endif

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
!ifdef APP_ICON
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_ICON_DEST},0"
!else
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
!endif
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

!ifndef APP_NO_STARTMENU
  Section "Start Menu shortcut" SEC_STARTMENU
!ifdef APP_ICON
    CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_ICON_DEST}" 0
!else
    CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
!endif
  SectionEnd
!endif

Section "Uninstall"
  SetShellVarContext current

!ifndef APP_NO_STARTMENU
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
!endif

  DeleteRegKey HKCU "${UNINST_KEY}"
  RMDir /r "$INSTDIR"
SectionEnd

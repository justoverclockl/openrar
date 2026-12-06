; OpenRar installer for Windows (NSIS 3).
; Build: makensis /DVERSION=1.0.0 /DSRCDIR=..\..\target\release installer\windows\openrar.nsi

Unicode true
!include "MUI2.nsh"
!include "x64.nsh"

!ifndef VERSION
  !define VERSION "1.0.0"
!endif
!ifndef SRCDIR
  !define SRCDIR "..\..\target\release"
!endif
!ifndef OUTFILE
  !define OUTFILE "..\..\dist\OpenRar-${VERSION}-windows-x64-setup.exe"
!endif

!define APP "OpenRar"
!define EXE "openrar.exe"
!define REGKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
!define PROGID "OpenRar.Archive"

Name "${APP}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APP}"
InstallDirRegKey HKLM "Software\${APP}" "InstallDir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
BrandingText "${APP} ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "FileDescription" "${APP} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ICON "..\..\assets\icon.ico"
!define MUI_UNICON "..\..\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\..\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Italian"
!insertmacro MUI_LANGUAGE "English"

LangString L_ADD ${LANG_ITALIAN} "Aggiungi ad archivio… (OpenRar)"
LangString L_ADD ${LANG_ENGLISH} "Add to archive… (OpenRar)"
LangString L_ZIP ${LANG_ITALIAN} "Comprimi in ZIP (OpenRar)"
LangString L_ZIP ${LANG_ENGLISH} "Compress to ZIP (OpenRar)"
LangString L_EXTRACT ${LANG_ITALIAN} "Estrai qui (OpenRar)"
LangString L_EXTRACT ${LANG_ENGLISH} "Extract here (OpenRar)"
LangString L_TYPE ${LANG_ITALIAN} "Archivio OpenRar"
LangString L_TYPE ${LANG_ENGLISH} "OpenRar archive"
LangString L_X64 ${LANG_ITALIAN} "OpenRar richiede Windows a 64 bit."
LangString L_X64 ${LANG_ENGLISH} "OpenRar needs 64-bit Windows."

; Associates one extension with OpenRar, remembering the previous owner.
!macro Assoc EXT
  ReadRegStr $0 HKLM "Software\Classes\.${EXT}" ""
  StrCmp $0 "${PROGID}" +2 0
  WriteRegStr HKLM "Software\Classes\.${EXT}" "OpenRar.Backup" $0
  WriteRegStr HKLM "Software\Classes\.${EXT}" "" "${PROGID}"
  WriteRegStr HKLM "Software\Classes\.${EXT}\OpenWithProgids" "${PROGID}" ""
!macroend

!macro Unassoc EXT
  ReadRegStr $0 HKLM "Software\Classes\.${EXT}" ""
  StrCmp $0 "${PROGID}" 0 +4
  ReadRegStr $1 HKLM "Software\Classes\.${EXT}" "OpenRar.Backup"
  WriteRegStr HKLM "Software\Classes\.${EXT}" "" $1
  DeleteRegValue HKLM "Software\Classes\.${EXT}" "OpenRar.Backup"
  DeleteRegValue HKLM "Software\Classes\.${EXT}\OpenWithProgids" "${PROGID}"
!macroend

; Extract here on archives even when another program owns them
!macro ExtractVerb EXT
  WriteRegStr HKLM "Software\Classes\SystemFileAssociations\.${EXT}\shell\openrar.extract" "" "$(L_EXTRACT)"
  WriteRegStr HKLM "Software\Classes\SystemFileAssociations\.${EXT}\shell\openrar.extract" "Icon" "$INSTDIR\${EXE},0"
  WriteRegStr HKLM "Software\Classes\SystemFileAssociations\.${EXT}\shell\openrar.extract\command" "" '"$INSTDIR\${EXE}" --extract-here "%1"'
!macroend

!macro UnUserVerbs EXT
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.${EXT}\shell\openrar.extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.${EXT}\shell\openrar.open"
!macroend

Section "OpenRar" SecMain
  SectionIn RO
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  File "${SRCDIR}\${EXE}"
  File "..\..\LICENSE"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}"

  WriteRegStr HKLM "Software\${APP}" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "${REGKEY}" "DisplayName" "${APP}"
  WriteRegStr HKLM "${REGKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${REGKEY}" "Publisher" "OpenRar contributors"
  WriteRegStr HKLM "${REGKEY}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKLM "${REGKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${REGKEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKLM "${REGKEY}" "NoModify" 1
  WriteRegDWORD HKLM "${REGKEY}" "NoRepair" 1

  ; "Open with" registration for every archive type
  WriteRegStr HKLM "Software\Classes\Applications\${EXE}\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
  WriteRegStr HKLM "Software\Classes\${PROGID}" "" "$(L_TYPE)"
  WriteRegStr HKLM "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\${EXE},0"
  WriteRegStr HKLM "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
  WriteRegStr HKLM "Software\Classes\${PROGID}\shell\openrar.extract" "" "$(L_EXTRACT)"
  WriteRegStr HKLM "Software\Classes\${PROGID}\shell\openrar.extract" "Icon" "$INSTDIR\${EXE},0"
  WriteRegStr HKLM "Software\Classes\${PROGID}\shell\openrar.extract\command" "" '"$INSTDIR\${EXE}" --extract-here "%1"'
SectionEnd

Section "ZIP, 7Z, RAR, TAR" SecAssoc
  !insertmacro Assoc "zip"
  !insertmacro Assoc "7z"
  !insertmacro Assoc "rar"
  !insertmacro Assoc "tar"
  !insertmacro Assoc "gz"
  !insertmacro Assoc "tgz"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section "Explorer menu" SecMenu
  ; Add to archive (files and folders)
  WriteRegStr HKLM "Software\Classes\*\shell\openrar.add" "" "$(L_ADD)"
  WriteRegStr HKLM "Software\Classes\*\shell\openrar.add" "Icon" "$INSTDIR\${EXE},0"
  WriteRegStr HKLM "Software\Classes\*\shell\openrar.add\command" "" '"$INSTDIR\${EXE}" --add "%1"'
  WriteRegStr HKLM "Software\Classes\Directory\shell\openrar.add" "" "$(L_ADD)"
  WriteRegStr HKLM "Software\Classes\Directory\shell\openrar.add" "Icon" "$INSTDIR\${EXE},0"
  WriteRegStr HKLM "Software\Classes\Directory\shell\openrar.add\command" "" '"$INSTDIR\${EXE}" --add "%1"'
  ; Compress to ZIP in one click (files and folders)
  WriteRegStr HKLM "Software\Classes\*\shell\openrar.zip" "" "$(L_ZIP)"
  WriteRegStr HKLM "Software\Classes\*\shell\openrar.zip" "Icon" "$INSTDIR\${EXE},0"
  WriteRegStr HKLM "Software\Classes\*\shell\openrar.zip\command" "" '"$INSTDIR\${EXE}" --zip "%1"'
  WriteRegStr HKLM "Software\Classes\Directory\shell\openrar.zip" "" "$(L_ZIP)"
  WriteRegStr HKLM "Software\Classes\Directory\shell\openrar.zip" "Icon" "$INSTDIR\${EXE},0"
  WriteRegStr HKLM "Software\Classes\Directory\shell\openrar.zip\command" "" '"$INSTDIR\${EXE}" --zip "%1"'
  ; Extract here on archives even when another program owns them  !insertmacro ExtractVerb "zip"
  !insertmacro ExtractVerb "7z"
  !insertmacro ExtractVerb "rar"
  !insertmacro ExtractVerb "tar"
  !insertmacro ExtractVerb "gz"
  !insertmacro ExtractVerb "tgz"
SectionEnd

Section /o "Desktop" SecDesktop
  SetShellVarContext all
  CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}"
SectionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "$(L_X64)"
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Function un.onInit
  SetRegView 64
FunctionEnd

Section "Uninstall"
  SetShellVarContext all
  !insertmacro Unassoc "zip"
  !insertmacro Unassoc "7z"
  !insertmacro Unassoc "rar"
  !insertmacro Unassoc "tar"
  !insertmacro Unassoc "gz"
  !insertmacro Unassoc "tgz"
  DeleteRegKey HKLM "Software\Classes\${PROGID}"
  DeleteRegKey HKLM "Software\Classes\Applications\${EXE}"
  DeleteRegKey HKLM "Software\Classes\*\shell\openrar.add"
  DeleteRegKey HKLM "Software\Classes\Directory\shell\openrar.add"
  DeleteRegKey HKLM "Software\Classes\*\shell\openrar.zip"
  DeleteRegKey HKLM "Software\Classes\Directory\shell\openrar.zip"
  ; Entries OpenRar added for the user who ran it
  DeleteRegKey HKCU "Software\Classes\*\shell\openrar.add"
  DeleteRegKey HKCU "Software\Classes\*\shell\openrar.zip"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\openrar.add"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\openrar.zip"
  !insertmacro UnUserVerbs "zip"
  !insertmacro UnUserVerbs "7z"
  !insertmacro UnUserVerbs "rar"
  !insertmacro UnUserVerbs "tar"
  !insertmacro UnUserVerbs "gz"
  !insertmacro UnUserVerbs "tgz"
  DeleteRegKey HKLM "Software\Classes\SystemFileAssociations\.zip\shell\openrar.extract"
  DeleteRegKey HKLM "Software\Classes\SystemFileAssociations\.7z\shell\openrar.extract"
  DeleteRegKey HKLM "Software\Classes\SystemFileAssociations\.rar\shell\openrar.extract"
  DeleteRegKey HKLM "Software\Classes\SystemFileAssociations\.tar\shell\openrar.extract"
  DeleteRegKey HKLM "Software\Classes\SystemFileAssociations\.gz\shell\openrar.extract"
  DeleteRegKey HKLM "Software\Classes\SystemFileAssociations\.tgz\shell\openrar.extract"
  DeleteRegKey HKLM "${REGKEY}"
  DeleteRegKey HKLM "Software\${APP}"
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$DESKTOP\${APP}.lnk"
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

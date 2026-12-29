; The Windows installer. Installs for the current user, without administrator rights.
;
;   makensis -DVERSION=<version> -DPAYLOAD=<folder with the programs> -DOUTPUT=<setup.exe> installer.nsi
;
; Options of the finished installer: /S installs silently, and /D=<folder> as the last option,
; without quotes, chooses another folder.
Unicode true
ManifestDPIAware true
ManifestSupportedOS all
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include MUI2.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\BinDiggity"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
; Where Windows keeps a sign-in entry that was switched off in Task Manager.
!define RUN_SWITCH_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
!define WEBVIEW2_KEY "Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define WEBVIEW2_PAGE "https://developer.microsoft.com/microsoft-edge/webview2/"

Name "BinDiggity"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\BinDiggity"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
BrandingText "BinDiggity ${VERSION}"

!searchparse "${VERSION}-" "" NUMBERS "-"
VIProductVersion "${NUMBERS}.0"
VIAddVersionKey ProductName "BinDiggity"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey FileDescription "BinDiggity Setup"
VIAddVersionKey LegalCopyright "GPL-3.0-or-later"

Var DesktopShortcut
Var StartAtSignIn
Var DesktopShortcutBox
Var StartAtSignInBox
Var DataFolder
Var DownloadsParent
Var CacheParent
Var DownloadsBox
Var CacheBox

!define MUI_ICON "BinDiggity.ico"
!define MUI_UNICON "BinDiggity.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "installer.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP_STRETCH AspectFitHeight
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "installer.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP_STRETCH AspectFitHeight
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "Install BinDiggity ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "BinDiggity browses, previews and downloads files from Usenet newsgroups.$\r$\n$\r$\nIt is installed for you only and needs no administrator rights. At the first start it asks where to keep its catalog.$\r$\n$\r$\nBinDiggity is free software under the GNU General Public License, version 3 or later."
!insertmacro MUI_PAGE_WELCOME
Page custom OptionsPage OptionsPageLeave
Page custom StoragePage StorageLeave
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "BinDiggity is installed"
!define MUI_FINISHPAGE_TEXT "You can also open it from the Start menu."
!define MUI_FINISHPAGE_RUN "$INSTDIR\BinDiggity.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open BinDiggity"
!insertmacro MUI_PAGE_FINISH

!define MUI_UNCONFIRMPAGE_TEXT_TOP "This removes the program. Your catalog, downloads and settings are kept."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "BinDiggity is removed"
!define MUI_FINISHPAGE_TEXT "$DataFolder"
!insertmacro MUI_UNPAGE_FINISH
!insertmacro MUI_LANGUAGE English

; Ends BinDiggity if it runs, because Windows does not replace or delete a program in use.
!macro CloseApp un
Function ${un}CloseApp
  StrCpy $1 ""
  ${Do}
    StrCpy $0 ""
    ${For} $2 1 4
      ${Select} $2
        ${Case} 1
          StrCpy $3 "BinDiggity.exe"
        ${Case} 2
          StrCpy $3 "bindiggity-app.exe"
        ${Case} 3
          StrCpy $3 "bindiggity-media-worker.exe"
        ${Case} 4
          StrCpy $3 "ffmpeg.exe"
      ${EndSelect}
      ${If} ${FileExists} "$INSTDIR\$3"
        ClearErrors
        FileOpen $4 "$INSTDIR\$3" a
        ${If} ${Errors}
          StrCpy $0 $3
        ${Else}
          FileClose $4
        ${EndIf}
      ${EndIf}
    ${Next}
    ${If} $0 == ""
      Return
    ${EndIf}
    ${If} $1 == ""
      StrCpy $1 "asked"
      MessageBox MB_OKCANCEL|MB_ICONINFORMATION "BinDiggity is running and has to close first. Crawls and downloads continue at its next start." /SD IDOK IDOK +2
      Abort
      DetailPrint "Closing BinDiggity"
      ExecWait '"$INSTDIR\BinDiggity.exe" --quit'
    ${Else}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$0 in $INSTDIR is still running. Close it, then try again." /SD IDCANCEL IDRETRY +3
      SetErrorLevel 2
      Abort
    ${EndIf}
  ${Loop}
FunctionEnd
!macroend
!insertmacro CloseApp ""
!insertmacro CloseApp "un."

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "BinDiggity needs 64-bit Windows 11." /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}

  ; An update keeps the choices of the installed copy.
  StrCpy $DesktopShortcut 1
  StrCpy $StartAtSignIn 0
  ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  ${If} $0 != ""
  ${AndIfNot} ${FileExists} "$DESKTOP\BinDiggity.lnk"
    StrCpy $DesktopShortcut 0
  ${EndIf}
  ReadRegStr $0 HKCU "${RUN_KEY}" "BinDiggity"
  ${If} $0 != ""
    StrCpy $StartAtSignIn 1
  ${EndIf}

  SetRegView 32
  ReadRegStr $0 HKLM "SOFTWARE\${WEBVIEW2_KEY}" "pv"
  SetRegView lastused
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\${WEBVIEW2_KEY}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    MessageBox MB_YESNO|MB_ICONINFORMATION "BinDiggity shows its window with Microsoft Edge WebView2. It is part of Windows 11, but missing on this PC.$\r$\n$\r$\nOpen Microsoft's download page? You can go on with this installation in the meantime." /SD IDNO IDNO +2
    ExecShell open "${WEBVIEW2_PAGE}"
  ${EndIf}
FunctionEnd

Function OptionsPage
  !insertmacro MUI_HEADER_TEXT "Options" "You can change both later in Windows."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateCheckbox} 0 0 100% 12u "Put a &shortcut on the desktop"
  Pop $DesktopShortcutBox
  ${NSD_SetState} $DesktopShortcutBox $DesktopShortcut
  ${NSD_CreateCheckbox} 0 20u 100% 12u "Start &BinDiggity when I sign in to Windows"
  Pop $StartAtSignInBox
  ${NSD_SetState} $StartAtSignInBox $StartAtSignIn
  ${NSD_CreateLabel} 12u 34u -12u 24u "It starts without a window, as an icon next to the clock, and continues crawls and downloads."
  Pop $0
  nsDialogs::Show
FunctionEnd

Function OptionsPageLeave
  ${NSD_GetState} $DesktopShortcutBox $DesktopShortcut
  ${NSD_GetState} $StartAtSignInBox $StartAtSignIn
FunctionEnd

Function BrowseDownloads
  Pop $0
  nsDialogs::SelectFolderDialog "Choose a parent for BinDiggity Downloads" "$DownloadsParent"
  Pop $0
  ${If} $0 != error
    ${NSD_SetText} $DownloadsBox $0
  ${EndIf}
FunctionEnd

Function BrowseCache
  Pop $0
  nsDialogs::SelectFolderDialog "Choose a parent for BinDiggity Cache" "$CacheParent"
  Pop $0
  ${If} $0 != error
    ${NSD_SetText} $CacheBox $0
  ${EndIf}
FunctionEnd

Function ClearDownloads
  Pop $0
  ${NSD_SetText} $DownloadsBox ""
FunctionEnd

Function ClearCache
  Pop $0
  ${NSD_SetText} $CacheBox ""
FunctionEnd

Function StoragePage
  IfSilent skip
  IfFileExists "$LOCALAPPDATA\BinDiggity\root.json" skip
  IfFileExists "$LOCALAPPDATA\schmoozeNET\root.json" skip
  !insertmacro MUI_HEADER_TEXT "Storage locations" "Leave blank to keep files inside the data folder."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 12u "Downloads folder"
  Pop $0
  ${NSD_CreateText} 0 13u -96u 13u "$DownloadsParent"
  Pop $DownloadsBox
  ; EM_SETREADONLY keeps both arguments limited to folder picker output.
  SendMessage $DownloadsBox 0x00CF 1 0
  ${NSD_CreateButton} -92u 12u 54u 15u "Browse..."
  Pop $0
  ${NSD_OnClick} $0 BrowseDownloads
  ${NSD_CreateButton} -35u 12u 35u 15u "Clear"
  Pop $0
  ${NSD_OnClick} $0 ClearDownloads
  ${NSD_CreateLabel} 0 32u 100% 12u "Cache and thumbnails folder"
  Pop $0
  ${NSD_CreateText} 0 45u -96u 13u "$CacheParent"
  Pop $CacheBox
  SendMessage $CacheBox 0x00CF 1 0
  ${NSD_CreateButton} -92u 44u 54u 15u "Browse..."
  Pop $0
  ${NSD_OnClick} $0 BrowseCache
  ${NSD_CreateButton} -35u 44u 35u 15u "Clear"
  Pop $0
  ${NSD_OnClick} $0 ClearCache
  ${NSD_CreateLabel} 0 66u 100% 24u "BinDiggity creates a dedicated subfolder in each selected folder. Confirm your choices at first start."
  Pop $0
  ${NSD_CreateLabel} 0 94u 100% 46u "Downloads and thumbnails may contain private or sensitive material. Files saved outside your data folder may be readable unless that drive is encrypted too. BinDiggity cannot verify drive encryption."
  Pop $0
  nsDialogs::Show
  Return
  skip:
  Abort
FunctionEnd

Function StorageLeave
  ${NSD_GetText} $DownloadsBox $DownloadsParent
  ${NSD_GetText} $CacheBox $CacheParent
FunctionEnd

Section "BinDiggity" Main
  Call CloseApp
  ; The names of the interface's files change with each version.
  RMDir /r "$INSTDIR\ui"
  RMDir /r "$INSTDIR\third-party"
  SetOutPath "$INSTDIR"
  ClearErrors
  File /r "${PAYLOAD}\*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  ${If} ${Errors}
    MessageBox MB_OK|MB_ICONSTOP "Not every file could be written to $INSTDIR." /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}

  IfSilent storageDone
  IfFileExists "$LOCALAPPDATA\BinDiggity\root.json" storageDone
  IfFileExists "$LOCALAPPDATA\schmoozeNET\root.json" storageDone
  ${If} $DownloadsParent != ""
  ${OrIf} $CacheParent != ""
    ; Only picker output. Double a trailing backslash before a closing quote.
    StrCpy $0 $DownloadsParent 1 -1
    ${If} $0 == "\"
      StrCpy $DownloadsParent "$DownloadsParent\"
    ${EndIf}
    StrCpy $0 $CacheParent 1 -1
    ${If} $0 == "\"
      StrCpy $CacheParent "$CacheParent\"
    ${EndIf}
    ClearErrors
    ExecWait '"$INSTDIR\BinDiggity.exe" --save-pending-storage "$DownloadsParent" "$CacheParent"' $0
    ${If} ${Errors}
    ${OrIf} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "Could not save storage locations. Choose them in Settings after setup." /SD IDOK
    ${EndIf}
  ${EndIf}
  storageDone:
  CreateShortcut "$SMPROGRAMS\BinDiggity.lnk" "$INSTDIR\BinDiggity.exe"
  ${If} $DesktopShortcut == 1
    CreateShortcut "$DESKTOP\BinDiggity.lnk" "$INSTDIR\BinDiggity.exe"
  ${Else}
    Delete "$DESKTOP\BinDiggity.lnk"
  ${EndIf}
  ${If} $StartAtSignIn == 1
    WriteRegStr HKCU "${RUN_KEY}" "BinDiggity" '"$INSTDIR\BinDiggity.exe" --background'
  ${Else}
    DeleteRegValue HKCU "${RUN_KEY}" "BinDiggity"
  ${EndIf}

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "BinDiggity"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\BinDiggity.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "BinDiggity"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  SectionGetSize ${Main} $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0
SectionEnd

; The folder that the user chose at the first start, from the application's own note of it.
Function un.FindDataFolder
  StrCpy $DataFolder "Your catalog, downloads and settings are kept."
  ClearErrors
  FileOpen $0 "$LOCALAPPDATA\BinDiggity\root.json" r
  ${If} ${Errors}
    Return
  ${EndIf}
  ; FileRead does not know UTF-8.
  System::Alloc 4096
  Pop $1
  System::Call 'kernel32::ReadFile(p r0, p r1, i 4095, *i, p 0)'
  System::Call 'kernel32::MultiByteToWideChar(i 65001, i 0, p r1, i -1, w .r2, i ${NSIS_MAX_STRLEN})'
  System::Free $1
  FileClose $0
  ; {"root_path":"\\\\?\\D:\\UsenetData", with every backslash doubled.
  StrCpy $3 $2 14
  ${If} $3 != '{"root_path":"'
    Return
  ${EndIf}
  StrCpy $4 ""
  StrCpy $1 14
  ${Do}
    StrCpy $3 $2 1 $1
    ${If} $3 == '"'
      ${ExitDo}
    ${ElseIf} $3 == ""
      Return
    ${ElseIf} $3 == "\"
      IntOp $1 $1 + 1
    ${EndIf}
    StrCpy $4 "$4$3"
    IntOp $1 $1 + 1
  ${Loop}
  StrCpy $3 $4 4
  ${If} $3 == "\\?\"
    StrCpy $4 $4 "" 4
  ${EndIf}
  StrCpy $DataFolder "Custom downloads and cache folders stay where you placed them. Your catalog and settings are kept in this folder:$\r$\n$\r$\n$4$\r$\n$\r$\nA new installation finds them again. If you don't need them any more, delete the folder yourself."
FunctionEnd

Section "Uninstall"
  Call un.CloseApp
  Call un.FindDataFolder

  ; Only what the installer put there: the data folder may be inside this one.
  RMDir /r "$INSTDIR\ui"
  RMDir /r "$INSTDIR\third-party"
  Delete "$INSTDIR\BinDiggity.exe"
  Delete "$INSTDIR\bindiggity-app.exe"
  Delete "$INSTDIR\bindiggity-media-worker.exe"
  Delete "$INSTDIR\ffmpeg.exe"
  Delete "$INSTDIR\ffprobe.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  SetOutPath "$TEMP"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\BinDiggity.lnk"
  Delete "$DESKTOP\BinDiggity.lnk"
  DeleteRegValue HKCU "${RUN_KEY}" "BinDiggity"
  DeleteRegValue HKCU "${RUN_SWITCH_KEY}" "BinDiggity"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; The sandbox for pictures and videos, crates/desktop/src/worker_windows.rs.
  System::Call 'userenv::DeleteAppContainerProfile(w "BinDiggity.MediaWorker")'
SectionEnd

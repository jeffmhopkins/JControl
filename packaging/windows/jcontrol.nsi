; JControl's Windows installer (M7-2), built with NSIS 3 by build.sh next to this file.
;
; A per-user install with no admin prompt (ADR-0013: unsigned, from GitHub Releases). It
; installs to %LOCALAPPDATA%\Programs\JControl, adds a Start menu entry and an entry under
; Settings > Apps that uninstalls it. It also asks Windows, once, for admin permission to add
; a firewall rule, so other PCs can reach JControl (Firewall below). The installer is a short wizard, as the maintainer chose:
; a welcome page whose button is Install, a progress bar, then a finish page whose "Start
; JControl" box, ticked by default, starts it.
; If a running JControl can't be replaced, a Windows message box says so and the installer
; exits with code 2. The uninstaller shows nothing of its own, since Windows Settings asks
; before it runs it; when a running JControl won't close it exits with code 2 and keeps
; everything.
;
; Defines, passed by build.sh:
;   VERSION     the workspace version, such as 0.1.0 (shown under Settings > Apps)
;   VI_VERSION  the same as four numbers, such as 0.1.0.0 (the file's version resource)
;   BINARY      the release jcontrol.exe to install
;   LICENCES    the folder holding LICENSE-MIT, LICENSE-APACHE, the fonts' OFL texts,
;               AWS-LC.txt, the notice of the TLS library built into the binary, and
;               THIRD-PARTY-NOTICES.txt, those of the Rust crates built into it
;   OUTFILE     where to write the installer
;
; Switches: /S installs with no wizard (for scripts and CI) and then starts JControl;
; /S /NOLAUNCH installs without starting it.
;
; Uninstalling removes the program, its Start menu entry, its Apps entry and the sign-in
; entry M7-1 writes (HKCU Run, value "JControl", and Task Manager's StartupApproved record of
; it). It keeps the settings in
; %APPDATA%\JControl and the pairing secrets in Credential Manager, so a reinstall or an
; upgrade keeps this PC's pairings.
;
;
; Firewall: Windows Firewall drops what other PCs send JControl until a rule allows it, and
; JControl's own first-run alert is easy to miss or cancel, which leaves Block rules behind.
; So, unless a rule named JControl already exists, the installer runs one PowerShell command
; elevated (a UAC prompt): it removes the Block rules for jcontrol.exe and adds an inbound UDP
; allow rule for it on private and domain networks, never public ones. Saying no to the prompt,
; a silent run (/S) and an install path holding a quote skip it, and JControl then relies on
; the first-run alert as before. The uninstaller leaves the rule, since removing it would need
; admin too; a rule for a missing program allows nothing.
; The rule trusts whatever program sits at that path, which this user can write to, so any
; program they run could replace jcontrol.exe and receive what other PCs send it. That is no
; more than the first-run alert's own rule allows, and such a program already runs as them.
; Block rules are cleaned only when the rule is first added: a later Block rule, such as one
; a cancelled alert leaves on a Public network, stays until the user removes it.
;
; Secure-desktop helper (ADR-0030): off unless the user turns it on from This PC, which
; installs a service with a copy of jcontrol.exe in %ProgramFiles%\JControl. The installer
; never adds it. When it is installed already (`sc query JControlSecure` succeeds), the
; installer replaces it with the new version through one UAC prompt (`jcontrol secure
; install`), a silent run (/S, as the updater uses) included, since the old helper refuses
; the new JControl. The uninstaller removes it the same way (`jcontrol secure remove`). Saying
; no leaves it as it was.
;
; Starting JControl: always at the user's normal level. An installer run as administrator,
; from an elevated prompt say, would hand that to JControl, whose local channel then refuses
; every `jcontrol mcp` an agent starts normally. So when the installer is elevated
; (shell32's IsUserAnAdmin), Explorer starts JControl, as the signed-in user, instead.
;
; Licences: only NSIS's zlib stub, its Modern UI 2 pages and its nsExec and System plugins
; (System for GetSize and IsUserAnAdmin) go into the installer, all under the zlib licence,
; which ADR-0011 allows. No bzip2 or LZMA code is linked in.

Unicode true
Target amd64-unicode
SetCompressor /SOLID zlib
ManifestDPIAware true
RequestExecutionLevel user

!macro Require name
  !ifndef ${name}
    !error "${name} is not defined: build this with build.sh."
  !endif
!macroend
!insertmacro Require VERSION
!insertmacro Require VI_VERSION
!insertmacro Require BINARY
!insertmacro Require LICENCES
!insertmacro Require OUTFILE

!include LogicLib.nsh
!include FileFunc.nsh
!include MUI2.nsh

!define APP "JControl"
!define EXE "jcontrol.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define FIREWALL_RULE "JControl"
!define APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

Name "${APP}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
SilentUnInstall silent
ShowInstDetails nevershow
BrandingText "${APP} ${VERSION}"

; The wizard: welcome, progress, finish.
!define MUI_ABORTWARNING
; The installer and uninstaller show the app's own icon, the one built into jcontrol.exe.
!define MUI_ICON "${__FILEDIR__}\jcontrol.ico"
!define MUI_UNICON "${__FILEDIR__}\jcontrol.ico"
!define MUI_WELCOMEPAGE_TITLE "Install ${APP} ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "${APP} shares one mouse, keyboard and clipboard between your PCs.$\r$\n$\r$\nIt installs for your Windows account only, in $INSTDIR. Windows then asks once for admin permission to let your other PCs connect to ${APP} through its firewall. If ${APP} is running, setup closes it first.$\r$\n$\r$\nPress Install to continue."
!define MUI_PAGE_CUSTOMFUNCTION_SHOW WelcomeShow
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "${APP} is installed"
!define MUI_FINISHPAGE_TEXT "Find ${APP} in the Start menu, and in the system tray while it runs. It starts by itself when you sign in to Windows; you can turn that off on its This PC page."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP}"
!define MUI_FINISHPAGE_RUN_FUNCTION StartJControl
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_LANGUAGE "English"

VIProductVersion "${VI_VERSION}"
VIFileVersion "${VI_VERSION}"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP} ${VERSION} installer"
VIAddVersionKey "LegalCopyright" "MIT OR Apache-2.0"

; Ends every running JControl of this user, then waits until its program file can be
; replaced. Leaves $0 at 0 when it can, 1 when it still can't after about five seconds.
!macro CloseJControl un
  Function ${un}CloseJControl
    ReadEnvStr $1 USERNAME
    nsExec::Exec 'taskkill /F /IM ${EXE} /FI "USERNAME eq $1"'
    Pop $2
    StrCpy $0 1
    StrCpy $2 0
    ${Do}
      ${IfNot} ${FileExists} "$INSTDIR\${EXE}"
        StrCpy $0 0
        ${Break}
      ${EndIf}
      ClearErrors
      Delete "$INSTDIR\${EXE}"
      ${IfNot} ${Errors}
        StrCpy $0 0
        ${Break}
      ${EndIf}
      IntOp $2 $2 + 1
      ${If} $2 >= 20
        ${Break}
      ${EndIf}
      Sleep 250
    ${Loop}
  FunctionEnd
!macroend
!insertmacro CloseJControl ""
!insertmacro CloseJControl "un."

; The welcome page is the last before the install starts, so its Next button says Install.
Function WelcomeShow
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:&Install"
FunctionEnd

; Adds the firewall rule (Firewall, above). Not on a silent run, and not when a rule named
; ${FIREWALL_RULE} exists already, so an upgrade doesn't ask again.
Function AllowThroughFirewall
  ${If} ${Silent}
    Return
  ${EndIf}
  ; The path goes inside PowerShell's single quotes, so one holding a quote is left alone.
  StrCpy $1 "$INSTDIR\${EXE}"
  StrLen $2 $1
  StrCpy $3 0
  ${DoWhile} $3 < $2
    StrCpy $4 $1 1 $3
    ${If} $4 == "'"
    ${OrIf} $4 == '"'
      Return
    ${EndIf}
    IntOp $3 $3 + 1
  ${Loop}
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall show rule name="${FIREWALL_RULE}" dir=in'
  Pop $0
  ${If} $0 == 0
    Return
  ${EndIf}
  ; A refused UAC prompt is fine: JControl's first-run alert still offers the same.
  ExecShellWait "runas" "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" "-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command $\"$$p = '$1'; Get-NetFirewallApplicationFilter | Where-Object { $$_.Program -eq $$p } | Get-NetFirewallRule | Where-Object { $$_.Action -eq 'Block' } | Remove-NetFirewallRule; New-NetFirewallRule -DisplayName '${FIREWALL_RULE}' -Direction Inbound -Action Allow -Program $$p -Protocol UDP -Profile Private,Domain | Out-Null$\"" SW_HIDE
FunctionEnd

; Runs `jcontrol secure <verb>` elevated when the helper's service is installed (Secure-desktop
; helper, above). Pass the verb in $R0.
!macro SecureHelper un
  Function ${un}SecureHelper
    nsExec::Exec '"$SYSDIR\sc.exe" query JControlSecure'
    Pop $0
    ${If} $0 == 0
      ExecShellWait "runas" "$INSTDIR\${EXE}" "secure $R0" SW_HIDE
    ${EndIf}
  FunctionEnd
!macroend
!insertmacro SecureHelper ""
!insertmacro SecureHelper "un."

; Starts the installed JControl, never elevated (Starting JControl, above).
Function StartJControl
  System::Call 'shell32::IsUserAnAdmin() i .r0'
  ${If} $0 != 0
    Exec '"$WINDIR\explorer.exe" "$INSTDIR\${EXE}"'
  ${Else}
    Exec '"$INSTDIR\${EXE}"'
  ${EndIf}
FunctionEnd

; A silent run (/S) skips the box and gets only the exit code, so nothing waits on a click.
Function StillRunning
  MessageBox MB_OK|MB_ICONSTOP "JControl is still running, so it couldn't be replaced. Quit JControl from its tray menu, then run this installer again." /SD IDOK
  SetErrorLevel 2
  Quit
FunctionEnd

Section "Install"
  SetShellVarContext current
  Call CloseJControl
  ${If} $0 != 0
    Call StillRunning
  ${EndIf}

  SetOutPath "$INSTDIR"
  File "/oname=${EXE}" "${BINARY}"
  SetOutPath "$INSTDIR\licences"
  File "${LICENCES}\LICENSE-MIT"
  File "${LICENCES}\LICENSE-APACHE"
  File "${LICENCES}\OFL-Figtree.txt"
  File "${LICENCES}\OFL-GeistMono.txt"
  File "${LICENCES}\AWS-LC.txt"
  File "${LICENCES}\THIRD-PARTY-NOTICES.txt"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/jeffmhopkins/JControl"
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $1 $2 $3
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $1

  ; Before the finish page can start JControl, so its first start finds the rule.
  Call AllowThroughFirewall

  ; An installed helper moves to this version too, or it refuses the new JControl.
  StrCpy $R0 "install"
  Call SecureHelper

  ; The wizard starts JControl from its finish page; a silent run starts it here, unless
  ; it was given /NOLAUNCH.
  ${If} ${Silent}
    ${GetParameters} $1
    ClearErrors
    ${GetOptions} $1 "/NOLAUNCH" $2
    ${If} ${Errors}
      Call StartJControl
    ${EndIf}
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Call un.CloseJControl
  ; A JControl that won't close keeps everything, the Apps entry included, so the user can
  ; quit it and uninstall again.
  ${If} $0 != 0
    SetErrorLevel 2
    Quit
  ${EndIf}

  ; The helper's service goes first, while jcontrol.exe is still here to remove it.
  StrCpy $R0 "remove"
  Call un.SecureHelper

  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\licences\LICENSE-MIT"
  Delete "$INSTDIR\licences\LICENSE-APACHE"
  Delete "$INSTDIR\licences\OFL-Figtree.txt"
  Delete "$INSTDIR\licences\OFL-GeistMono.txt"
  Delete "$INSTDIR\licences\AWS-LC.txt"
  Delete "$INSTDIR\licences\THIRD-PARTY-NOTICES.txt"
  RMDir "$INSTDIR\licences"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP}.lnk"
  DeleteRegValue HKCU "${RUN_KEY}" "${APP}"
  DeleteRegValue HKCU "${APPROVED_KEY}" "${APP}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd

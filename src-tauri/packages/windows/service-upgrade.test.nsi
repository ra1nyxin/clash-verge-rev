# Compile with makensis and run service-upgrade.test.exe. No SCM or elevation.
Unicode true
RequestExecutionLevel user
SilentInstall silent
OutFile "service-upgrade.test.exe"
!include LogicLib.nsh
!define MIHOMO_SHA256 "fixture"
!define PRODUCTNAME "Fixture"
!define SERVICE_FIXTURE

Var Registered
Var Running
Var StartType
Var InstallerResult
Var Updated

!macro ReadService
  StrCpy $0 1060
  ${If} $Registered == 1
    StrCpy $0 0
    StrCpy $ServiceStartType $StartType
    StrCpy $ServiceWasRunning $Running
  ${EndIf}
!macroend

!macro InstallService
  StrCpy $0 $InstallerResult
  ${If} $0 == 0
    StrCpy $Updated 1
    StrCpy $Running 1
    StrCpy $StartType 2
  ${EndIf}
!macroend

!macro RestoreStartType
  StrCpy $StartType $ServiceStartType
  StrCpy $0 0
!macroend

!macro StopService
  StrCpy $Running 0
  StrCpy $0 0
!macroend

!include service-upgrade.nsh

!macro Upgrade registered running startType result exitCode
  StrCpy $Registered ${registered}
  StrCpy $Running ${running}
  StrCpy $StartType ${startType}
  StrCpy $InstallerResult ${result}
  StrCpy $Updated 0
  SetErrorLevel 0
  Call RecordVergeService
  Call ReinstallVergeService
  GetErrorLevel $0
  ${If} $0 != ${exitCode}
  ${OrIf} $Running != ${running}
  ${OrIf} $StartType != ${startType}
    SetErrorLevel 10
    Quit
  ${EndIf}
  ${If} ${result} == 0
  ${AndIf} $Updated != ${registered}
    SetErrorLevel 11
    Quit
  ${EndIf}
!macroend

Section
  !insertmacro Upgrade 0 0 0 0 0
  !insertmacro Upgrade 1 1 2 0 0
  !insertmacro Upgrade 1 0 3 0 0
  !insertmacro Upgrade 1 0 4 0 0
  !insertmacro Upgrade 1 0 3 5 2
  SetErrorLevel 0
SectionEnd

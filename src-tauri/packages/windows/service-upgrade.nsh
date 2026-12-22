; v2.8.2 installs an administrator-approved copy and starts the service.
; Capture both SCM settings before a legacy uninstaller can remove it.
Var ServiceExisted
Var ServiceStartType
Var ServiceWasRunning
Var ServiceResult

!ifndef SERVICE_FIXTURE
  !include "${__FILEDIR__}\..\..\sidecar\core-hashes.nsh"

  !macro ReadService
    SimpleSC::ExistsService "clash_verge_service"
    Pop $0
    ${If} $0 == 0
      SimpleSC::GetServiceStartType "clash_verge_service"
      Pop $0
      Pop $ServiceStartType
      ${If} $0 == 0
        SimpleSC::ServiceIsRunning "clash_verge_service"
        Pop $0
        Pop $ServiceWasRunning
      ${EndIf}
    ${Else}
      ; SimpleSC can return a generic failure for an absent service.
      ClearErrors
      ReadRegDWORD $1 HKLM "SYSTEM\CurrentControlSet\Services\clash_verge_service" "Start"
      ${If} ${Errors}
        ClearErrors
        StrCpy $0 1060
      ${EndIf}
    ${EndIf}
  !macroend

  !macro InstallService
    nsExec::ExecToLog '"$INSTDIR\resources\clash-verge-service-install.exe" --install-service --install-core "$INSTDIR\verge-mihomo.exe" --sha256 "${MIHOMO_SHA256}"'
    Pop $0
  !macroend

  !macro RestoreStartType
    SimpleSC::SetServiceStartType "clash_verge_service" $ServiceStartType
    Pop $0
  !macroend

  !macro ResumeService
    SimpleSC::ServiceIsRunning "clash_verge_service"
    Pop $0
    Pop $1
    ${If} $0 == 0
    ${AndIf} $1 == 0
      SimpleSC::StartService "clash_verge_service" "" 30
      Pop $0
    ${EndIf}
  !macroend

  !macro StopService
    SimpleSC::StopService "clash_verge_service" 1 30
    Pop $0
  !macroend
!endif

Function RecordVergeService
  StrCpy $ServiceExisted 0
  !insertmacro ReadService
  ${If} $0 == 0
    StrCpy $ServiceExisted 1
  ${ElseIf} $0 != 1060
    MessageBox MB_OK|MB_ICONSTOP "Cannot determine Clash Verge service status ($0). Retry installation as administrator." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
FunctionEnd

Function ReinstallVergeService
  ${If} $ServiceExisted != 1
    Return
  ${EndIf}
  !insertmacro InstallService
  StrCpy $ServiceResult $0
  ${If} $ServiceStartType != 2
    !insertmacro RestoreStartType
    ${If} $ServiceResult == 0
      StrCpy $ServiceResult $0
    ${EndIf}
  ${EndIf}
  ; The installer can fail after stopping the previous service. Keep its
  ; original error even if recovery also fails.
  ${If} $ServiceWasRunning == 1
  ${AndIf} $ServiceResult != 0
    !insertmacro ResumeService
    ${IfThen} $0 != 0 ${|} DetailPrint "Could not resume Clash Verge service ($0)" ${|}
  ${EndIf}
  ${If} $ServiceWasRunning == 0
    !insertmacro StopService
    ${If} $ServiceResult == 0
      StrCpy $ServiceResult $0
    ${EndIf}
  ${EndIf}
  ${If} $ServiceResult != 0
    DetailPrint "Clash Verge service upgrade failed ($ServiceResult)"
    ${If} $LANGUAGE == 2052
      MessageBox MB_OK|MB_ICONEXCLAMATION "Clash Verge 服务恢复失败（错误码 $ServiceResult）。请打开 Clash Verge，重新安装服务以恢复服务模式。" /SD IDOK
    ${ElseIf} $LANGUAGE == 1049
      MessageBox MB_OK|MB_ICONEXCLAMATION "Службу Clash Verge не удалось восстановить ($ServiceResult). Откройте Clash Verge и переустановите службу." /SD IDOK
    ${Else}
      MessageBox MB_OK|MB_ICONEXCLAMATION "Could not restore the Clash Verge service ($ServiceResult). Open Clash Verge and reinstall the service to restore service mode." /SD IDOK
    ${EndIf}
    SetErrorLevel 2
  ${EndIf}
FunctionEnd

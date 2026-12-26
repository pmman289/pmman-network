; Shared hooks for clean installs. Existing WireGuard installations are never
; hidden or reconfigured. The pinned MSI supports DO_NOT_LAUNCH directly.
!include LogicLib.nsh

!macro PMMAN_REQUIRE_RUNTIME message
    MessageBox MB_ICONSTOP|MB_OK "${message}" /SD IDOK
    SetErrorLevel 1
    Abort
!macroend

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Checking Microsoft Edge WebView2 Runtime..."
  ClearErrors
  StrCpy $0 1
  ExecWait '"$INSTDIR\pmman-client.exe" --check-webview2' $0
  ${If} $0 != 0
    !ifdef PMMAN_REQUIRE_SYSTEM_WEBVIEW
      !insertmacro PMMAN_REQUIRE_RUNTIME "此安装包需要已安装的 Microsoft Edge WebView2 Runtime。"
    !else
      DetailPrint "Installing the bundled WebView2 Runtime..."
      ClearErrors
      ExecWait '"$INSTDIR\runtime\MicrosoftEdgeWebView2RuntimeInstallerX64.exe" /silent /install' $0
      DetailPrint "WebView2 installer returned $0"
      StrCpy $R8 15
webview_retry:
      StrCpy $0 1
      ExecWait '"$INSTDIR\pmman-client.exe" --check-webview2' $0
      ${If} $0 != 0
        IntOp $R8 $R8 - 1
        ${If} $R8 == 0
          !insertmacro PMMAN_REQUIRE_RUNTIME "WebView2 Runtime 未能加载，请重启后重试安装。"
        ${EndIf}
        Sleep 1000
        Goto webview_retry
      ${EndIf}
    !endif
  ${EndIf}

  DetailPrint "Checking WireGuard for Windows..."
  IfFileExists "$PROGRAMFILES64\WireGuard\wg.exe" 0 wireguard_check_32
  IfFileExists "$PROGRAMFILES64\WireGuard\wireguard.exe" wireguard_ready wireguard_partial
wireguard_check_32:
  IfFileExists "$PROGRAMFILES\WireGuard\wg.exe" 0 wireguard_install
  IfFileExists "$PROGRAMFILES\WireGuard\wireguard.exe" wireguard_ready wireguard_partial
wireguard_partial:
  !insertmacro PMMAN_REQUIRE_RUNTIME "发现不完整的 WireGuard for Windows 安装，请先修复该运行时。"
wireguard_install:
  IfFileExists "$PROGRAMFILES64\WireGuard\wireguard.exe" wireguard_partial 0
  IfFileExists "$PROGRAMFILES\WireGuard\wireguard.exe" wireguard_partial 0
  StrCpy $R9 0
  IfFileExists "$SMPROGRAMS\WireGuard.lnk" 0 +2
  StrCpy $R9 1
  ClearErrors
  StrCpy $0 1
  ExecWait '"$SYSDIR\msiexec.exe" /i "$INSTDIR\runtime\wireguard-amd64-0.5.3.msi" /qn /norestart DO_NOT_LAUNCH=1 ARPSYSTEMCOMPONENT=1' $0
  ${If} $0 == 3010
    SetRebootFlag true
  ${ElseIf} $0 != 0
    !insertmacro PMMAN_REQUIRE_RUNTIME "WireGuard 安装失败（代码 $0），请检查系统安装日志。"
  ${EndIf}
  IfFileExists "$PROGRAMFILES64\WireGuard\wg.exe" 0 wireguard_partial
  IfFileExists "$PROGRAMFILES64\WireGuard\wireguard.exe" 0 wireguard_partial
  ; Remove only the new shortcut created by this specific MSI. Keep the
  ; registered product and its repair/uninstall information intact.
  ${If} $R9 == 0
    Delete "$SMPROGRAMS\WireGuard.lnk"
  ${EndIf}

wireguard_ready:
  ExecWait '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="Pmman Network P2P" program="$INSTDIR\pmman-network-service.exe"' $0
  StrCpy $0 1
  ExecWait '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="Pmman Network P2P" dir=in action=allow protocol=UDP program="$INSTDIR\pmman-network-service.exe" profile=private,public' $0
  ${If} $0 != 0
    !insertmacro PMMAN_REQUIRE_RUNTIME "Pmman Network P2P 防火墙规则配置失败，请检查本机策略。"
  ${EndIf}
  Delete "$INSTDIR\runtime\wireguard-amd64-0.5.3.msi"
  !ifndef PMMAN_REQUIRE_SYSTEM_WEBVIEW
    Delete "$INSTDIR\runtime\MicrosoftEdgeWebView2RuntimeInstallerX64.exe"
  !endif
  RMDir "$INSTDIR\runtime"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ExecWait '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="Pmman Network P2P" program="$INSTDIR\pmman-network-service.exe"' $0
!macroend

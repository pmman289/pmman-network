; WireGuard is embedded. The system WebView2 loader must already work.
VIAddVersionKey "PmmanPackageRole" "system-webview"
!define PMMAN_REQUIRE_SYSTEM_WEBVIEW
!include "${__FILEDIR__}\runtime-hooks.nsh"

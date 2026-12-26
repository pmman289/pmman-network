# Windows 客户端更新

首次安装使用[完整安装器](../README.md#从源码构建)。轻量更新包只支持已安装 WireGuard 与 WebView2 的 Windows x64 环境。更新会断开连接并重启界面，用户需重新连接。保留原主控配置、当前用户的 DPAPI 登录文件、P2P 偏好和本地诊断。旧登录记录缺少主控来源或稳定用户 ID 时要求手动登录一次。

## 版本与信任关系

`package.json`、`client-core`、`service`、`src-tauri` 和两个 Tauri 配置中的产品版本保持一致。`protocol` 是独立版本的共享库。`-Version` 通过编译变量同时设置 UI、服务、更新健康检查和 NSIS 的本次产品版本，不编辑源码配置。正式制品使用新的 SemVer，不复用已发出的版本号或用构建元数据规避版本比较。

主控与客户端编译时嵌入相同的 `config/client-update-public-key.txt`。首次建立独立发行体系、部署私钥与操作凭据见[发布流程](RELEASES.md#客户端更新签名与凭据)。已有用户只能接受原信任链批准的更新。私钥遗失或泄漏需按组织应急流程重新分发可信安装器。把主控换成一把新密钥不会更新旧客户端的信任关系。

| 阶段 | 核验与结果 |
| --- | --- |
| 构建 | PowerShell 7、MSVC x64、静态 CRT、Tauri 生产协议。`dist/index.html` 的 JS 与 CSS 路径必须出现在实际可执行文件中，拒绝开发服务器地址和过期构建记录 |
| 管理员上传 | 主控限制 64 MiB，读取 Windows PE、产品名、用途、版本资源、NSIS 结构及 CRC。管理员审核产物来源并保留 SHA-256。这些格式检查不能证明 Windows 代码签名 |
| 主控发布 | 用 Ed25519 对规范化 JSON 签名。每个渠道保存历史版本和当前指针，当前为可用的最高版本。编辑和删除使用原签名作为条件，过期条件返回 412。最后一个版本受保护 |
| 查询和下载 | 后台服务通过主控 HTTPS 匿名访问，禁止把用户令牌交给下载目标。先验证清单，再流式校验长度和 SHA-256，下载预算 300 秒。安装前 UI 和独立更新器各自重验 |
| 安装 | 关闭本次隧道与自有后台进程，等待旧主程序退出，备份后调用轻量 NSIS。新版本须通过页面资源、WebView2 加载器和版本相同的 IPC 探针，随后发起正常重启 |

签名覆盖 `product`、`channel`、`platform`、`arch`、`version`、`minSupportedVersion`、`mandatoryAfter`、`installerFile`、`size`、`sha256`、`publishedAt` 和 `releaseNotes`。仅移除 `signature` 后按字典序紧凑编码，拒绝未知字段、越界文件和错误渠道。具体向量与实现见 [Rust 契约](../protocol/src/release.rs) 和 [发布工具测试](../scripts/qa/client-release.test.mjs)。

## 包用途

从 `0.2.0-alpha` 开始，安装器 PE 版本资源的 `PmmanPackageRole` 区分 `full`、`system-webview`、`update`。构建时分别检查用途。只有 `update` 可签发。管理端在重命名之前读取本地文件头，CLI 和主控独立复核，标准 `*-setup.exe` 文件名也会被拒绝。早期有效轻量包可能没有用途标记，早于切换版本时兼容此格式。对于这些旧包，仅靠角色无法识别被改名的首装包，必须核对可信构建记录和 SHA-256。用途字段不是发布者签名。

## 构建及发布准备

仓库根目录完成锁定依赖安装后执行。示例只构建并检查本地文件，不上传、不调用线上 API。

```powershell
$Version = '0.2.0-alpha'
./scripts/build-client-update.ps1 -Version $Version
$File = "./artifacts/client-updates/Pmman-Network-$Version-x64-update.exe"
./scripts/publish-client-update-txgz.ps1 -Version $Version -Channel beta -ArtifactPath $File -DryRun
```

正式发布前先在隔离来宾验证新装、升级和恢复路径。授权管理员可通过管理端「客户端版本」或发布脚本操作。`stable` 与 `beta` 分别发布。设置最低支持版本和带时区的生效时间前，核对当前用户覆盖范围。客户端只在**当前版本低于最低支持版本，且强制日期已到**时将已知策略标为强制。检查另一渠道不能清除已知限制。失败的查询不能授权执行安装包。强制更新不妨碍断开、重试清理和退出。

公开读取渠道使用 `GET /v1/client/releases/{channel}/latest?platform=windows&arch=x64`，下载为 `GET /v1/client/releases/{channel}/{version}/download`。管理员接口位于 `/v1/admin/client-releases/{channel}`。重复发布、非当前版本和最后一个版本的删除有独立处理。下架版本不会让已安装用户降级，需要修复时发布更高版本。

## 受控安装与恢复

1. 界面通过 `check_update`、`download_update` 发起异步任务。后台以 `checking`、`available`、`current`、`downloading`、`ready` 或 `error` 返回状态。只有完整校验通过的 `ready` 可以安装。
2. 每次下载的私有目录为 `%ProgramData%\PMMan\updates\<version>\<channel>-<UUIDv4>\`，同时保存 `manifest.json` 与 `ready.exe`。旧的 `<version>\ready.exe` 目录只接受 stable 清单。拒绝目录穿越、重解析点和清单与文件不一致。Windows 验证期间保持文件与父目录句柄，防止替换。
3. 复制当前更新器，退出前先验证更新包，再要求后台完成清理。备份记录包括主程序、服务、现有卸载程序和已有 `pmman-client.json`。安装器使用 `/S /UPDATE` 和完整安装目录，安装成功后恢复原配置。
4. 安装器最多等待 180 秒。超时后再等 60 秒确认进程状态。进程仍可能写文件时，保留现场并记为 `recovery_pending`，不得覆盖正在写入的目录。只对确认已退出的失败安装执行文件恢复。
5. 版本匹配、内嵌页面资源完整、WebView2 可加载、只读服务探针返回同版本方能生成 `healthy.json`。探针不登录、不开隧道、不变更防火墙。该标志不证明窗口已渲染或公网可连接，应另在来宾操作 UI 验证。
6. 更新目录中的 `result.json` 记录备份目录名和 `installing`、`complete`、`rolling_back`、`rolled_back`、`rollback_failed` 或 `recovery_pending`。失败另查 `%LOCALAPPDATA%\Pmman Network\update.log`。回滚校验备份摘要，最后替换主程序，恢复失败不启动混合版本。它只覆盖备份的应用文件，不能恢复全部注册表、驱动、运行时或系统状态。需要人工恢复时先确认安装进程已经停止，保留备份和诊断，再从已核验的原版本整包修复。

## 验收

- `node --test scripts/qa/client-release.test.mjs scripts/qa/release-keys.test.mjs` 使用临时密钥校验签名、来源、发布冲突和恢复行为。
- 本机 `ssh wsl` 中使用 [isolated_release.py](../scripts/qa/isolated_release.py) 对两个真实轻量包及临时签名主控执行上传、下载、并发编辑、拒绝篡改和条件回退。该脚本把安装包当作文件处理。
- 真实安装需由 Hyper-V SYSTEM broker 提交规范安装包，在断网、已提权的隔离 Windows 来宾内使用 [升级验收脚本](../scripts/updates/hyperv-update-acceptance.ps1)。提供原安装器、更新包、真实签名清单和全新的 `-OutFile` 路径，旧 stable 目录另测 `-LegacyLayout`。检查结果中的 `passed`，并实际检查 WebView 页面、重启与旧配置。
- 联网来宾使用 [verify-client-update.ps1](../scripts/verify-client-update.ps1) 单独验收经授权的 HTTPS 测试主控。需 `-PublicAcceptance`、显式 `-Master` 测试主控、对应服务产物和版本。`-ExpectCurrent` 测试已是最新版的分支。不可在开发物理机执行这些被测脚本。记录本轮结果与限制，不能复用旧版本验收结论。

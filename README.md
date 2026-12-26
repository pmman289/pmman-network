# Pmman Network

Pmman Network 用于给受邀用户分配可回收的双栈地址，并通过 WireGuard 访问组织的内网。管理员在浏览器中管理用户、节点、接入入口、路由、端口转发和版本，用户在 Windows 客户端中选择接入方式、查看真实连接状态和上报诊断。

| 角色 | 从这里开始 |
| --- | --- |
| 首次部署 | [干净环境安装主控与 PostgreSQL](docs/DEPLOYMENT.md) · [接入第一台 Linux 节点](docs/NODE-ONBOARDING.md) |
| 网络用户 | 获取管理员分发的全量 Windows x64 安装包和邀请码，注册或登录，选择入口和获授权的网络模式，点击“连接内网” |
| 运维 | [升级和发布](docs/RELEASES.md) · [旧数据迁移](docs/DATABASE-POSTGRES.md) · [备份与恢复演练](docs/BACKUP-RESTORE.md) |
| 开发 | [架构](docs/ARCHITECTURE.md) · [管理端](docs/ADMIN-DEVELOPMENT.md) · [Windows 客户端](docs/CLIENT-DEVELOPMENT.md) · [持续集成](docs/CI.md) |

本地候选版、实测结果、产物摘要及未覆盖项目见[本次交付报告](.agent/DELIVERY.md)。

## 工作方式

- 单实例 Rust 主控负责账户、会话、邀请码、授权、设备租约、节点期望状态、签名发布和审计。管理端位于 `/admin/`，独立邀请注册页位于 `/register`。
- Linux 节点只用绑定自身 ID 的凭据主动访问主控。每个节点独占 WireGuard 接口，可配置回程路由表。节点没有 HTTP 管理端口，也不接收用户令牌。一个物理节点可提供多个地域、地址及探测方式不同的[接入入口](docs/NODE-ACCESS-ENTRIES.md)。
- Windows 端通过受限命名管道控制本次启动的后台服务。登录和所有账户操作均发往 HTTPS 主控。接入入口按配置使用随机挑战 UDP 回显或 ICMP Echo 测延迟。收到主控的安装确认后，服务核对本次公钥、实际握手和设备授权才显示已连接。
- IPv4、IPv6 可分别使用内网、境外分流或全局模式。境外分流规则随客户端发布。标准 DNS 策略在本机分类，国内域名走连接前的本机 DNS，国外和未分类域名经隧道查询节点。**配置 DNS 的节点还需要主控提供有效 Geosite**，详见 [DNS 分流](docs/PMMANDNS-GEOSITE.md)。
- 用户可在授权范围内直连其他设备、查看中转流量、分配 TCP/UDP 端口。转发入口和接入入口彼此独立。释放端口后要等节点确认才恢复额度。关闭主窗口保留托盘与隧道，托盘退出会先请求清理。

## 从源码构建

使用全新检出目录。Windows 需要 PowerShell 7.4+、Git、Node.js 24、pnpm 11.25.0、Rust MSVC x64、Visual Studio C++ x64 Build Tools 与 Windows SDK。Linux 构建、容器和专用数据库测试使用本机 `ssh wsl`，准备方法见[部署文档](docs/DEPLOYMENT.md)。Windows 与 Linux 应使用独立的依赖树。

在仓库根目录安装锁定依赖并运行前端检查。

```powershell
pnpm install --frozen-lockfile
pnpm --dir admin install --frozen-lockfile
pnpm check
pnpm --dir admin test
pnpm --dir admin build
```

**自建部署先确认主控来源。** `config/pmman-client.json` 的 `control_plane` 默认指向项目原有公网主控。自建组织须在构建前改成自己的 HTTPS 地址，按[签名初始化](docs/RELEASES.md#客户端更新签名与凭据)决定更新公钥。已有安装升级时保留原配置，旧凭据不会自动发往新来源。

构建 Windows 客户端及安装包。打包脚本校验主程序与服务的构建记录、版本及摘要。完整离线包首次构建会下载官方 WireGuard 与 WebView2，并核验 SHA-256 和 Authenticode 发布者。

```powershell
./scripts/build-windows-installer.ps1
./scripts/build-windows-installer.ps1 -WithoutWebView2 -SkipBuild
./scripts/build-client-update.ps1 -SkipBuild
```

| 文件 | 用途 |
| --- | --- |
| `artifacts/windows-installer/Pmman Network_<版本>_x64-setup.exe` | 首次安装，包含两个运行时 |
| `artifacts/windows-installer/Pmman Network_<版本>_no-webview2_x64-setup.exe` | 已有可加载的 WebView2，包含 WireGuard |
| `artifacts/client-updates/Pmman-Network-<版本>-x64-update.exe` | 仅用于既有客户端的[签名升级](docs/CLIENT-UPDATES.md) |

构建服务端时选择从未用过的版本号。以下命令只生成本地产物。同一版本的主控、节点和静态 DNS 一起构建，管理端先通过格式、lint、类型和生产构建。远程机器只运行已经验证的包。

```powershell
$Version = '0.4.0-rc.6'
./scripts/build-server-release.ps1 -Version $Version
```

在本地 Linux 文件系统上选择全新的目录，确认端口空闲，并准备官方 `postgres:16-alpine` 镜像。下例在已配置工具链、具备本机 Docker 权限的 WSL 中从仓库根目录执行。

```bash
python3 scripts/ops/init_local.py --root /srv/pmman-network-local \
  --release "$PWD/artifacts/server-releases/0.4.0-rc.6"
```

初始化工具核对镜像与清单，准备数据库、节点资源与运行目录。使用私有目录中 `credentials.json` 的一次性初始管理员密码访问 [本地管理端](http://127.0.0.1:18787/admin/)，首先完成改密。控制台不会自动创建测试用户、节点或端口映射。正式接入前配置[受信 HTTPS 反代](docs/PUBLIC-DEMO.md)，再按管理员授权创建节点、分配地址池与权限。不要在现有项目目录重复初始化。

## 数据与升级

PostgreSQL 是在线持久层。发布包、节点资源、Geosite 与诊断文件保存在独立挂载目录。旧 JSON 和 SQLite 只作为一次性迁移输入。保留数据库快照、四类资源、旧镜像与单独保管的密钥。版本 7 升级会将历史节点凭据转换成摘要，降级需恢复升级前数据。旧版未绑定主控来源的 Windows 自动登录需要手工登录一次。

`artifacts/`、`.env`、运行时文件、备份与密钥不属于源码。禁止提交数据库口令、客户端签名私钥、完整邀请码或节点令牌。初始化签名和密钥传递见[发布流程](docs/RELEASES.md)。

## 验证边界

- [CI 与本地质量检查](docs/CI.md)覆盖两个前端、MSVC、musl、PG 迁移、容器故障恢复和浏览器操作。脚本 `scripts/qa/isolated_linux.py` 使用真实 Linux 内核接口、独立网络命名空间和临时 PostgreSQL，支持连接、断网清理与基准测试。
- Windows 运行、安装和驱动验收使用 Hyper-V SYSTEM broker 提交规范产物，默认断网。不要在物理开发机直接执行被测客户端、服务或验收脚本。公网验证另需授权环境和专用测试拓扑，详见[网络验收](docs/DEMO.md)。
- 近期实测结果与限制见 [进度记录](docs/PROGRESS.md) 和 [测试报告](.agent/TEST_REPORT.md)。本地构建不执行正式发布或自动升级线上节点。

# 版本构建、发布和回退

服务端版本包同时交付 Linux x86_64 主控、迁移工具和节点资源。Windows x64 客户端另行发布。示例使用服务端候选版本与客户端预发布版本，均不代表正式发布。以下生产命令中的变量必须来自已批准的发布记录。只有获授权的管理员可以在维护窗口执行变更。

## 1. 构建和保管服务端版本包

按[部署入口](DEPLOYMENT.md)准备 Windows 与本地 WSL 环境。服务端版本采用无构建元数据的 SemVer，长度不超过 100 个字符。新版本使用新目录和镜像标签。确认部署机器可以同时保留旧镜像、新镜像、备份和暂存文件。

```powershell
$Version = '0.4.0-rc.6'
./scripts/build-server-release.ps1 -Version $Version
./scripts/publish-server-release-txgz.ps1 -Version $Version -DryRun
```

本地输出在 `artifacts/server-releases/<版本>/`。

| 文件 | 作用 |
| --- | --- |
| `pmman-control-plane`、`pmman-master-<版本>.tar` | 内嵌管理页和注册页的静态主控，以及 `pmman-network/master:<版本>` 镜像 |
| `pmman-node`、`pmman-node-<版本>` | 相同字节的节点程序和用于下载的资源，均内嵌本次构建的 pmmandns |
| `pmman-migrate` | 唯一启用旧 SQLite 导入功能的迁移程序 |
| `activate-server-release.py`、`provision.py`、`probe.py`、`docker-compose.yml` | 四个必须匹配的部署文件。发布器仅保管旧探针脚本，不启动探针服务 |
| `release.json` | schema 1 清单，记录产品、版本、目标平台、构建时间、更新公钥指纹、文件大小和 SHA-256 |
| `pmman-server-node-<版本>.tar.gz` | 包含以上文件的归档，构建结束另报归档长度和摘要 |

`-SkipTests` 仍会构建和打包，只跳过部分检查，不能作为正式验收依据。`-DryRun` 不连接远端，校验解包目录的清单与文件，检查归档是否存在。它不核对归档内容与解包目录完全相同。真正传输的是解包后的各个文件。独立保存并复核源码提交、归档和清单的 SHA-256，限制发布目录修改权限。SHA-256 本身无法证明发布者身份。[CI](CI.md) 只执行检查，不自动部署。

**缺少 `docker-compose.yml` 的旧版发布包不能由当前发布器激活。** 此类旧包的 schema 也可能为 1，但部署文件仅有三个 Python 脚本。禁止补入另一版本的模板、拼包或改写清单。旧版恢复需使用原镜像、同一时点的数据库备份、配置及资源目录。

## 2. `txgz` 发布前检查

- 使用受控构建机，确认 `ssh -4 -o BatchMode=yes txgz` 和 SCP 的主机身份、账户、项目目录及权限。目标为 `/opt/pmman-network-dev`，Compose 项目固定为 `pmman-network`。所需权限包括 Docker、管理旧项目 systemd 服务、写入私有文件和设置 UID/GID。生产机预装 Python 3.10+（含 sqlite3）、systemd、Docker Engine、Compose v2 和可信 `postgres:16-alpine`。不在远端编译。
- 预先准备[公网域名、证书和反代](PUBLIC-DEMO.md)。发布程序不更改 nginx、宿主机网络、现有网站或独立节点。首次安装确认项目名、网络、数据库卷、回环端口和目录没有被其他服务占用。原地升级核对原有 `.env` 和 `docker-compose.yml` 成对存在、实际挂载路径及数据库身份未变。
- 核对[旧数据导入](DATABASE-POSTGRES.md)，暂停外部写入、更新任务和其他数据库客户端。在现有 Compose 栈执行[完整备份与恢复演练](BACKUP-RESTORE.md)，保存原镜像与私有配置。记录旧主控原先是否运行。若按备份操作停掉旧主控且未恢复，发布器会将其视为原先已停，自动回退时不会重新启动该实例。
- 安排连接中断窗口，先排空客户端。新主控启动会清除登录会话和在线确认，已分配地址与业务记录保留。暂停公网业务写入直至复验通过，确保健康与版本检查可达。
- **首次部署前先决定是否托管客户端签名私钥。** `deploy-txgz.ps1` 调用 `-Bootstrap`，若本地存在 `artifacts/release-keys/client.key`，会自动将其暂存到目标主机，用于在线签发客户端版本。上传前需要本地公私钥与交付清单中的更新公钥指纹一致，主控在访问数据库前还会核对私钥与实际嵌入的公钥。只在密钥托管获准时使用包含此文件的工作目录。否则在无此文件的干净发布目录操作。新装且未提供密钥时主控可启动，无法在线签发新清单。既有密钥不会被不同密钥覆盖。

## 3. 仅执行适用的发布路径

在 Windows 的 PowerShell 7 新会话中从已审批的发布记录读取版本。下例由发布环境注入版本字符串。准备好对应的不可变版本目录。先单独完成本地校验。

```powershell
$ErrorActionPreference = 'Stop'
$Version = $env:PMMAN_APPROVED_SERVER_VERSION
if (!$Version) { throw '缺少已批准的服务端版本' }
./scripts/publish-server-release-txgz.ps1 -Version $Version -DryRun
```

**首次初始化**使用已构建包。省略 `-SkipBuild` 会在发布前尝试重新构建。

```powershell
./scripts/deploy-txgz.ps1 -Version $Version -SkipBuild
```

首次发布仅在本地尚无 `artifacts/txgz-credentials.json` 时下载初始管理员文件，兼容入口还会更新 `artifacts/txgz-deployment.json`。已有本地凭据会被保留。生产环境默认不创建普通用户和节点。按[首次改密](DEPLOYMENT.md)通过生产 HTTPS 管理页完成改密，另行保管新凭据。

**后续升级**使用 `-Upgrade -SkipBuild` 传递已经核对的本地版本包。也可直接调用发布器，不带 `-Bootstrap`，用 `-ArtifactDir` 指定已核对的完整版本目录。两者任选其一。

```powershell
./scripts/deploy-txgz.ps1 -Version $Version -SkipBuild -Upgrade
```

[激活器](../scripts/txgz/activate-server-release.py)在私有 `.staging/` 下工作，与备份工具共用 `release.lock`。

1. 复核清单、文件摘要、平台和镜像标签，加载镜像。普通升级拒绝没有匹配部署配置、找不到原 PostgreSQL 16 数据卷或无法识别原业务库的目标。若 PostgreSQL 已停机，需本机已有原部署所用 PostgreSQL 16 Alpine 镜像，发布器用隔离容器只读核对原卷。只有原版本、清单和本地健康检查都匹配时，重复操作才可能返回 `unchanged`。
2. 停止正在运行的项目主控，包括旧 `pmman-dev-master.service`。保存托管文件、旧数据输入和 PostgreSQL SQL 快照到 `release-backups/`。同时存在两个活动主控会中止。
3. 安装程序与版本化节点资源，写入 `node-resources/manifest.json`。按版本包中的模板准备 Compose，核对原有数据库身份、卷和端口。保留旧模板固定的 PostgreSQL 16 Alpine 镜像。原来使用隐式默认网络的旧部署会将 `pmman-network_default` 作为外部网络复用，升级前确认该网络仍存在且网关与反代信任设置一致。启动数据库，在需要时调用旧数据迁移器。
4. 在同一数据库上启动不映射主机端口的候选容器，验证 `/healthz` 和 `/v1/version`，确认候选停止后启动正式主控并复查。完成后保存 `server-release.json`，停用原先启用的旧 systemd 主控。
5. PowerShell 随后自动执行公网复验。`-SkipHealth` 仅跳过这一步，不能据此认定上线成功。以下命令可独立复验，检查 HTTPS 就绪与版本、双容器健康、镜像配置、Compose 模板及两份节点程序摘要。

```powershell
./scripts/verify-server-release.ps1 -Version $Version
```

复验不包含管理员登录、实际节点版本、隧道内 DNS 和 WireGuard 业务。管理端检查数据和最新心跳后，按[节点接入](NODE-ONBOARDING.md)分批指定更新目标。节点通过 HTTPS 自行下载并重启。发布主控不会自动替换各节点正在运行的进程。

## 4. 失败处置和回退

| 现象 | 操作 |
| --- | --- |
| 上传或校验失败 | 根据远端状态确认是否已进入激活阶段。核对私有暂存目录，保留诊断证据，避免泄露密钥 |
| 激活器返回 `rolledBack: true` | 核对原主控运行状态、数据库和版本。需要恢复数据库时，激活器先校验 `postgres.sql` 和表清单，再通过单个 SQL 事务恢复数据库。托管文件另行恢复。原有停机主控要保留原镜像且保持停机，原来没有主控容器时不保留候选。应核对实际镜像 ID 与运行状态。缺失应有的 SQL 快照不能算恢复成功 |
| `rolledBack: false`、`writerState: unknown`、SSH 中断或无确定结果 | 维持停写。核实正式及预检容器、旧服务和数据库会话，确认没有其他写入者。保留故障环境，由授权人员执行独立恢复。禁止盲目重发或直接回放 SQL |
| 首次激活失败 | 可能已创建数据库卷及 `.bootstrap-retry.env`。保留两者，核对原因后按首次安装流程重试 |
| 公网复验、元数据下载或业务复验失败 | 远端可能已激活，此时没有自动回退。先核对本地就绪、版本、证书及代理配置，再决定修复或按备份切回 |

发布快照包含敏感配置、密钥与 SQL，需限制访问。它只覆盖激活器管理的部分文件，不等于四目录完整备份。候选已对外服务后若激活器进入恢复分支，会尝试另存 `failed-candidate/` 数据库快照。正式回退前必须处置新写入，确认原镜像和数据库、文件、配置匹配，按[恢复演练及正式切换](BACKUP-RESTORE.md)执行。不得把旧版本号交给发布器直接降级。

## 客户端更新签名与凭据

已有部署沿用原公钥和对应私钥。不要将开发机生成的新密钥覆盖现有信任关系。无须在线发布时保持私钥未配置，Compose 将 `/dev/null` 只读挂入容器。无法读取、显式空文件、格式错误或密钥不匹配会使候选启动失败。

全新独立组织需要自建更新链时，在受控构建机完成以下步骤。

1. 在仓库根目录用 Node.js 24 执行 `node scripts/release-keys.mjs init`。使用系统库生成 Ed25519 密钥对，每次创建独立的 `artifacts/release-keys/new-…` 目录，只输出目录和公钥 SHA-256。先为父目录设置限制访问的 Windows ACL，Linux 另检查目录 0700 和文件 0600。不要把文件内容打印到终端。
2. 私钥文件 `client.key` 为 32 字节原始种子的标准 Base64，公钥文件 `client-update-public-key.txt` 为 32 字节原始公钥的标准 Base64。私钥进受控密钥库和独立备份，不进源码、制品包或聊天。仅在新发行体系的专用源码分支设置 `config/client-update-public-key.txt`，并将 `config/pmman-client.json` 的 `control_plane` 指向本组织的 HTTPS 主控。重新构建主控和所有客户端。在可信环境核对 `node scripts/release-keys.mjs fingerprint` 结果与发布包 `release.json` 的 `clientUpdatePublicKeySha256`。
3. 授权 txgz 首次托管时，才把选定的 `client.key` 放到忽略的 `artifacts/release-keys/client.key`。此路径与生成目录分开。`-Bootstrap -DryRun` 可检查是否与本次制品匹配。使用自行管理的主机时，通过受保护通道将私钥配置为运行用户可读的绝对文件路径，写入部署目录私有 `.env` 的 `PMMAN_CLIENT_RELEASE_KEY_FILE`。重建 master 容器后，该路径在容器中是 `PMMAN_CLIENT_RELEASE_PRIVATE_KEY_FILE`。原生进程可直接由密钥管理器注入 `PMMAN_CLIENT_RELEASE_PRIVATE_KEY`，不要将其写入命令行。仅执行受控部署，不向用户分发签名私钥。
4. 管理员已改过初始密码后，发布器可用 `-CredentialPath` 指定受保护的 JSON 文件，字段为 `admin_user`、`admin_password`，或通过受控进程环境注入 `PMMAN_ADMIN_TOKEN` 和完全相同的主控来源 `PMMAN_CLIENT_RELEASE_ORIGIN`。自定义主控同时显式传入 `-Master`。临时登录创建的发布会话在操作后注销，外部注入的会话由提供方管理。不要把旧引导文件当作改密后的凭据。

## 5. Windows 客户端独立发布

轻量更新包由 Windows MSVC 与 NSIS 构建，管理员通过主控 HTTPS 提交。主控用在线 Ed25519 私钥签名，依据内嵌公钥验证。密钥须与构建时的 `config/client-update-public-key.txt` 匹配。构建及本地预检示例不上传文件。

```powershell
$ClientVersion = '0.2.0-alpha'
./scripts/build-client-update.ps1 -Version $ClientVersion
$Package = "./artifacts/client-updates/Pmman-Network-$ClientVersion-x64-update.exe"
./scripts/publish-client-update-txgz.ps1 -Version $ClientVersion -Channel beta -ArtifactPath $Package -DryRun
```

正式发布使用已批准的客户端版本、包、渠道、说明及最低支持版本，遵循[客户端更新规范](CLIENT-UPDATES.md)。发布器会读取专用凭据或按来源约束注入的管理员会话，历史引导密码不能继续使用。创建与替换均检验安装器身份、用途、产品版本和 64 MiB 上限。自 `0.2.0-alpha` 起更新包必须携带 `PmmanPackageRole=update`，`full` 和 `system-webview` 属于首次安装，改名也会拒绝。渠道按版本排序，发布成功不保证该版本成为当前版本。核对 `client_release_active`，仅对当前版本运行 `verify-client-release.ps1`，它会校验签名并重新下载比较摘要和长度。此流程无需重启主控或节点。

将版本、产物摘要、变更时间、回退资料位置、实测项目及限制分开记录。仓库内[进度记录](PROGRESS.md)只保留脱敏结果，私密部署信息仅进入受控存储。

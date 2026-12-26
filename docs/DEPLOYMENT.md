# 从干净环境部署 Pmman Network

单实例 Rust 主控内嵌管理端和注册页，与 PostgreSQL 16 运行在同一台 Linux x86_64 主机的 Docker Compose 项目中。每个网关节点在自己的 Linux 主机上由 systemd 管理。Windows 客户端通过 HTTPS 与主控交换身份、配置、心跳和撤销请求，直接与节点进行探测和 WireGuard 通信。

以下版本号仅用于演示本地构建和部署。本轮本地验证使用服务端 `0.4.0-rc.6` 和客户端 `0.2.0-alpha`。正式投产须另选已验收、获得发布授权的新版本。

| 目标 | 起点 | 成功标志 |
| --- | --- | --- |
| 在本机验证或首次安装主控 | 本文第 1–3 步 | 双容器健康，版本正确，管理员改密后可使用后台 |
| 接入真实节点和客户端 | 第 4 步、[节点接入](NODE-ONBOARDING.md)、[隧道验收](DEMO.md) | 节点上报，客户端新握手，实际业务可达，撤销后清理完成 |
| 首次部署或升级 `txgz` | [发布流程](RELEASES.md) 和 [公网 HTTPS](PUBLIC-DEMO.md) | 内外网健康、版本与资源摘要一致，业务复验通过 |
| 从旧版迁入或恢复 | [数据库迁移](DATABASE-POSTGRES.md)、[备份恢复](BACKUP-RESTORE.md) | 数据与资源均核对，完成独立恢复演练后再切换 |

## 1. 准备同一版本的源码与发布包

已有可信发布包时直接进入第 2 步。自行构建时，在 Windows 仓库根目录使用 PowerShell 7.4+、Node.js 24、pnpm 11.25.0、OpenSSH 和 `tar.exe`。本地 `ssh wsl` 必须可非交互登录并能通过 `/mnt/<盘符>` 访问此检出目录。WSL 需要 Bash、Go、Rust、`musl-tools`、`binutils`、Docker Engine 和可访问的 `/var/run/docker.sock`。工具链版本与完整质量检查见 [CI](CI.md)。

```powershell
pnpm --dir admin install --frozen-lockfile
ssh -o BatchMode=yes wsl 'rustup target add x86_64-unknown-linux-musl && rustup component add clippy rustfmt'
$Version = '0.4.0-rc.6'
./scripts/build-server-release.ps1 -Version $Version
./scripts/publish-server-release-txgz.ps1 -Version $Version -DryRun
```

构建先检查和打包管理端，再在本机 WSL 编译静态 DNS、节点、主控和迁移器，构建并导出主控镜像。记录构建输出的 `server_release_archive_sha256`，通过独立可信渠道保存。版本目录位于 `artifacts/server-releases/<版本>/`，同版已有清单时构建会拒绝覆盖。`-DryRun` 只校验本地产物。只构建镜像无法获得节点资源和完整发布包。

## 2. 在干净的 Linux 上启动独立 Compose 项目

本机联调用 `ssh wsl`，干净安装用独立的 Linux x86_64 主机。以下命令**仅用于新安装**，已有部署不要再次初始化。准备 Python 3.10+、GNU tar、`sha256sum`、curl、本机 Docker Engine、支持 `--wait` 的 Compose v2、与构建完全匹配的可信源码树和归档。目标主机无需 Rust、Go 或 Node.js。预先准备官方 `postgres:16-alpine` 镜像，联网环境可用 `docker pull postgres:16-alpine`，离线环境从可信介质导入。

使用能访问本机 Docker socket 的 root 或 UID/GID 为 `1000:1000` 的账户，Compose 插件应安装到系统目录。Docker 管理权限相当于主机管理员权限。

- 项目根目录必须是 Linux 原生文件系统上的新绝对路径，避开 `/opt/pmman-network-dev`、源码树和版本包解压目录。WSL 建议使用 Linux 主目录或 `/srv`，勿在不支持私有权限的 Windows 挂载盘上存放运行数据。
- 父目录必须已存在且可写。所有祖先目录须归当前用户或 root 所有，不能经过符号链接，不能允许组或其他用户写入，带 sticky 位的临时目录除外。
- 确认回环端口空闲，初始化期间不要并行修改相关 Docker 镜像标签、项目或卷。

以下示例从可信源码根目录执行。调整 `ARCHIVE` 指向传入的归档，按提示输入独立保存的构建摘要。

```bash
set -eu
umask 077
SOURCE_ROOT="$PWD"
VERSION=0.4.0-rc.6
ARCHIVE="$PWD/artifacts/server-releases/$VERSION/pmman-server-node-$VERSION.tar.gz"
ROOT=/srv/pmman-network-local
test ! -e "$ROOT"
test ! -L "$ROOT"
read -r -p '构建记录中的归档 SHA-256 > ' EXPECTED_SHA256
[[ $EXPECTED_SHA256 =~ ^[0-9a-fA-F]{64}$ ]]
printf '%s  %s\n' "$EXPECTED_SHA256" "$ARCHIVE" | sha256sum --check -
RELEASE=$(mktemp -d)
tar -xzf "$ARCHIVE" -C "$RELEASE" --no-same-owner
python3 scripts/ops/init_local.py --root "$ROOT" --release "$RELEASE" \
  --master-port 18787 --postgres-port 55444
```

[初始化工具](../scripts/ops/init_local.py)核对版本包、部署脚本和 Compose 模板，装载本地主控镜像，生成独立项目配置、初始管理员凭据和节点资源清单。工具不会拉取镜像或覆盖同名冲突镜像。成功结果中的 `started` 应为 `true`。仅演练配置时，可选另一个全新目录并加 `--configure-only`，这会写入配置，跳过 Docker，不能在相同目录重跑初始化。

保留生成的 `.env`、`credentials.json` 及数据目录，按私密部署资料保管。项目名形如 `pmman-network-local-<12 位哈希>`，由 `.env` 中的 `COMPOSE_PROJECT_NAME` 指定。备份时使用实际项目名。生产 `txgz` 另有固定目录、卷和项目名，禁止混用。

## 3. 验证并更改初始密码

在上述 Linux 主机的同一 Bash 会话中继续执行。自定义端口时同步调整 `BASE`。

```bash
cd "$ROOT"
pmman_compose() {
  env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$ROOT" \
    docker --host unix:///var/run/docker.sock compose \
    --env-file "$ROOT/.env" -f "$ROOT/docker-compose.yml" "$@"
}
pmman_compose ps
BASE=http://127.0.0.1:18787
curl --noproxy '*' -fsS -w '\n' "$BASE/livez"
curl --noproxy '*' -fsS -w '\n' "$BASE/healthz"
curl --noproxy '*' -fsS -w '\n' "$BASE/v1/version"
```

`master` 和 `postgres` 应均为 `healthy`。`/livez` 与 `/healthz` 返回 `ok`，版本响应中 `product` 为 `pmman-network-server` 且 `version` 与包一致。健康检查不覆盖节点、域名规则和签名密钥。若失败，先用 `pmman_compose logs --tail 100 master` 查看事件，核对 [挂载权限、端口和镜像](../docker/README.md)。保留失败目录和卷，避免丢失已经初始化的数据库口令。不要把完整日志、`.env`、展开的 Compose 配置或容器环境上传到工单。

1. 仅在受信终端通过受控文件查看器读取 `credentials.json` 的 `admin_user`、`admin_password`。不要把口令拼到命令行、页面 URL 或日志中。
2. 本机打开 [管理后台](http://127.0.0.1:18787/admin/)。远程管理通过经验证的 HTTPS 域名或 SSH 本地端口转发访问回环地址。不要把 18787 或 55444 直接映射到公网。
3. 以 `admin` 登录，在「账号安全」输入当前密码，设置并确认新的随机长密码（6–256 个 UTF-8 字节）。完成前受保护接口会返回 403。保存后当前会话保留，同一账号其他会话失效。退出，再用新密码登录，确认能查看概览和用户列表。
4. 将新密码存入凭据库。改密写入数据库，已有的引导文件不会同步。修改 `PMMAN_ADMIN_PASSWORD` 也不能重置已有管理员。Compose 仍要求此变量非空。建议创建第二个受控管理员并完成首次改密，避免唯一管理员遗失凭据。

## 4. 让用户可以连接

1. 在控制台核对[双栈地址池](ADDRESS-POOLS.md)、默认池和内网 CIDR，避免与宿主机和客户端已有网络冲突。
2. 为实际客户端和节点配置[公网 HTTPS 反代](PUBLIC-DEMO.md)，保留端口的回环绑定。任何配置 DNS 的节点都需要主控先有可用的 [Geosite 资源](PMMANDNS-GEOSITE.md)，否则新连接可能收到 503。
3. 按[节点接入](NODE-ONBOARDING.md)创建独立节点，检查在线状态、接入入口、探测、防火墙、内核转发与回程路由。新部署没有预置节点、客户端用户或转发入口。
4. 创建权限受限的测试用户，或通过[邀请码](INVITATIONS.md)使用 `/register` 注册。只向需要的用户开放双栈分流、全局出口或[端口转发](PORT-FORWARDING.md)。按[隧道验收](DEMO.md)验证一次连接、实际流量、撤销和清理。

## 5. 本地停写备份和重启

沿用第 2–3 步的变量和函数。核对[完整备份前提](BACKUP-RESTORE.md)，先暂停外部写入。以下命令只读取项目名、停止主控并创建备份，保留容器和运行中的数据库。

```bash
PROJECT=$(sed -n 's/^COMPOSE_PROJECT_NAME=//p' "$ROOT/.env")
[[ $PROJECT =~ ^pmman-network-local-[0-9a-f]{12}$ ]]
pmman_compose stop master
python3 "$SOURCE_ROOT/scripts/ops/pmman_backup.py" backup --root "$ROOT" --project "$PROJECT"
```

单独保存返回的 `backup` 路径和 `manifest_sha256`，按[恢复演练](BACKUP-RESTORE.md)验证。按维护计划执行 `pmman_compose start master` 并复查健康状态。调试结束时 `pmman_compose stop` 会停掉两个服务并保留容器、卷和挂载目录，`pmman_compose start` 可重新启动。禁止用删除卷来排查启动问题。

本地 Linux、浏览器和隔离网络的结果分别记录。Windows 被测程序与安装器默认只通过 `hyperv-test-executables` 的 Hyper-V SYSTEM broker 验证，按规范提交原始产物路径。公网验收需获得独立授权和联网条件。只有在已批准的生产维护窗口，才可执行实际发布和回退。

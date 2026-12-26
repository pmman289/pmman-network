# Windows 到公网 WireGuard 的验收

本页验证一次完整的 Windows 客户端连接。开始前完成[主控部署](DEPLOYMENT.md)、[HTTPS 复验](PUBLIC-DEMO.md)及[节点接入](NODE-ONBOARDING.md)。选择独立测试账户和得到授权的节点。初始管理员文件没有测试用户，默认的 `deployment.json` 也没有预建节点。

## 构建并选择测试产物

在本地 Windows x64 MSVC 构建工作区执行。以下命令只构建程序和整理产物。

```powershell
pnpm install --frozen-lockfile
$Version = '0.2.0-alpha'
./scripts/build-client.ps1 -Version $Version
./scripts/prepare-standalone.ps1 -Version $Version
```

`artifacts/standalone/` 包含 `pmman-client.exe`、`pmman-network-service.exe` 和 `pmman-client.json`。已有同名配置会保留。后台服务启动后按进程固定主控源，优先读取 `PMMAN_CONTROL_PLANE`，否则读取相邻的配置文件或 `resources/pmman-client.json` 的 `control_plane`。复验前确认目标为本次获准测试的 HTTPS 主控，切换环境需重新启动服务。配置损坏时应修正配置，不能回退到其他主控。

独立目录版本要求来宾已具备 WireGuard for Windows 和 WebView2。验证空白系统首次安装时使用 `./scripts/build-windows-installer.ps1 -Version $Version -SkipBuild` 打包刚完成构建的同版完整安装器，输出位于 `artifacts/windows-installer/`。轻量更新包只适用于已安装环境，见[客户端更新](CLIENT-UPDATES.md)。

## 测试边界

- Windows 被测程序、安装器和脚本默认经 `hyperv-test-executables` 的 Hyper-V SYSTEM broker 在隔离来宾运行。提交规范产物路径，不手动预复制载荷，不自行管理工作虚拟机、检查点或传输。隔离设施不可用就记录阻塞，不回退到物理宿主机执行。
- 默认保持来宾断网。只有获准进行公网联调时才选择明确允许访问测试端点的网络配置。访问公网需要来宾能直连 HTTPS 主控、目标节点、隧道内业务和测试用的外部出口。受控的只读 SSH 观测凭据与测试用户凭据分别管理，不放进安装器或源码。
- 浏览器夹具可以验证交互。WSL、回环中继和隔离内核测试可以验证部分网络行为。公网结论要求实际 Windows 端、主控和节点端同时提供证据。

## 验收顺序

1. 在已授权的隔离来宾中完成登录与必要的首次改密。检查用户可见入口、物理节点归属和实际授予的 IPv4/IPv6 模式。入口标识为 `entry_id`，设备记录中的 `node_id` 是物理节点 ID。
2. 刷新入口。UDP 模式发送随机挑战，按每个目标最多 3 次、每次 400 ms 采样，取成功样本排序后的中间值。ICMP 模式使用 Windows `ping.exe`。探测失败不会换成其他协议或计算 HTTP 延迟。只要有测得延迟的健康入口，自动选择按延迟、排序号、入口 ID 依次比较。全部探测受阻时仍可按主控健康状态尝试握手，此时不得报告已测得 RTT。
3. 先自动连接，再断开并逐个手选入口。指定入口失效时应提示重选。对照主控活动设备记录和实际 WireGuard 公钥，确认双方最近握手发生在本轮连接开始之后。记录节点返回表中的 IPv4 `/32` 和 IPv6 `/128` 路由及对应策略规则。
4. 通过隧道访问双栈业务，分别验证 UDP/TCP DNS。按授权测试内网、分流和全局出口。内网 IPv6 成功不能证明公网 IPv6 可达。验证客户端选择、流量计数、超时、取消和重连。需要转发时另执行[公网转发验收](PORT-FORWARDING.md)。
5. 普通断开和管理端远程撤销各测一次。撤销只针对本次测试设备。普通客户端撤销返回 202 时仍需等待节点清理。管理员撤销返回 204 表示主控已处理请求，仍须核验节点状态。核对本轮 peer 和主机路由、来宾隧道服务、临时 DNS、路由及防火墙规则，确认未影响其他用户。最后退出测试账号。

## 自动验收专用环境

[verify-txgz.ps1](../scripts/verify-txgz.ps1) 和同目录的 [windows-acceptance.psm1](../scripts/windows-acceptance.psm1) 要求使用 Hyper-V SYSTEM broker 管理的 64 位 Windows 管理员来宾，预装 WireGuard、OpenSSH、`curl.exe` 和系统网络管理命令。来宾不得有运行中的 Pmman 客户端、服务或更新程序。预先验证只读 `txgz` SSH 别名和主机密钥，确保可以非交互查询测试主机时钟、各专属接口的 WireGuard 握手和回程表。测试节点若分散在不同的 SSH 主机，不能用此脚本的单一 `txgz` 观测点证明所有节点状态。

| 受控输入 | 必备内容 |
| --- | --- |
| `-DeploymentPath` | 专用验收 JSON，提供 `master` HTTPS 地址和非空 `nodes`。显式指定 `profile=test` 或 `profile=acceptance`，拒绝项目生产域名和地址 |
| `nodes[]` | 物理节点 `id`、`interface`（`pmman` 前缀）、`route_table`、`public_key`。多入口在 `entries[]` 填写 `entry_id`、`wireguard_endpoint`、`probe_endpoint`、`probe_mode`。单入口可直接将端点和探测方式填入节点 |
| 业务探针 | 节点或根级指定 `gateway_ipv4`、`gateway_ipv6`（建议不带前缀）和 `gateway_http_port`（默认 8081）。隧道内双栈业务服务须返回 `PMMan txgz real gateway`。节点程序本身没有 HTTP API |
| DNS、全局出口 | 根级 `dns_probe_name` 默认取主控域名，`global_https_url` 在全流程中必须显式填写，脚本不选择外部站点。选择实际获准的探测目标并确认能返回 A 记录和 HTTPS 成功响应 |
| `-CredentialsPath` | 专用凭据 JSON，含 `admin_user`、`admin_password`、`client_user`、`client_password`。`profile`、`master` 必须和部署文件匹配。两者须为不同的已改密账号，普通账号空闲且获准使用双栈分流和全局模式 |
| `-ServicePath`、`-OutFile` | 已构建的 `pmman-network-service.exe` 路径及本轮全新的来宾结果 JSON 路径，已有结果文件不会覆盖 |

仅在上述隔离来宾内调用。下例中的变量由验收环境提供，分别指向来宾中受控的部署资料、凭据、服务和结果路径。不要在物理宿主机执行。

```powershell
./scripts/verify-txgz.ps1 -PublicAcceptance `
  -DeploymentPath $DeploymentPath -CredentialsPath $CredentialsPath `
  -ServicePath $ServicePath -OutFile $OutFile
```

脚本要求所有列出的启用入口与主控一致且均有实测延迟。它测试自动和逐入口手选、双栈业务、分流和全局模式、DNS A 记录、IPv4 全局 HTTPS、远程撤销及清理。`-RevokeOnly` 仅补验一次自动连接与远程撤销。检查退出码、结果中的 `passed`、`cases` 和失败阶段 `error`。没有专用网络、账户、探针或只读观测能力时记录未执行。此项覆盖后台流程，GUI、首次安装、签名更新及回滚需分别验证。

记录构建版本和摘要、验收时间、入口与物理节点对应关系、实际通过的地址族和模式、失败步骤及清理状态。原始配置与诊断结果保存在受控的忽略目录，向[进度记录](PROGRESS.md)仅写入脱敏结论。已移除使用共享接口和固定端口的旧实验入口。断网撤权与重启恢复用[隔离 Linux 测试](CI.md#独立网络与交付检查)。限速和多机流程分别见[节点限速](NODE-RATE-LIMIT.md)与[P2P 设计](P2P-DESIGN.md)。

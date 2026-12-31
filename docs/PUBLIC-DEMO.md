# 公网主控、HTTPS 和验收边界

本项目的公网部署目标为 `ssh txgz` 上的 `/opt/pmman-network-dev`，主控地址为 `https://network.pmman.tech`。这是运维约定，不能据此推断当前在线版本或可用性。只有获得部署授权并完成备份后才能执行[正式发布](RELEASES.md)。Linux 编译、镜像构建和隔离演练均在本地 `ssh wsl` 完成。

## 网络边界

| 用途 | 对外访问 | 内部目的地 |
| --- | --- | --- |
| 管理、注册、身份、配置、心跳、资源和更新 | 主控 HTTPS 443，保留 `/admin/`、`/register`、`/v1/`、`/healthz`、`/livez` | 同机 nginx → `127.0.0.1:8787` → Compose `master:8787` |
| PostgreSQL | 不开放公网端口 | Compose 内 `postgres:5432`，宿主机回环 `127.0.0.1:55432` 用于迁移 |
| 节点 | WireGuard UDP、独立 UDP 探测，按接入入口设置允许 ICMP，按需开放转发端口 | 独立 Linux 主机，出站访问主控 HTTPS，使用绑定节点 ID 的凭据 |
| 隧道内 DNS 与业务 | 仅对已授权的隧道和内部网络开放 | 节点网关 UDP/TCP 53 及实际业务服务 |

表中为生产默认端口。使用其他监听端口时以部署目录的实际绑定为准。本地独立初始化默认使用 18787 和 55444。主控不管理宿主机现有 WireGuard、BIRD、路由、DNS 和网站。节点没有 HTTP 管理端口，不能转发用户 Bearer 到节点，不能通过主控或节点 HTTP 延迟选择入口。

## HTTPS 反代

先为项目域名配置 DNS 和可信证书，检查 IPv4 及已发布的 IPv6 记录都能到达正确主机。仅新增经授权的项目专属虚拟主机，保留现有站点。下面示例适用于 nginx 在宿主机直接接收公网 TLS 的情况。替换证书路径，核对上游端口。请求路径必须原样转发，禁止把 API 转到静态网页或重定向到其他源。

```nginx
server {
    listen 443 ssl;
    server_name network.pmman.tech;
    ssl_certificate     /path/to/fullchain.pem;
    ssl_certificate_key /path/to/privkey.pem;

    client_max_body_size 65m;
    client_body_timeout 130s;
    access_log off;
    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For "";
        proxy_set_header Forwarded "";
        proxy_connect_timeout 5s;
        proxy_send_timeout 130s;
        proxy_read_timeout 130s;
        proxy_cache off;
    }
}
```

若已公布 AAAA 记录，按现有监听布局增加 IPv6 TLS 监听。核对请求头、响应中的 `X-PMMAN-*` 摘要头及上传请求未被中间层删除。不要记录认证头、请求体、邀请链接或带敏感参数的完整 URL。示例关闭该站点访问日志，保留主控的结构化路由统计。按主机的变更流程先执行 `nginx -t`，通过后再由授权管理员重载。证书路径和重载操作不由发布器管理。

客户端更新包上限 64 MiB、Geosite 32 MiB，上传请求体上限 65 MiB，包含 multipart 开销。节点注册、心跳和管理端节点配置上限 16 MiB，诊断上限 768 KiB。主控接收发布或分类上传正文的时限为 120 秒，常规 POST 为 20 秒。代理 413、超时或中断时先核实当前生效清单和业务记录，避免重复提交。

### 旧版节点下载兼容

若仍有 `0.3.52` 节点，把 [pmman-node-resource.conf](../config/nginx/pmman-node-resource.conf) 放在项目专属 HTTPS `server` 中，与 `location /` 同级。核对上游地址、来源头和站点访问控制与主路由一致，避免被 `^~ /v1/` 或更早的正则规则覆盖。先执行 `nginx -t`，通过后平滑重载。重建站点时需保留此片段。

该规则仅对支持 gzip 的节点资源下载压缩响应。主控仍检查节点凭据，清单中的长度和 SHA-256 始终对应解压后的原始程序。先在一个空闲节点上确认下载、重启与新版心跳，再扩大范围。旧版要求压缩传输体不超过 10 MiB，若压缩后仍超限，需在维护窗口用已校验的程序升级。

## 信任代理来源

登录和注册按源地址限流。主控默认以 TCP 对端为准。只有当对端精确命中 `PMMAN_TRUSTED_PROXY_IPS`，且请求**恰有一个有效的 `X-Real-IP`** 时，才采用该地址。缺失、重复或无效都会回退到 TCP 对端。主控不解析 `X-Forwarded-For`。

1. 保持默认空列表，先确认仅受信代理可访问主控。宿主机回环端口可能经 Docker 转换为桥接网关地址，不能假定主控看到 `127.0.0.1`。在受控终端持续访问 HTTPS 健康页，同时从容器网络命名空间核对实际 TCP 对端。以下命令在生产部署目录用 root 执行，要求宿主机提供 `nsenter` 和 `ss`。

   ```bash
   MASTER_ID=$(docker compose --env-file .env -f docker-compose.yml ps -q master)
   PID=$(docker inspect -f '{{.State.Pid}}' "$MASTER_ID")
   test "$PID" -gt 0 && nsenter --target "$PID" --net ss -nt state established '( sport = :8787 )'
   ```

2. 流量短暂时可能观察不到已建立连接。只信任能确认身份、受访问控制且会覆盖该请求头的最后一跳。若同一 NAT 地址也能代表不受信调用者，保留空值并先解决访问隔离。多层代理需要在边缘先按可信上游范围识别真实来源，再由最后一跳覆盖 `X-Real-IP`。不要直接采用浏览器送来的转发头。
3. 用受控编辑器在私有 `.env` 中更新唯一的 `PMMAN_TRUSTED_PROXY_IPS`，填逗号分隔的单个 IPv4/IPv6 地址，不支持 CIDR、域名和端口。检查文件权限，勿输出整个配置。只重启原容器不会刷新环境。获准停写后执行下列命令重建主控，随后复查健康、登录、节点重新上线和连接恢复。此操作会清除主控内存会话。

   ```bash
   docker compose --env-file .env -f docker-compose.yml config --quiet
   docker compose --env-file .env -f docker-compose.yml up -d \
     --no-deps --pull never --force-recreate --wait --wait-timeout 120 master
   ```

登录每 60 秒每 IP 最多 30 次、进程共 300 次，注册分别为 10 次和 120 次。超限返回 429 和 `Retry-After: 60`。多个用户同时被限流时检查代理来源和地址归并。不要通过信任任意来访者消除限流。

## 复验和排障

从授权的外部网络检查，不使用 `-k` 或回环中继。对 HTTPS 证书链、域名、状态和版本逐项留证。

```bash
BASE=https://network.pmman.tech
curl -fsS -w '\n' "$BASE/livez"
curl -fsS -w '\n' "$BASE/healthz"
curl -fsS -w '\n' "$BASE/v1/version"
curl -fsS -o /dev/null -w '%{http_code}\n' "$BASE/admin/"
curl -fsS -o /dev/null -w '%{http_code}\n' "$BASE/register"
```

- 两个探针均应返回 `ok`，管理与注册页面应为 200。`/livez` 正常但 `/healthz` 为 503 时优先检查数据库。回环健康而公网出现 502 时检查上游端口、TLS、代理策略和容器状态。
- 用[服务端复验](RELEASES.md)检查容器健康、模板和节点资源摘要。完成管理员首次改密后，可通过已认证的 `GET /v1/admin/metrics` 查看运行时间、请求数、进行中请求、4xx/5xx、限流、累计延迟、数据库状态及 schema 版本。计数器随主控重启归零，不代表历史可用率。
- 按[节点接入](NODE-ONBOARDING.md)和[隧道验收](DEMO.md)分别验证真实节点、UDP/ICMP、WireGuard、双栈业务和撤销。旧实验探针、历史两节点脚本、本地容器和浏览器检查均无法单独证明公网连通。将版本、测试时段和未覆盖项以脱敏形式写入[进度记录](PROGRESS.md)。

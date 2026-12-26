# Geosite 发布和 DNS 排查

**第一次连接前先发布 Geosite。** 主控为配置了 DNS 或启用节点 Geosite 的入口校验全局规则资源。管理端向导填写双栈网关后，留空 DNS 通常会启用默认托管解析器。即使关闭节点的「Geosite 分流」，Windows 仍需要该资源。主控缺少可用文件时，`POST /v1/client/connections` 返回 503，不会先分配本次租约。

## 发布与恢复

1. 从可信且获准使用的来源准备 V2Fly/Xray GeoSiteList protobuf 格式的 `.dat` 文件。核对来源、许可证和原始 SHA-256，文件须非空且不超过 32 MiB。新安装不自动下载第三方分类库。
2. 在管理端「节点管理 → 域名规则」首次上传文件。填写 1–64 位字母、数字、点、短横线或下划线组成的版本名。规则、文件或分类变化时使用新版本，便于审计和回退。
3. 默认国内分类为 `cn`，国外为 `geolocation-!cn`。选择文件实际包含的分类，大小写不敏感。每组最多 16 项、总长最多 1024 个 UTF-8 字节，建议逗号分隔。先用普通分类完成双端验收。`分类@属性` 选择器按域名的 protobuf 属性键筛选。混用旧节点时需核实节点的属性支持，避免两端分组不同。
4. 保存后重新打开，核对版本、分类、大小和 SHA-256。只更新分类或版本可复用已有文件。该资源全局生效，修改前保留旧文件、摘要和选择器。回退时使用已验证旧文件和旧选择器，以新的发布版本重新提交，待节点同步并让测试客户端重连复验。

管理员 `GET/POST /v1/admin/geosite` 管理该资源。POST 使用 multipart，字段为 `file`、`version`、`domestic`、`foreign`。主控先校验文件与所选规则，再写入 `PMMAN_GEOSITE_DIR/geosite-<SHA-256>.dat` 并原子替换 `manifest.json`。清单含 `version`、`file_name`、`sha256`、`size`、`domestic`、`foreign`。旧版以 `geosite.dat` 为文件名的合规清单仍可读取。不要手动覆盖同名文件、伪造清单或只备份清单。

## 两条解析路径

| 使用者 | 获取规则 | 查询去向 |
| --- | --- | --- |
| Windows 服务 | 从连接配置取得元数据，用用户会话向主控 `GET /v1/client/geosite?version=…` 获取完整文件，按摘要缓存 | 本机在 `127.0.0.2:53` 启动 DNS 转发。国内域名用连接前的本机 DNS，国外和未分类域名使用主控下发的节点 DNS |
| Linux 节点 | 启用节点 Geosite 时由心跳获得元数据，用 `X-PMMAN-NODE-TOKEN` 请求主控 `GET /v1/nodes/{node_id}/geosite?version=…` | 内嵌 Go pmmandns 在 WireGuard 网关地址监听 UDP/TCP 53，按节点分组选择 DNS 上游 |

两条下载路径分别鉴权，都会核对大小和 SHA-256。版本不匹配返回 409，刷新控制面配置后重试。用户凭据只提交给主控。Windows 若找不到可用的本机 DNS，国内分类策略无法建立。只有旧配置没有下发 `dns_policy` 时，才使用节点优先、本机备用的兼容路径。

显式域名后缀匹配优先，长后缀优先于短后缀。随后依次匹配 Geosite 的完整域名、根域及子域、关键词和正则。未命中时节点使用默认分组，默认为国外。域名分类决定解析请求的去向，IP 分流前缀另由客户端的内置双栈规则决定。旧版 `PMMAN_IPV4_SPLIT_ROUTES_FILE`、`PMMAN_IPV6_SPLIT_ROUTES_FILE` 只保留给需要服务端分流表的旧客户端。

## 节点参数与运行行为

- 在「网络与 DNS」设置实际网关和上游。托管解析器只能监听该节点的 WireGuard 网关，禁止上游指回本机网关。限制 53 端口来源，避免开放递归解析服务。显式指定非网关 DNS 且没有托管配置时，主控保留外部 DNS。
- 各组上游最多 4 项，支持 IP、`IP:端口` 或 `[IPv6]:端口`。有网关且未指定其他 DNS 或上游时，主控补全国内 `223.5.5.5`、`114.114.114.114` 和国外 `8.8.8.8`、`1.1.1.1`。这些是程序默认值，部署前核对可达性和数据出境要求。只填写一组时不会自动补另一组。新部署显式配置两组，启用节点 Geosite 时两组均为必填。
- `pmmandns_upstreams` 是兼容默认上游，可补缺失的组。常规域名规则每行写一个后缀，可加 `domain:` 前缀。国内和国外后缀不能重复。旧 `pmmandns_rules` 的上游需与某个完整分组一致，否则新主控在保存时拒绝配置，原配置继续有效。等价 IPv6 表达与 IPv4 映射地址会规范化比较。任何端口的上游指回本机 WireGuard 网关都不允许。Windows 将这类旧规则交给节点处理。
- 节点从程序中释放 `pmmandns-bin`，默认和 `geosite.dat`、`pmmandns-config/` 一起位于 `PMMAN_NODE_VERSION_FILE` 的父目录。可分别通过 `PMMAN_PMMANDNS_BINARY`、`PMMAN_GEOSITE_CACHE`、`PMMAN_PMMANDNS_CONFIG_DIR` 调整。二进制路径由节点管理，不要指向系统已有程序。节点预检规则后重启子进程，等待全部监听就绪，最多 5 秒。
- 有旧策略的运行中节点遇到 Geosite 下载或校验失败时会尝试保留旧策略。无可用策略、网关错误或 DNS 启动失败可能导致节点拒绝安装 peer、撤下旧授权并上报。上线前既要查同步错误，也要实际查询。
- 当前 Windows 转发器和节点都对国内 A/AAAA 联合查询，优先采用 A，必要时保留 AAAA。MX、TXT、HTTPS 等其他类型按原查询转发。有效的 `NOERROR/NODATA` 或 `NXDOMAIN` 不触发跨组回退。UDP 上游响应截断时重试 TCP。节点组内超时预算为 1200 ms，最多 256 个并发请求，缓存容量 4096 项、最大 TTL 86400 秒、负缓存配置 30 秒。两组查询隔离，国内 AAAA 空答案可能是正常策略结果。

节点的兼容 IP 分流文件每族最多 100000 条。单个策略文件和总注册 JSON 分别不超过 16 MiB。域名规则组共限 50000 条。大表的注册与心跳使用[兼容协商](ARCHITECTURE.md#大配置与重启)，新 Windows 客户端的配置响应读取上限为 32 MiB。

## 验证

在能访问隧道网关的受控 Linux 环境，从仓库根目录运行。`DNS4`、`DNS6` 为网关地址，不带前缀。`DOMESTIC_NAME`、`FOREIGN_NAME` 为所选分类中已确认可解析的测试域名。只配置一个监听地址时省略另一项。

```bash
python3 scripts/txgz/probe-node-dns.py \
  --server "$DNS4" --server "$DNS6" \
  --name "$DOMESTIC_NAME" --name "$FOREIGN_NAME"
```

[探针](../scripts/txgz/probe-node-dns.py)分别测试 UDP、TCP 的 A 和 AAAA。返回码非零、截断、超时或传输错误均需排查。脚本不检查域名是否命中期望分组，也不要求地址非空。另核对受控上游、应答地址及实际客户端应用访问。节点日志中检查 `pmmandns listeners ready`、`geosite update failed` 或网络配置错误，按[节点运维](NODE-ONBOARDING.md)核对绑定地址和路由。

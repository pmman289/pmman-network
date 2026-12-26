# PostgreSQL 16 持久化和旧数据迁移

主控只使用一个在线 PostgreSQL 数据库。Compose 将 `PMMAN_DATABASE_URL` 注入容器，使用内部服务名 `postgres:5432`。数据库驱动使用 `NoTls`，连接须留在受控内部网络或回环链路。缺库、配置错误或迁移失败会阻止正常启动。`PMMAN_USER_STORE`、`PMMAN_NODE_STORE`、`PMMAN_SETTINGS_STORE` 不能代替数据库。

[部署入口](DEPLOYMENT.md)说明全新安装，[发布流程](RELEASES.md)说明 `txgz` 原地升级。升级、导入和恢复都需要停写窗口，不能让两个主控共享同一数据集。**启动候选主控也会写库**，包括迁移、整理历史授权和更新持久化文档。

## 数据归属

| 数据 | 存储与恢复要求 |
| --- | --- |
| 账户、节点、设备及网络配置 | `pmman_documents` 的 `users`、`nodes`、`devices`、`network_settings`。保留 JSON 文档结构与修订号 |
| 端口转发、邀请、独立双栈地址池和租约、节点接入入口 | 独立关系表，按不可变用户 ID 核对身份。注销后同名新账号不继承旧记录 |
| 审计及状态历史 | `pmman_audit_events`、`port_forward_events`、邀请注册记录等 |
| 节点资源、客户端安装包及清单、Geosite、诊断 | 四个挂载目录。客户端发布还写入版本文档。单独恢复数据库无法重建这些文件 |
| 登录会话、安装确认、节点在线状态 | 重启后重新登录、心跳和连接。设备历史和地址租约保留，旧活动授权撤销。归属匹配的活动转发进入 300 秒重连宽限，归属失效的转发等待节点清理确认 |

## 已有 PostgreSQL 的升级

[数据库实现](../server/src/db.rs)在首次连接时取得事务级迁移锁，按顺序执行 [SQL](../server/src/migrations) 并记录 `schema_migrations`。当前支持版本 1–7。任何超出范围的已记录版本都会导致启动失败。未完成的一组 schema 变更失败时事务回滚。不要手工删除版本行、修改旧迁移或跳过约束。

| 版本 | 变化 |
| --- | --- |
| 1–2 | 业务文档、审计、转发入口、授权、分配与事件 |
| 3–4 | 邀请与注册，解除对注册历史用户名的唯一限制，保留用户 ID 约束 |
| 5 | [多地址池](ADDRESS-POOLS.md)、双栈独立策略、地址占用和转发清理确认 |
| 6 | [节点接入入口](NODE-ACCESS-ENTRIES.md)、默认入口唯一约束、UDP/ICMP 探测方式 |
| 7 | 文档修订、地址策略、探测方式、转发端口和状态等完整性约束，新增历史转发入口归档字段及查询索引 |

启动时会将旧节点凭据转换为摘要、重置旧心跳，对缺少入口的旧节点补建默认入口。首次从旧地址池生成主池时保留原有网关排除项，按地址族将原固定地址转为池内固定或手动指定。数据库约束失败时先检查 SQLSTATE 和出错版本，在隔离副本检查历史异常，保留原库及迁移前快照。

## JSON 与 SQLite 的一次性导入

从更早的文件版迁移时，先停掉所有旧写入进程。保全原始数据、配置、密钥以及可恢复的运行版本。逐项核对**旧配置中实际使用的路径**。迁移器按下表在指定目录直接查找，缺少的文件会跳过。若旧配置把文件放在其他位置，须将核验过的一致性副本按表中名称放入隔离的导入目录。不要把源码目录、线上目录或空目录当作旧数据备份。

| 输入文件 | 用途 |
| --- | --- |
| `user-registry.json` | 验证并导入账户文档 |
| `node-registry.json` | 核对节点 ID 与绑定凭据，对旧明文令牌做摘要转换 |
| `device-registry.json` | 设备、地址和历史授权 |
| `network-settings.json` | 原地址池与内网设置 |
| `port-forward.db` | 以 SQLite 只读方式读取入口、范围、保留端口、授权、租约和事件。启用 WAL 时用 SQLite 备份接口取得一致性快照，单独复制主文件可能漏数据 |

`txgz` 发布器将项目根目录中的上述文件和旧 `master.env` 备份到私有发布快照，SQLite 使用备份接口并执行 `quick_check`。`master.env` 仅供恢复参考。发布器在目标库没有 `legacy-import.completed` 审计事件时才对快照调用迁移器。即使所有旧文件都缺失，成功运行也会记录该事件。发布前必须核对输入和旧库中的事件，不能依赖成功退出判断导入完整性。仅通过本地初始化创建的空库可以没有该事件。

需要单独演练时，使用与版本包匹配的 `pmman-migrate`，仅向空白隔离库导入。用凭据管理器向专用进程环境注入 `PMMAN_DATABASE_URL`，指向演练库的回环端口，避免在参数或历史中暴露连接串。`RELEASE` 为已核对独立摘要的解包目录，`LEGACY_SNAPSHOT` 为已复核的导入副本。

```bash
set -eu
set +x
test -n "$PMMAN_DATABASE_URL"
test -d "$LEGACY_SNAPSHOT"
MIGRATION_BIN=$(mktemp -d)
install -m 0755 "$RELEASE/pmman-migrate" "$MIGRATION_BIN/pmman-migrate"
"$MIGRATION_BIN/pmman-migrate" "$LEGACY_SNAPSHOT"
unset PMMAN_DATABASE_URL
```

迁移器仅在编译时开启 `legacy-migration`。它先解析源文件，再连接 PostgreSQL 并完成 schema 迁移，随后以独立事务获取导入锁，写入文档和转发数据并记录审计。对应键内容冲突时拒绝覆盖。相同记录可复核，重复的历史事件按出现次数保留。导入事务回滚不会撤销已经提交的 schema 迁移，手工重复执行也会新增导入审计事件。命令行返回 `legacy_migration=passed` 后仍需启动匹配的新主控复验。

## 核验、备份与回退

在目标 Compose 目录，通过受控会话执行只读统计。以下查询适用于已完成版本 7 的库。将结果与迁移前的明细清单和预期状态转换核对，不导出用户文档、口令哈希和令牌。

```bash
docker compose --env-file .env -f docker-compose.yml exec -T postgres \
  sh -ec 'exec psql -X -v ON_ERROR_STOP=1 -U "$POSTGRES_USER" -d "$POSTGRES_DB"' <<'SQL'
BEGIN READ ONLY;
SELECT version FROM schema_migrations ORDER BY version;
SELECT count(*) FROM pmman_audit_events WHERE event_type = 'legacy-import.completed';
SELECT document_key, revision FROM pmman_documents
  WHERE document_key IN ('users','nodes','devices','network_settings') ORDER BY 1;
SELECT count(*) AS pools FROM address_pools;
SELECT family(address), state, count(*) FROM address_leases GROUP BY 1,2 ORDER BY 1,2;
SELECT count(*) AS access_entries FROM node_access_entries;
SELECT count(*) AS registrations FROM invitation_registrations;
SELECT state, count(*) FROM port_forward_allocations GROUP BY 1 ORDER BY 1;
SELECT count(*) AS pending_cleanup FROM address_forward_cleanup WHERE NOT acknowledged;
COMMIT;
SQL
```

- 管理端另查账户、默认池、用户双栈租约、入口、邀请、授权及转发归属。确认资源摘要和实际下载，复验客户端重新认证、心跳、连接、回程与撤销。
- 数据库线程数由 `PMMAN_DATABASE_WORKERS` 控制，默认 4，范围 1–32。工作线程复用连接，执行前探活。数据库不可用时 `/livez` 仍可用，`/healthz` 返回 503。断库恢复后核实写入是否已经提交，再决定重试，避免重复分配。
- 定期执行[完整快照和恢复演练](BACKUP-RESTORE.md)。发布快照中的 `postgres.sql` 是带清理语句的 SQL 文本，完整快照中的 `postgres.dump` 是 PostgreSQL custom 格式。两者用途与还原方式不同。
- 旧程序只能与匹配的旧数据库、资源目录和配置一起恢复。保全故障数据并处置切换后的新写入后，在独立环境验证旧版本，按批准方案切回。禁止将旧镜像直接指向升级后的库。

### 回退到迁移版本 6 的特别检查

隔离演练实测，旧版恢复带有活动转发的快照后，设备列表已显示撤权，节点心跳仍可能收到该设备的旧转发。恢复期间保持客户端和节点与主控隔离。先在隔离管理面核对每条非终态转发的用户、设备、入口、目标地址和授权。撤销所有不应恢复的分配，再分批放行受控节点同步。核对期望规则中旧项消失、节点实际规则已撤下，并等清理回报将分配置为 `released`。核实网关回程路由和防火墙后才放行业务。恢复数据库成功本身不能证明旧数据面已经安全。

可重复演练见 [isolated_upgrade.py](../scripts/qa/isolated_upgrade.py)。仅在本机 `ssh wsl` 的临时 PostgreSQL 和无外网命名空间运行，提供基线和候选的静态主控。脚本比较 20 张表、迁移约束、再次启动、重连及恢复。节点确认由协议测试端提交，实际内核流量另行验证。

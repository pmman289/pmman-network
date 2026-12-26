# 主控容器和数据目录

[首次安装](../docs/DEPLOYMENT.md)使用已校验的服务端版本包。[生产发布](../docs/RELEASES.md)使用同一份 [Compose 模板](../docker-compose.yml)。仅构建本地测试镜像时，在已完成管理端依赖安装的 Windows 仓库根目录运行以下命令。

```powershell
./scripts/build-master-image.ps1 -Version 0.4.0-rc.3
```

该命令通过 `ssh wsl` 完成 Linux x86_64 musl 构建及检查，生成本机镜像 `pmman-network/master:0.4.0-rc.3` 和 `pmman-network/master:local`。它不导出版本包，也不创建数据目录。不要对同一目标版本重复构建。生产主机只加载通过审核的版本镜像。

## 服务和持久化

- [master.Dockerfile](master.Dockerfile) 使用固定摘要的 Alpine，构建上下文为仓库根目录，根目录 `.dockerignore` 仅放行必要输入。镜像只复制主控可执行文件，管理页已嵌入。容器以 `1000:1000` 运行，根文件系统只读，移除全部 capabilities，禁止提权，`/tmp` 使用 32 MiB tmpfs。
- `postgres:16-alpine` 把数据库存放在项目独立命名卷 `/var/lib/postgresql/data` 中。主控通过 Compose 内部网络连接 `postgres:5432`。主控与数据库的宿主机端口都只绑定 `127.0.0.1`。
- `master` 把 `PMMAN_DATA_ROOT` 下的 `node-resources/`、`client-releases/`、`geosite/`、`diagnostics/` 分别挂载到容器 `/var/lib/pmman/` 下的同名目录。四个目录都必须存在、允许 UID 1000 读写，建议权限 `0700`。已有文件需单独校验数字 UID/GID 和权限，勿递归更改未知目录。节点在独立主机运行，主控容器不需要 `NET_ADMIN`、主机网络或 Docker socket。
- `restart: unless-stopped` 负责进程退出后的重启。健康探测失败只标记为 `unhealthy`。主控等待数据库健康后启动，停止宽限分别为主控 35 秒、数据库 60 秒。两服务使用 Docker `local` 日志驱动，每文件 10 MiB，最多 4 个文件。

## 部署设置

下表指生成的私有 `.env`。Compose 的主机环境变量优先级更高，运维时用干净环境和明确的 `--env-file`、`-f`。密码、签名私钥和数据库 URL 禁止出现在命令行、版本库和日志里。`docker compose config --quiet` 只校验配置，省略 `--quiet` 可能打印凭据。

| 配置 | 用途 |
| --- | --- |
| `PMMAN_MASTER_IMAGE` | 运行 `pmman-network/master:<版本>`。原始模板默认 `:local`，生产使用不可变版本 |
| `PMMAN_MASTER_PORT`、`PMMAN_POSTGRES_PORT` | 映射到容器的 8787、5432。模板及生产默认 8787、55432。本地初始化默认 18787、55444 |
| `PMMAN_POSTGRES_DB`、`PMMAN_POSTGRES_USER` | 默认均为 `pmman`。官方镜像将初始化用户设为数据库超级用户，须隔离实例并严格限制 Docker 权限 |
| `PMMAN_POSTGRES_PASSWORD`、`PMMAN_POSTGRES_PASSWORD_URL` | 前者为必填原始口令，后者为 URI 编码后的口令。生成工具同时写入两者。仅修改环境文件不会重设现有卷内的数据库密码 |
| `PMMAN_DATABASE_WORKERS` | 主控同步数据库工作线程数，默认 4，范围 1–32 |
| `PMMAN_ADMIN_PASSWORD` | Compose 必填。主控仅在没有用户文档时使用它创建 `admin` |
| `PMMAN_TRUSTED_PROXY_IPS` | 默认空。按[反代配置](../docs/PUBLIC-DEMO.md)指定主控实际看到的可信 TCP 对端 IP |
| `PMMAN_DATA_ROOT` | 模板默认 `./data`，本地初始化使用项目下的 `data`，生产首次部署默认使用项目根目录。以现有挂载为准 |
| `PMMAN_CLIENT_RELEASE_KEY_FILE` | 宿主机上的可读普通文件，以只读方式挂载到 `/run/secrets/client_release_key`。默认 `/dev/null`，无法签发新客户端版本 |
| `PMMAN_POSTGRES_VOLUME_NAME`、`PMMAN_COMPOSE_NETWORK_NAME` | 默认 `pmman-network-postgres-data`、`pmman-network-control`。本地初始化使用独立项目前缀。仅改 Compose 项目名不足以隔离这两项 |

## 运维检查

在部署目录以对应项目身份运行 `docker compose --env-file .env -f docker-compose.yml ps`。`/livez` 可达而 `/healthz` 返回 503 时先排查数据库连通性、用户权限和连接负载。主控日志报告迁移失败时保留原库，按[数据库迁移](../docs/DATABASE-POSTGRES.md)核对。不要直接清卷、在现有卷上切换 PostgreSQL 大版本或启动第二个主控。

维护前核对[独立快照和恢复演练](../docs/BACKUP-RESTORE.md)。备份需要保留已停主控容器的挂载信息，同时保持数据库运行。单独保存 `.env`、受控密钥和对应镜像。生成的目录和运行资料不得放入构建上下文或源码归档。

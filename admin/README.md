# Pmman Network 管理端

管理控制台使用 Vue 3、TypeScript、Element Plus、Pinia 和 Vue Router。管理入口为 `/admin/#/overview`，公开注册入口为 `/register`。两个页面分别构建，注册页独立提交邀请码，不读取管理员会话。生产环境由 Rust 主控嵌入并分发静态资源。

## 本地开发

在仓库根目录使用 Node.js 22.13 或更高版本及 pnpm。先完成前端构建，再构建主控。

```sh
pnpm --dir admin install --frozen-lockfile
pnpm --dir admin test
pnpm --dir admin build
pnpm --dir admin dev
```

开发服务监听 `127.0.0.1:1430`。同源 `/v1` 请求默认代理到 `http://127.0.0.1:18080`，可通过 `PMMAN_ADMIN_API` 指向隔离主控。生产构建依次检查格式、ESLint、Vue 类型并输出到 `server/admin-dist/`。运行时不依赖 Node.js 或外部 CDN。

## 浏览器回归

`tests/browser.mjs` 使用 playwright-core 启动本地安装的 Chrome。执行前准备独立 PostgreSQL 测试库与新版主控，确保管理员已完成首次改密。该套件会创建临时用户、节点、地址池和邀请码，测试结束清理自己创建的账号、待接入节点和地址池。邀请注册与审计记录按业务规则保留。仅在可丢弃的环境执行，检查回环地址后的代理目标同样是测试主控。

第一终端在设置好 `PMMAN_ADMIN_API` 后执行下述命令。

```sh
pnpm --dir admin build
pnpm --dir admin preview --host 127.0.0.1 --port 18339 --strictPort
```

第二终端通过进程环境注入临时凭据，再执行 `pnpm --dir admin test:browser`。不要将密码写进命令历史、源码、截图或日志。

| 环境变量 | 作用 |
| --- | --- |
| `PMMAN_ADMIN_TEST_ISOLATED` | 仅在已确认测试环境隔离后设为 `1` |
| `PMMAN_ADMIN_TEST_PASSWORD` | 测试管理员的临时密码 |
| `PMMAN_ADMIN_TEST_USERNAME` | 默认使用 `admin` |
| `PMMAN_ADMIN_TEST_URL` | 浏览器打开的回环站点根地址，默认 `http://127.0.0.1:18339` |
| `PMMAN_BROWSER_CHANNEL` | 默认 `chrome`，也可使用本地的 `msedge` |
| `PMMAN_VERIFY_WINDOWS_PACKAGES` | 设为 `1` 时额外检查同版本首装包和轻量包。测试只读取文件并取消签名确认，不执行安装器或上传发布 |
| `PMMAN_CLIENT_VERSION` | 核对使用 `-Version` 构建的本地文件时传入相同版本，否则使用根目录 `package.json` 版本 |

测试覆盖身份、权限、地址、节点、邀请注册、布局和过期会话。仅重试场景会显式注入一次 HTTP 503，随后恢复真实请求。此套件不执行下载的部署脚本，也不验证公网隧道。

## 维护约定

- `src/router/index.ts` 集中定义路由和菜单分组，保留旧 Hash 地址。
- `src/api/` 负责类型化请求和跨接口快照。新主控随用户列表返回转发策略，兼容旧主控时最多并发四次读取。邀请码和邀请记录由主控分页，其余表格在浏览器分页。
- `usePage` 为当前页面注册统一刷新操作，`useRead` 负责独立弹窗读取。保存使用独立草稿，避免刷新覆盖输入。旧响应、过期页面及其他登录身份的结果均不可覆盖当前快照。
- `src/utils/enrollment.ts` 按节点创建私有配置路径。节点凭据仅保留在接入弹窗生命周期中，下载文件需按密钥材料保护。Windows 客户端使用节点 DNS 时，主控应先发布 Geosite 资源。
- 一键脚本只用于新装。目标 Linux 主机需有 systemd、WireGuard、iproute2（含 `ss`）、nftables、`flock` 和 curl。脚本在下载前和安装前核对接口、UDP 监听端口、目录及服务。已有节点通过「一键更新」升级。单独下载的环境配置不依赖本地域名规则文件，注册后从主控同步规则。
- 管理请求默认超时 15 秒，安装包与 Geosite 文件上传允许 150 秒。用户名操作附带 `X-Pmman-Expected-User-Id`，公网入口新建、编辑分别使用 `If-None-Match` 与 `If-Match`。已签名的客户端版本在编辑或删除时以原签名作为条件。主控返回 409 或 412 时，先刷新并复核目标。
- 业务规则还可查阅 [管理端开发规范](../docs/ADMIN-DEVELOPMENT.md)、[地址池规范](../docs/ADDRESS-POOLS.md)和[邀请注册](../docs/INVITATIONS.md)。

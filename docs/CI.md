# 持续集成

[CI 工作流](../.github/workflows/ci.yml) 在 `push` 和 `pull_request` 时使用全新的 GitHub 托管 runner。工作流只申请仓库内容读取权限，检出后不保存 Git 凭据，不使用部署密钥、不推送镜像、不上传安装包。相同 ref 的新运行会取消上一轮。

| 作业 | 检查内容 |
| --- | --- |
| Windows x64 MSVC | 冻结安装桌面依赖，执行 `pnpm check`。以 MSVC 对 client-core、protocol、service、src-tauri 执行 rustfmt、Clippy 和单测。 |
| Linux x86_64 musl | 分别冻结安装两个前端，构建管理端及注册页，运行发布工具单测和桌面浏览器检查。构建内嵌 DNS、主控、节点和迁移器，再验证数据库、管理端浏览器、备份恢复和 Compose。 |

## 从全新检出复现

工作流中的版本与命令是复现依据。Node.js 使用 24，pnpm 使用 11.25.0，Rust 使用 1.99.0，Go 使用 `vendor/pmmandns/go.mod` 指定的 1.26.12。Windows 与 Linux 使用各自的目录和依赖树。本机仍用 Windows MSVC 构建桌面，在 `ssh wsl` 中构建和测试 Linux 服务。不要把本机的 `node_modules`、`target`、数据库、运行时或 `.env` 复制到 runner。

### Windows

在干净的 Windows 构建目录用 PowerShell 7.4 及以上版本执行以下命令。需要 Visual Studio C++ x64 工具、Windows SDK 和 rustup。若 vswhere 无法定位安装目录，请从 Visual Studio 的 x64 开发者环境运行。

```powershell
pnpm install --frozen-lockfile
pnpm check
$env:RUSTUP_TOOLCHAIN = '1.99.0'
./scripts/ci/windows.ps1
```

[Windows 检查脚本](../scripts/ci/windows.ps1) 从本次构建的真实服务生成 Tauri sidecar。它会拒绝覆盖已存在的 sidecar。Tauri 静态检查和库单测使用仓库的轻量更新配置 `src-tauri/tauri-update.conf.json`，无需下载离线安装器。单测限定为 `cargo test --lib`，不执行要求提权的主程序，不启动服务或安装驱动。独立安装包仍走正式构建流程及运行时摘要校验。

### Linux

在独立 Linux 工作目录依次执行工作流的 Linux 步骤。除 Rust musl target、Clippy、rustfmt 和 Go 外，需要 `musl-tools`、Chromium 运行库、中文字体、Python 3、Docker Engine、Compose 和支持 POSIX ACL 的临时目录。冻结安装后执行 `pnpm --dir admin exec playwright-core install --no-shell chromium`，两个浏览器套件共用锁定版本的 Chromium。只有系统软件包安装使用 sudo。脚本只访问本机 Docker socket。

- `pnpm --dir admin build` 在 Rust 编译前生成 `server/admin-dist`。桌面测试直接读取 `dist`、本地 IPC 夹具和 axe-core，借用管理端锁定的 playwright-core，不连接实际网关。
- 先验证 Go 模块、运行 vet、竞态测试和禁用 CGO 的测试，再静态生成 `vendor/pmmandns/pmmandns-linux-amd64`。节点在编译期嵌入该文件。标准主控和节点按默认 feature 编译，仅迁移器构建及相关检查启用 `legacy-migration`。
- 构建本地镜像 `pmman-network/master:compose-test` 并准备 `postgres:16-alpine` 后，在仓库根目录运行 `python3 scripts/ci/postgres.py`。脚本自行生成一次性口令，为主控、地址池、邀请和用户删除测试分别建库，迁移器沿用主控测试库。第五个库专供管理端浏览器测试。仅将随机端口发布到 `127.0.0.1`，由脚本完成初始管理员改密以及测试容器和卷的清理。
- Python 测试使用 `PMMAN_RELEASE_DOCKER_TEST=1` 与 `PMMAN_RUN_OPS_DOCKER=1` 开启隔离回滚和恢复演练。Compose 验收另建项目、网络和卷。工作流为该步骤创建私有临时目录，让新建挂载目录继承容器 UID 1000 的写权限。

## 验收边界

管理端浏览器直接连接本次主控镜像。主控和迁移器单测包含需专库的用例，明确排除需要真实 NSIS 产物的只读检查。节点普通测试不会执行要求独立网络命名空间的内核转发用例。桌面夹具只验证交互与布局。

Windows 安装升级、真实隧道、内核路由和公网可用性需要各自的隔离验收与证据，不能由 CI 状态推断。按 [项目约定](../AGENTS.md) 执行 Windows 被测程序隔离验证和公网上线验收，并在 [进度记录](PROGRESS.md) 区分实测范围和未覆盖项。

# 持续集成

[CI 工作流](../.github/workflows/ci.yml) 在 `push` 和 `pull_request` 时使用全新的 GitHub 托管 runner。工作流只申请仓库内容读取权限，检出后不保存 Git 凭据，不使用部署密钥、不推送镜像、不上传安装包。相同 ref 的新运行会取消上一轮。

| 作业 | 检查内容 |
| --- | --- |
| Windows x64 MSVC | 冻结安装桌面依赖，执行 `pnpm check`。以 MSVC 对 client-core、protocol、service、src-tauri 和 acceptance 执行 rustfmt、Clippy 和单测。 |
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

[Windows 检查脚本](../scripts/ci/windows.ps1) 从本次构建的真实服务生成 Tauri sidecar。它会拒绝覆盖已存在的 sidecar。Windows PowerShell 5.1 和 PowerShell 7 均执行验收契约与版本格式纯测试。Tauri 静态检查和库单测启用 `custom-protocol` 校验内嵌首页，使用仓库的轻量更新配置 `src-tauri/tauri-update.conf.json`，无需下载离线安装器。两个含提权程序的 crate 只运行 `cargo test --lib`，其他 crate 运行适用的完整单元测试，不执行要求提权的主程序，不启动服务或安装驱动。独立安装包仍走正式构建流程及运行时摘要校验。

### Linux

在独立 Linux 工作目录依次执行工作流的 Linux 步骤。除 Rust musl target、Clippy、rustfmt 和 Go 外，需要 `musl-tools`、Chromium 运行库、中文字体、Python 3、Docker Engine、Compose 和支持 POSIX ACL 的临时目录。冻结安装后执行 `pnpm --dir admin exec playwright-core install --no-shell chromium`，两个浏览器套件共用锁定版本的 Chromium。只有系统软件包安装使用 sudo。脚本只访问本机 Docker socket。

- `pnpm --dir admin build` 在 Rust 编译前生成 `server/admin-dist`。桌面常规流程、地址清理超时与防火墙警告恢复测试直接读取 `dist`、本地 IPC 夹具和 axe-core，借用管理端锁定的 playwright-core，不连接实际网关。
- `node scripts/qa/desktop-motion.mjs` 检查连接阶段切换、减少动效与连续键盘操作。`node scripts/qa/console-visual.mjs` 在独立临时目录构建管理端，拦截 API 请求，验证明暗主题、异常、空态、表格宽度及大容量地址池。两个脚本只使用浏览器测试夹具，真实接口验收另行运行。
- 先验证 Go 模块、运行 vet、竞态测试和禁用 CGO 的测试，再静态生成 `vendor/pmmandns/pmmandns-linux-amd64`。节点在编译期嵌入该文件。标准主控和节点按默认 feature 编译，仅迁移器构建及相关检查启用 `legacy-migration`。
- 构建本地镜像 `pmman-network/master:compose-test` 并准备 `postgres:16-alpine` 后，在仓库根目录运行 `python3 scripts/ci/postgres.py`。脚本自行生成一次性口令，为主控、地址池、邀请和用户删除测试分别建库，迁移器沿用主控测试库。第五个库专供管理端浏览器测试与亮暗页面的 axe 扫描。仅将随机端口发布到 `127.0.0.1`，由脚本完成初始管理员改密以及测试容器和卷的清理。
- Python 测试使用 `PMMAN_RELEASE_DOCKER_TEST=1` 与 `PMMAN_RUN_OPS_DOCKER=1` 开启隔离回滚和恢复演练。Compose 验收另建项目、网络和卷。工作流为该步骤创建私有临时目录，让新建挂载目录继承容器 UID 1000 的写权限。BusyBox 的 `test -w` 可能误判命名 ACL，验收使用主控的非 root 用户，在四个临时资源挂载中分别创建随机文件、写入、读回并删除。

## 验收边界

管理端浏览器直接连接本次主控镜像。主控和迁移器单测包含需专库的用例，明确排除需要真实 NSIS 产物的只读检查。节点普通测试不会执行要求独立网络命名空间的内核转发用例。桌面夹具只验证交互与布局。

Windows 安装升级、真实隧道、内核路由和公网可用性需要各自的隔离验收与证据，不能由 CI 状态推断。按 [项目约定](../AGENTS.md) 执行 Windows 被测程序隔离验证和公网上线验收，并在 [进度记录](PROGRESS.md) 区分实测范围和未覆盖项。


## 独立网络与交付检查

以下 Linux 场景仅在**本机 `ssh wsl`** 的 Linux 仓库根运行。需 root、有可用的 WireGuard 内核、`iproute2`、`wg`、`unshare`、`nsenter`、`nft`、`ping`、`readelf`、Python 3.10+、本机 Docker 和已缓存的 `postgres:16-alpine`。每次创建新的无外网容器与私有网络、PID 命名空间。使用发布包内的静态程序，禁止指向生产数据库。旧版基准仅在另外的工作区构建，不能把旧主控指向新库。

```bash
set -eu
R="$PWD/artifacts/server-releases/0.4.0-rc.6"
MASTER="$R/pmman-control-plane"
NODE="$R/pmman-node"
python3 -B scripts/qa/isolated_linux.py --master "$MASTER" --node "$NODE"
python3 -B scripts/qa/isolated_linux.py --master "$MASTER" --node "$NODE" --expire
python3 -B scripts/qa/isolated_linux.py --master "$MASTER" --node "$NODE" --pause
python3 -B scripts/qa/isolated_linux.py --master "$MASTER" --node "$NODE" --rejoin
python3 -B scripts/qa/isolated_linux.py --master "$MASTER" --bench --workers 4 --count 100 --rounds 5 --policy-users 32 --directory-routes 18000
PMMAN_RUN_RATE_NETNS=1 PMMAN_RELEASE_DOCKER_TEST=1 python3 -B -m unittest discover -s scripts/txgz -v
PMMAN_RUN_OPS_DOCKER=1 PMMAN_TEST_LOCAL_RELEASE="$R" python3 -B -m unittest discover -s scripts/ops/tests -v
```

- 默认测试在连续三个节点心跳后核对流量计数和回程记录未重置。`--expire` 验证主控消失后隔离。`--pause` 只暂停本测试启动的主控子进程并验证原代授权恢复。`--rejoin` 覆盖断开旧设备后迁移网关、旧地址保留、同网段次地址保护、主控重启、节点异常退出和停用后的 DNAT 清理。
- 对照同样参数用 `--bench` 测基线。常规端点每轮总请求数是 `workers × count`。策略测试只计用户与策略查询，目录测试使用独立测试节点和两个入口。比较相同机器多轮中位数，不能外推公网吞吐量。
- 先构建 musl 节点单元测试二进制，再把本次编译生成的 `pmman_node-<hash>` 传入 `python3 -B scripts/verify-port-forward-routing.py --test-binary "$NODE_TEST_BINARY"`。该脚本在独立内核网络中运行两项通常忽略的专测，涵盖跨节点回程、真实 TCP/UDP、崩溃、表名重映射与清理。
- 升级演练使用 `python3 -B scripts/qa/isolated_upgrade.py --old-master "$BASELINE_MASTER" --new-master "$MASTER"`。`BASELINE_MASTER` 是从 `30b888e` 工作区编译的静态原版，按原始 schema 6 写合成数据。需要本地历史对象或独立保存的原版二进制。
- Windows 构建后，用支持 NSIS 的可信 7-Zip 在 WSL 执行 `python3 -B scripts/qa/verify_windows_bundles.py`，可用 `--seven-zip` 指定 Linux 7-Zip 路径。只对三个真实安装包解压比对，不执行 Windows 程序。浏览器流程可附加 `PMMAN_VERIFY_WINDOWS_PACKAGES=1`，读取同版真实文件并在签名前取消。临时签名链另运行 `scripts/qa/isolated_release.py`，提供 `--baseline`、`--candidate`、`--initial-installer` 三个文件及 Linux Node.js 24 的 `--node`。脚本使用离线 Cargo 缓存与一次性密钥，从专用临时目录编译，不读取生产私钥。

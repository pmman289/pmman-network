# Windows 客户端前端规范

客户端通用连接逻辑位于 `client-core/`，Windows service 逐步收敛为平台适配器组合层和现有 Named Pipe IPC。
修改路由、分流、MTU、连接回滚、P2P 状态或端口转发期望规则时，先运行
`cargo test --manifest-path client-core/Cargo.toml`，再运行 service 检查；核心 crate 不得引入
Windows API、Tauri、系统命令或平台路径。Linux/Android 目前只保留适配器接口，不在本轮作为可用网络客户端交付。

## 设计与工程

- Vue 3 / strict TypeScript / Tauri 2，使用 `@lucide/vue` 的统一矢量图标；资源本地打包，不依赖公网字体或 CDN。
- `src/App.vue` 组织登录、连接、节点、设置与详情弹窗；`src/types/client.ts` 定义真实 IPC 状态契约，`src/composables/useClient.ts` 管理 Vue 生命周期，`clientState.ts` 处理命令、状态和异步顺序，`src/ipc/snapshot.ts` 校验服务数据。`useTheme.ts` 管理外观，主题变量在 `src/styles/base.css`，`client.css` 引入各部分样式。
- 以单一明确连接操作为中心：待连接、连接中、已连接、断开中、失败均有文字反馈，不只用颜色。节点信息和高级详情分层呈现，不在首页堆叠技术参数。
- 默认窗口 1040 × 760，最小 760 × 620。小窗口可纵向滚动，不能横向溢出。浏览器在 390px 和 320px 下额外验证响应式布局，窄屏改用底部导航。保留系统标题栏、窗口操作与系统缩放行为。
- 支持浅色/深色/跟随系统，主题使用共享 token；字体优先 Windows 系统字体，标题、正文、说明分层，统一圆角、边框、间距和交互状态。
- 图标按钮提供可读名称，输入框有 label，使用原生表单支持 Enter；导航提供当前页标识和焦点迁移。弹窗使用原生 modal dialog，限制焦点并支持 Escape，提交期间禁止重复操作。支持可见键盘焦点和 reduced-motion。

### 视觉与动效

- 两端共用 `shared/ui/foundation.css`、`BrandMark.vue`、`NetworkScene.vue`、`SignalWave.vue`。客户端的主操作、路由入口与地址排版位于 `src/styles/connection.css`，登录与注册位于 `auth.css`。图形使用本地 SVG，轨迹在组件挂载时采样，由 CSS 变换驱动。光带与光点只表示界面状态，不作为吞吐量或连接进度。
- 连接中保持按钮焦点。收到可取消的清理等待快照后，同一按钮切换为取消。失败提示放在主操作下方，重试不改变按钮位置。浏览节点时，指针或键盘焦点在列表内会暂时保持条目顺序，延迟与可用性继续更新。
- 在“偏好设置 → 外观”切换主题和“减少动态效果”。系统要求减少动效时始终禁用动画。设备偏好仍只用 `pmman.appearance`，兼容原主题字符串，只有手动选择减少动效时才保存包含 `theme` 和 `reduceMotion` 的对象。不支持 View Transitions 的环境直接切换主题。

## 真实状态与交互

- 邀请注册与账户邀请窗口使用 `invitation_request` typed IPC，前端不直接请求 HTTP。邀请码创建结果只存在当前组件和一次 IPC 响应，不进入持久化或常规状态缓存；关闭窗口即清除。邀请操作错误不得覆盖连接状态。注册成功清空密码、确认密码及邀请码，返回登录页并预填用户名；不自动重试注册。策略、额度及发布边界见 `docs/INVITATIONS.md`。

- P2P 默认开启，设置页通过 `set_p2p` typed IPC 在线切换，偏好由服务保存在当前用户配置目录。前端不缓存 peer 身份/密钥，也不自行判断直连。peer 状态使用 `idle`、`probing`、`direct`、`relay`；打洞期间明确显示“中转承载”。关闭 P2P 不断开隧道，双方均允许时才能直连。
- Windows 服务会异步尝试 UPnP IGD，为 P2P 专用随机 UDP socket 申请 5 分钟短期 UDP 映射并周期续租；映射失败或网关不支持时自动降级到节点反射地址和认证 relay。UI 可展示服务返回的 `p2pMessage`，但不得把 UPnP 成功当作业务连接成功，真实成功仍以 WireGuard 握手和业务流量为准。
- 新 Windows 待测程序必须通过 `hyperv-test-executables` SYSTEM broker；多客户端使用 request group 和明确网络 profile。构建工具、单元测试和可信浏览器验证可以本地运行。`scripts/run-p2p-hyperv.ps1` 默认在三个同时工作的隔离 Windows 中安装规范 NSIS 产物、连接公网主控/不同节点并断言真实 peer 业务，包括 IPv4/IPv6 TCP 和 UDP、本轮准确公钥的新握手、未访问 pair 零握手，不将浏览器夹具当成网络证据。

- 所有登录、节点信息、连接、配置、心跳与撤销经已有 Tauri/Named Pipe 服务访问主控。前端不直接请求节点或 HTTP API；入口 RTT 由服务按主控下发的 `probeMode` 使用 UDP 挑战回显或 ICMP Echo 测量，真实 WireGuard 握手仍由服务处理。
- IPC 监听须在分派请求前保留下一管道实例；阻塞业务与状态读取分离。共享快照锁不得覆盖 HTTP、SCM、路由操作或 worker join。变更操作单路执行。命令尚未分派且被并发锁拒绝时才会携带 `commandBusy=true`，该标志不进入共享快照。超时或连接中断不是重放写操作的授权；请求读写有期限和大小限制，单连接异常不终止后台监听。
- 主控会话 401 与设备撤销分开处理：心跳、P2P 和上报使用共享认证上下文，DPAPI 恢复后最多重试一次；网络失败可重试，明确凭据失效则结束连接并要求重新登录。退出登录必须先完成设备撤销，再注销 bearer；迟到续期不得恢复已退出的账号。异步防火墙清理需在生命周期锁内确认没有替换连接。
- 客户端版本发布、签名、下载、安装替换与回滚遵循 `docs/CLIENT-UPDATES.md`；客户端更新接口不携带用户 bearer token。
- `state=connected` 且 `tunnelMode=wireguard` 才显示已连接。等待期间只有不确定进度和阶段说明，不能制造百分比、流量、握手或延迟数据。
- 真实连接或主控端口转发操作已成功时，后续 Windows 防火墙同步失败仍返回成功快照，不更改连接状态、不释放映射。独立 `portForwardFirewallWarning` 以警告展示目标端口放行提示及可展开详情；普通状态刷新不能清除，后续同步成功才清除（退出账户时重置）。记录 `firewall/sync_failed`、`sync_recovered` 及操作类型，不能将警告归纳成连接失败。浏览器回归脚本 `scripts/ui/verify-firewall-warning.js` 只验证 IPC 界面，不执行防火墙命令。
- Windows UI 使用 `Global\\PmmanNetworkClient` 命名互斥体保持单实例；第二次启动不会再启动 UI 或后台服务。更新器健康检查为短进程，明确绕过 UI 单实例互斥体。
- 全局操作锁防止多次连接/登录/切换；连接时保持导航和外观可用，锁定节点和流量修改。退出账户明确提示会断开当前连接。
- 正常状态每 5 秒读取一次，连接、断开、恢复登录和更新检查或下载期间缩短到 1 秒，状态读取不会重叠；请求版本防止旧读取覆盖新结果。连接过程中只读取后台 `connecting` 阶段进度，操作完成时推进请求版本，丢弃迟到的进度响应；其他变更操作期间暂停同步。组件卸载后清理计时器并拒绝写回旧结果。
- 注册遇到明确的地址/旧节点清理 409 时，保持“正在连接”，显示“正在切换地址，等待旧连接清理…”，使用同一公钥、节点和双栈模式每 2 秒重试，注册阶段总预算 90 秒，单请求不超过 12 秒及剩余预算。其他冲突、认证、网络错误不自动重试。等待期间可取消，不绕过主控的旧 peer/回程路由/映射清理确认；若取消时注册成功响应已在途中，先撤销该注册，不安装隧道。取消不作为连接失败，撤销失败则明确报错。P2P worker 仅在注册成功后启动；等待次数、耗时和最终结果写入诊断日志，不记录令牌或密钥。
- 捕获 Promise/IPC 异常，始终恢复按钮；请求失败保留已有数据，错误可关闭并可重试。节点刷新/选择 IPC 错误必须向前端拒绝，不能把失败当作成功状态。
- 流量选项仅展示主控授权能力，服务端继续校验。设置失败将原生 select 回退到真实值；连接后不能修改。节点没有测量结果时显示待探测，不填假 RTT。
- 地址、路由、DNS 和诊断信息来自真实快照；复制失败有手动复制提示。连接计时从本次前端观察到已连接时起算，不声称是服务持久化的会话时长。
- WireGuard 配置使用 `Table = off`。`AllowedIPs` 只负责加密 peer 选择（包括用于接收全球 IPv6 来源的 `::/0`）；网关、主控授权的内网/分流/全局路由、IPv6 低优先级默认路由和 P2P 主机路由由 service 的 `route_manager` 通过 Windows IP Helper API 管理。普通 IPv6 默认路由保留，非全局模式的 Pmman `::/0` 使用高 metric，仅作为分配地址回包的兜底；连接失败、断开、心跳撤销和 P2P peer 移除都会清理本次 service 拥有的路由。
- 隧道 MTU 在连接时按所选节点的实际公网 endpoint 计算：优先用 Windows DF/ICMP 探测做有界路径 MTU 二分搜索，再扣除 WireGuard 外层 IPv4/IPv6 开销，并保证内层 IPv6 至少为 1280；ICMP 不可用时读取当前默认出口接口 MTU，仍不可用则记日志并回退至 1280。低于 IPv6 最小承载能力的已测路径会明确拒绝连接，不会建立表面成功但 IPv6 不可用的隧道。MTU 决策及回退来源写入 `service.log`。
- 境外分流使用客户端内置的 `client_builtin_v1` 双栈 cnipgen 快照。主控只下发内网 CIDR 和授权模式，不再要求节点配置海外路由；IPv4/IPv6 海外前缀随客户端版本发布，运行时不下载规则。规则加载、哈希、地址族、特殊用途排除和默认路由禁止检查在连接前完成，WireGuard `AllowedIPs` 与 Windows 路由由同一份合成结果生成。节点上的 pmmandns 域名分流是独立机制，不参与 IP 选路。
- DNS 域名分流由客户端本机 `127.0.0.2` resolver 执行：主控认证接口提供 geosite 版本元数据和资源，国内分类发往连接前捕获的系统 DNS，海外分类及未分类域名发往所选节点 DNS。海外解析失败时不回退到本机 DNS，避免错误结果和查询泄漏；DNS 转发仅经过 WireGuard 数据面访问节点，不向节点发送用户令牌。DNS 域名分流与 cnipgen IP 路由分流相互独立。
- 密码只在登录和“网络账户 → 修改密码”表单暂存，提交成功或退出后清空；用户 token 仍由服务持有，不写浏览器存储。改密成功后由 Windows service 使用 DPAPI 更新本地自动登录凭据，当前隧道和会话保持不变。仅外观偏好存 localStorage，存储不可用不阻塞启动。

## 启动、清理与更新

- 正常启动首先独占当前用户可读写且拒绝远程连接的管道。UI 核对管道对端的 PID。只有持有实例的服务才进行启动恢复。恢复先清理已经停止工作的旧隧道，随后恢复认证。未完成清理时保留状态读取、退出和手工重试能力。更新健康探针只接受 `Status`，不会恢复登录或修改系统网络。
- 查询 SCM 的服务命令行，核对 WireGuard 可执行文件、`/tunnelservice`、专属临时目录、文件名和实例。发现同名且来源不匹配的服务时拒绝接管。每次建立连接会在写入密钥前为随机目录设置系统和管理员访问权限。服务移除后只清理对应配置，不扫描整个用户临时目录。
- 新一代连接从零开始统计本代流量，主控按差值累加。续租前刷新承载 WireGuard 的物理出口，即使先前的更新失败，后续仍可在授权时限内重试。确认租约失效则清理连接。退出现有隧道成功后，接口限定的防火墙清理失败只产生独立告警，隧道清理失败仍要求重试。
- 桌面生命周期采用通知区常驻模型：点击主窗口关闭按钮只隐藏窗口，不断开隧道、不退出后台服务；Pmman Network 托盘图标的左键重新打开主界面，右键菜单提供实时状态、连接/断开和退出。只有托盘菜单“退出 Pmman Network”才会撤销当前会话、停止本次客户端拥有的后台服务并结束进程。托盘连接操作与主界面共用同一 IPC 状态和并发锁，进行中的连接不会重复提交。
- WebView2 检测以 `pmman-client.exe --check-webview2` 返回码为准：创建窗口和后台服务前调用 Tauri 自身加载器，0 表示 Runtime 可加载，2 表示不可用。客户端启动前会扫描 `Program Files (x86)\Microsoft\EdgeWebView\Application`、`Program Files\Microsoft\EdgeWebView\Application` 和用户目录，选取实际包含 `msedgewebview2.exe` 的最高版本并设置 executable folder；这样可容忍 Evergreen 安装器把注册表 `pv` 暂时写成与实际目录不同的补丁版本。诊断注册表时正确 App GUID 为 `{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}`。NSIS 不支持跨目录的 `Application\*\msedgewebview2.exe` 通配检查。
- 后台服务路由诊断日志位于 `%LOCALAPPDATA%\Pmman Network\service.log`。其中记录 WireGuard 适配器索引、路由添加/删除、Windows 返回码和重试过程，不记录密码、Bearer Token 或私钥；遇到“Pmman 路由配置失败”时可将该文件提供给维护人员。
- “连接详情 → 上报诊断日志”由后台服务整理最近的 service.log、滚动日志和更新日志后上传主控。单次报告最多 768 KiB，服务日志按 512 KiB 轮转并最多保留 3 个历史文件，更新日志最多保留 256 KiB；上传包不包含登录状态、配置文件、密码、Bearer Token、WireGuard 私钥或数据包内容。主控按账户每 60 秒限流，并为每个账户最多保留 5 份报告，成功后显示报告编号。
- 管理员在主控“运维管理 → 客户端日志”按报告编号搜索并下载。批量路由安装仅记录摘要、错误和恢复重试，不逐条记录首次成功，避免一次分流连接挤掉较早的故障。隧道清理直接使用 Windows SCM，区分不存在、停止中、已停止和待删除；停止后删除专属服务并关闭句柄，确认不存在才允许重装。清理运行在有界工作线程中，超时后未结束的清理会阻止下一次安装，不强杀其他 WireGuard 隧道。状态、PID、checkpoint、wait hint、Windows 错误码和耗时写入诊断日志。
- 端口转发创建后，Windows service 会按当前租约的目标端口和 TCP/UDP 协议维护专属防火墙规则。规则只允许进入 `pmman-client` WireGuard 接口，并限制到目标端口；不会开放所有入站流量。列表刷新、创建、释放、断开、服务启动清理和服务端撤销都会同步或清理这些规则。若系统策略阻止配置，客户端会明确提示“Windows 防火墙规则配置失败”以及手动放行范围；映射租约保留，用户修复防火墙后可继续使用。

## 构建与验收

在 Windows 仓库根目录用 PowerShell 7.4+。按[源码构建](../README.md#从源码构建)准备依赖。不要让 Windows 与 WSL 共享前端 `node_modules`。Linux 的主控、节点与内核验收经本机 `ssh wsl` 执行。

```powershell
pnpm check
./scripts/build-client.ps1
./scripts/prepare-standalone.ps1
./scripts/build-windows-installer.ps1 -SkipBuild
./scripts/build-windows-installer.ps1 -WithoutWebView2 -SkipBuild
./scripts/build-client-update.ps1 -SkipBuild
```

- 本机 MSVC 工具链构建生产模式的 `tauri/custom-protocol`。缺少内嵌资源时编译断言、库测试或打包前检查会拒绝制品。构建摘要在 `artifacts/build/windows.json`，`-SkipBuild` 要求主程序、服务、sidecar 和前端入口匹配。更新清单及恢复策略见[客户端更新](CLIENT-UPDATES.md)。
- 完整安装器将微软 WebView2 Evergreen x64 和 WireGuard MSI 一起带入，先核对官方发布者和固定摘要。`-WithoutWebView2` 仍带 WireGuard，要求已有可加载的 WebView2。已安装的 WireGuard 保持不变，新装的依赖由 MSI 属性阻止自动启动并隐藏独立入口，只移除本次新建的开始菜单快捷方式。保留系统维护和卸载信息。`artifacts/standalone` 默认只含客户端、服务和配置，适用于已有运行时的测试环境。
- `pnpm check` 覆盖格式、ESLint、单元测试、Vue/TS 类型与前端构建。完成两套前端冻结安装后，用 `$env:PMMAN_BROWSER_CHANNEL='chrome'` 和 `node scripts/ci/desktop-browser.mjs` 验证连接、授权、导航、主题、错误、清理超时、防火墙警告和键盘焦点。`scripts/ui/` 的夹具由测试工具注入，截图在 `output/playwright/rebuild/desktop/`。不能把浏览器模拟状态当作网络证据。
- 在同一构建后运行 `node scripts/qa/desktop-motion.mjs`。按正常与减少动效分别验证默认窗口和最小窗口，检查连接等待、轮询、取消、错误重试、关闭弹窗后的焦点和主题过渡中点击。另用 120 个合成入口验证排序和长列表提示。
- Windows 应用运行、安装与升级仅通过 Hyper-V SYSTEM broker 提交规范制品，默认断网。授权联网验收须在来宾运行 `scripts/verify-txgz.ps1 -PublicAcceptance`，使用专用测试账号、单独的验收配置和测试网关，验证双端本轮握手、业务、DNS、断开与撤销。见[验收条件](DEMO.md)。禁止在宿主直接运行这些验收脚本或已有安装目录中的程序。
- 保留 Common Controls v6 和 requireAdministrator 清单。日志、截图和测试报告不能包含密码、会话或完整邀请码。实测范围与环境限制写入[进度记录](PROGRESS.md)。

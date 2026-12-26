# 工作现场

2026-12-26 · 原分支 codex/publish-source，工作分支 codex/network-rebuild，原工作区检查点 30b888e。原代码和用户新增的客户端核心均已保留。管理端、桌面端和主控分别由独立角色负责，主负责网络、平台、交付与联调。

本机 ssh wsl 的独立工作根为 /root/pmman-rebuild-30b888e，临时 PostgreSQL 16.16 使用专属实例。不要把密码、令牌或受保护运行数据记入项目。宿主证据存放于忽略目录 artifacts/rebuild 和 output/playwright/rebuild。

基线前端已构建，Linux 与 Windows 基线测试正在运行。当前先解决可复现的 DNS、IPC、状态生命周期和部署问题。

节点 DNS 现有有界缓存、同键并发合并、联合双栈裁剪、上游预算、规则优先级和监听就绪。原版真实主控在本机 WSL 的 18340 端口，专供隔离浏览器联调。原始 API 清单为 72 条路径、91 个方法和 21 个桌面命令。WSL 已证实支持隔离 WireGuard 网络接口，可开展实际内核握手验收。继续推进节点、Windows 和端到端验证。

# 运行与验证记录

## 基线 30b888e

- Windows Node 24.14.1、pnpm 11.25.0，管理端 3 个日期用例通过，格式、ESLint、类型和 Vite 构建通过。最大 JS chunk 838.14 kB。桌面构建通过，JS 139,962 B、CSS 30,331 B。
- 桌面浏览器原始界面检查覆盖 1040×760、760×620、390×844。原夹具缺更新字段可导致白屏，托盘触发连接时缺少取消操作。此证据只评估界面。
- WSL Go 1.24.4 执行原 pmmandns 测试通过，cache/config/upstream 没有用例。Windows 直接调用 Cargo 时找不到 link.exe，加载 VS 2022 Build Tools x64 环境重试。
- 以下各阶段以运行结果补录，忽略用例和未运行检查均单列。

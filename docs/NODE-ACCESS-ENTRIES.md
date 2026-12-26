# 节点与客户端接入入口

主控中的物理节点代表一个节点进程和一套 WireGuard、路由、DNS、心跳与资源更新状态。客户端接入入口代表用户实际连接时使用的 WireGuard 公网地址和延迟探测目标。每个入口可以选择 UDP 或 ICMP 探测方式，旧入口缺少该字段时按 UDP 处理。

一个物理节点可以拥有多个接入入口。入口共享物理节点的服务端公钥、WireGuard 接口、路由表、DNS、节点凭据和 peer 管理，但每个入口有独立的名称、地域、WireGuard endpoint、探测 endpoint、探测方式、排序和启用状态。客户端列表把每个启用入口显示为一条可选节点，并分别按入口配置探测延迟；探测失败不会自动切换协议。

入口由管理员在节点详情的“接入入口”标签页维护。主控不会通过 SSH 修改节点网络配置。入口删除前必须先清理仍在使用它的活动设备；停用入口只阻止新连接，物理节点停用才会撤销该节点上的活动连接。

数据库迁移会为已有节点创建一个 `<node-id>-default` 默认入口。旧客户端继续提交物理 `node_id` 时，主控解析该物理节点的默认入口；新客户端提交 `entry_id`，设备同时保存物理 `node_id` 和本次使用的 `entry_id`。端口转发的 `forward_entries.entry_id` 仍是独立的公网转发入口 ID，两者不能混用。

管理员 API：

```text
GET    /v1/admin/nodes/{node_id}/entries
POST   /v1/admin/nodes/{node_id}/entries
POST   /v1/admin/nodes/{node_id}/entries/{entry_id}
DELETE /v1/admin/nodes/{node_id}/entries/{entry_id}
```

客户端 `GET /v1/client/nodes` 返回入口数组。响应使用 `entryId` 表示入口，`physicalNodeId` 表示物理节点，`nodeId` 是兼容别名。注册请求用 `entry_id` 和 `node_id`。新客户端请求 `X-Pmman-Network-View: compact-v1` 后，目录不再逐入口重复旧版整张路由表。权限随响应头 `X-Pmman-Traffic-Modes` 刷新。

`probe_mode` 为 `udp` 或 `icmp`。UDP 使用节点的挑战回显服务，ICMP 使用 Windows `ping.exe`；两种方式都只测入口的 `probe_endpoint`，不会通过主控 HTTP 计算延迟。所有入口探测被网络过滤时，客户端仍沿用控制面健康降级逻辑尝试连接，但不会伪造延迟值。

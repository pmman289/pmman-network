# 接口与所有权

基于 30b888e 的逐路由清单。保留现有 URL、方法、认证角色、字段名和旧版缺省值。控制面使用 HTTP JSON，二进制、健康和静态资源按原媒体类型返回。管理员自身改密前不能操作受保护业务。节点仅接收绑定 ID 的专属请求头，设备端点验证所属身份及当前公钥。

## 原始 HTTP 边界

| 路径 | 方法 | 基线处理函数 |
| --- | --- | --- |
| /v1/admin/address-pools | GET / POST | `address_pools::list`、`address_pools::create` |
| /v1/admin/address-pools/{id} | POST / DELETE | `address_pools::edit`、`address_pools::remove` |
| /v1/admin/address-pools/{id}/addresses | GET | `address_pools::addresses` |
| /v1/admin/address-pool-defaults | GET / POST | `address_pools::list`、`address_pools::defaults` |
| /v1/admin/users/{username}/address-policy | GET / POST | `address_pools::get_policy`、`address_pools::set_policy` |
| /v1/admin/settings/internal-routes | POST | `address_pools::save_routes` |
| /healthz | GET | `healthz` |
| /v1/version | GET | `release_version` |
| /admin | GET | `admin_page` |
| /admin/ | GET | `admin_page` |
| /admin/{*path} | GET | `admin_asset` |
| /v1/auth/login | POST | `login` |
| /register | GET | `invitations::public_page` |
| /register/ | GET | `invitations::public_page` |
| /v1/auth/register | POST | `invitations::register` |
| /v1/client/invitations/policy | GET | `invitations::client_policy` |
| /v1/client/invitations | GET / POST | `invitations::client_list`、`invitations::client_create` |
| /v1/client/invitations/{id}/revoke | POST | `invitations::client_revoke` |
| /v1/client/invitation-registrations | GET | `invitations::client_registrations` |
| /v1/admin/invitations | GET / POST | `invitations::admin_list`、`invitations::admin_create` |
| /v1/admin/invitations/{id} | POST | `invitations::edit` |
| /v1/admin/invitations/{id}/revoke | POST | `invitations::admin_revoke` |
| /v1/admin/invitation-registrations | GET | `invitations::admin_registrations` |
| /v1/admin/users/{username}/invitation-policy | GET / POST | `invitations::admin_policy`、`invitations::save_policy` |
| /v1/auth/logout | POST | `logout` |
| /v1/auth/password | POST | `change_password` |
| /v1/admin/diagnostics | GET | `diagnostic_admin::list` |
| /v1/admin/diagnostics/{user_id}/{report_id} | GET | `diagnostic_admin::download` |
| /v1/client/diagnostics | POST | `upload_client_diagnostics` |
| /v1/client/nodes | GET | `list_client_nodes` |
| /v1/client/geosite | GET | `client_geosite_resource` |
| /v1/client/connections | POST | `client_connect` |
| /v1/client/port-forwards/entries | GET | `list_client_forward_entries` |
| /v1/client/port-forwards/quota | GET | `get_client_forward_quota` |
| /v1/client/port-forwards | GET / POST | `list_client_forwards`、`create_client_forward` |
| /v1/client/port-forwards/{id} | DELETE | `delete_client_forward` |
| /v1/client/releases/{channel}/latest | GET | `client_release_latest` |
| /v1/client/releases/{channel}/{version}/download | GET | `client_release_download` |
| /v1/admin/client-releases/{channel} | GET / POST | `list_admin_client_releases`、`create_admin_client_release` |
| /v1/admin/client-releases/{channel}/{version} | POST / DELETE | `edit_admin_client_release`、`delete_admin_client_release` |
| /v1/nodes/register | POST | `register_node` |
| /v1/nodes/{node_id}/heartbeat | POST | `node_heartbeat` |
| /v1/nodes/{node_id}/resource | GET | `node_resource` |
| /v1/nodes/{node_id}/geosite | GET | `geosite_resource` |
| /v1/admin/geosite | GET / POST | `admin_geosite`、`save_admin_geosite` |
| /v1/admin/devices | GET | `list_devices` |
| /v1/admin/nodes | GET / POST | `list_nodes`、`enroll_node` |
| /v1/admin/nodes/{node_id} | POST | `update_node_settings` |
| /v1/admin/nodes/{node_id}/entries | GET / POST | `list_node_access_entries`、`create_node_access_entry` |
| /v1/admin/nodes/{node_id}/entries/{entry_id} | POST / DELETE | `update_node_access_entry`、`delete_node_access_entry` |
| /v1/admin/nodes/{node_id}/update | POST | `update_node_release` |
| /v1/admin/nodes/{node_id}/bird-config | GET | `admin_node_bird_config` |
| /v1/admin/node-release | GET | `admin_node_release` |
| /v1/admin/nodes/{node_id}/cancel | POST | `cancel_enrollment` |
| /v1/admin/devices/{id}/revoke | POST | `admin_revoke` |
| /v1/admin/users | GET / POST | `list_users`、`create_user` |
| /v1/admin/users/{username} | DELETE | `user_deletion::delete_user` |
| /v1/admin/users/{username}/status | POST | `set_user_status` |
| /v1/admin/users/{username}/password | POST | `reset_password` |
| /v1/admin/users/{username}/capabilities | POST | `set_user_capabilities` |
| /v1/admin/users/{username}/address-lease | POST | `set_user_address_lease` |
| /v1/admin/port-forward/entries | GET / POST | `list_admin_forward_entries`、`save_admin_forward_entry` |
| /v1/admin/port-forward/entries/{id} | POST / DELETE | `save_admin_forward_entry`、`delete_admin_forward_entry` |
| /v1/admin/port-forward/allocations | GET | `list_admin_forward_allocations` |
| /v1/admin/port-forward/allocations/{id}/revoke | POST | `revoke_admin_forward` |
| /v1/admin/users/{username}/port-forward-policy | GET / POST | `get_user_forward_policy`、`set_user_forward_policy` |
| /v1/admin/settings/address-pool | GET / POST | `get_pool_settings`、`update_pool_settings` |
| /v1/devices/register | POST | `register` |
| /v1/devices/{id}/config | GET | `get_config` |
| /v1/devices/{id}/heartbeat | POST | `heartbeat` |
| /v1/devices/{id}/p2p | POST | `p2p::advertise` |
| /v1/devices/{id}/revoke | POST | `revoke` |

## 客户端传输

桌面入口共 21 个命令。

`invitation_request`, `get_status`, `check_update`, `upload_diagnostics`, `download_update`, `login`, `change_password`, `list_nodes`, `select_node`, `set_traffic_mode`, `set_p2p`, `list_port_forward_entries`, `list_port_forward_quota`, `list_port_forwards`, `create_port_forward`, `release_port_forward`, `connect`, `disconnect`, `cancel_connect`, `logout`, `install_update`

单连接一条以 LF 结尾的 UTF-8 JSON 请求和响应。Action 用 snake_case，ClientSnapshot 用 camelCase。Status、清理等待取消与串行命令分离。邀请结果只随本次响应返回。更新安装留在 Tauri。失联提示保留已知快照，通过可选 serviceUnavailable 标识新鲜度。

## 网络约束

- 选择键为 entry_id，物理 node_id 承载授权、P2P 和回程路由。转发入口独立。UDP 挑战校验来源和随机值，ICMP 按配置使用，探测失败不可伪造 RTT。
- 连接由主控确认 peer 公钥、配置代次和路由表，再由 Windows 验证新握手。撤销 204 表示已清理，202 表示等待节点处理。
- 用户口令和 token 只在认证边界处理。日志禁止记录请求体、口令、认证头、邀请明文或密钥。发布与节点下载分别校验清单、版本和摘要。

## 增量契约

管理员用户列表允许额外字段 port_forward_policy，按 user_id 查询。保留 /healthz，新增 /livez 与鉴权 /v1/admin/metrics。迁移器兼容原参数并支持从环境接收数据库地址。

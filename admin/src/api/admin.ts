import { endSession, get, getBlob, post, remove, userRequest, type UserTarget } from './client';
import type {
  Session,
  User,
  CreateUser,
  Capabilities,
  Node,
  Device,
  Pool,
  NodeEnrollment,
  CreateNode,
  NodeSettings,
  NodeRelease,
  NodeBirdConfig,
  NodeAccessEntry,
  NodeAccessDraft,
  PortForwardEntryDraft,
  ClientRelease,
  GeositeInfo,
  AddressLease,
  PortForwardEntry,
  PortForward,
  PortForwardPolicy,
  DiagnosticReport,
} from '../types';
export const api = {
  diagnosticReports: () => get<DiagnosticReport[]>('/admin/diagnostics'),
  downloadDiagnostic: (userId: string, reportId: string) =>
    getBlob(`/admin/diagnostics/${encodeURIComponent(userId)}/${encodeURIComponent(reportId)}`),
  geosite: () => get<GeositeInfo | null>('/admin/geosite'),
  saveGeosite: (data: FormData) => post<GeositeInfo>('/admin/geosite', data),
  login: (username: string, password: string) =>
    post<Session>('/auth/login', { username, password }),
  logout: endSession,
  changePassword: (current_password: string, new_password: string) =>
    post('/auth/password', { current_password, new_password }),
  users: () => get<User[]>('/admin/users'),
  nodes: () => get<Node[]>('/admin/nodes'),
  enrollNode: (data: CreateNode) => post<NodeEnrollment>('/admin/nodes', data),
  cancelEnrollment: (id: string) => post(`/admin/nodes/${encodeURIComponent(id)}/cancel`),
  devices: () => get<Device[]>('/admin/devices'),
  pool: () => get<Pool>('/admin/settings/address-pool'),
  createUser: (data: CreateUser) => post<User>('/admin/users', data),
  deleteUser: (user: UserTarget) => userRequest(user, 'delete', ''),
  userStatus: (user: UserTarget, enabled: boolean) =>
    userRequest(user, 'post', '/status', { enabled }),
  password: (user: UserTarget, password: string) =>
    userRequest(user, 'post', '/password', { password }),
  capabilities: (user: UserTarget, data: Capabilities) =>
    userRequest(user, 'post', '/capabilities', data),
  addressLease: (user: UserTarget, data: AddressLease) =>
    userRequest<User>(user, 'post', '/address-lease', data),
  node: (id: string, data: NodeSettings) =>
    post<Node>(`/admin/nodes/${encodeURIComponent(id)}`, data),
  nodeUpdate: (id: string, version: string | null = null) =>
    post<Node>(`/admin/nodes/${encodeURIComponent(id)}/update`, { version }),
  nodeBirdConfig: (id: string) =>
    get<NodeBirdConfig>(`/admin/nodes/${encodeURIComponent(id)}/bird-config`),
  nodeEntries: (id: string) =>
    get<NodeAccessEntry[]>(`/admin/nodes/${encodeURIComponent(id)}/entries`),
  createNodeEntry: (id: string, data: NodeAccessDraft) =>
    post<NodeAccessEntry>(`/admin/nodes/${encodeURIComponent(id)}/entries`, data),
  editNodeEntry: (id: string, entryId: string, data: NodeAccessDraft) =>
    post<NodeAccessEntry>(
      `/admin/nodes/${encodeURIComponent(id)}/entries/${encodeURIComponent(entryId)}`,
      data,
    ),
  deleteNodeEntry: (id: string, entryId: string) =>
    remove(`/admin/nodes/${encodeURIComponent(id)}/entries/${encodeURIComponent(entryId)}`),
  nodeRelease: () => get<NodeRelease | null>('/admin/node-release'),
  clientReleases: (channel: 'stable' | 'beta') =>
    get<ClientRelease[]>(`/admin/client-releases/${channel}`),
  createClientRelease: (channel: ClientRelease['channel'], data: FormData) =>
    post<ClientRelease>(`/admin/client-releases/${channel}`, data),
  editClientRelease: (release: ClientRelease, data: FormData) =>
    post<ClientRelease>(
      `/admin/client-releases/${release.channel}/${encodeURIComponent(release.version)}`,
      data,
      { ifMatch: '"' + release.signature + '"' },
    ),
  deleteClientRelease: (release: ClientRelease) =>
    remove(`/admin/client-releases/${release.channel}/${encodeURIComponent(release.version)}`, {
      ifMatch: '"' + release.signature + '"',
    }),
  revoke: (device: Device) =>
    post('/admin/devices/' + encodeURIComponent(device.device_id) + '/revoke', undefined, {
      deviceGeneration: String(device.config_version) + ':' + device.public_key,
    }),
  savePool: (ipv4_pool: string, ipv6_pool: string, internal_cidrs: string[]) =>
    post<Pool>('/admin/settings/address-pool', { ipv4_pool, ipv6_pool, internal_cidrs }),
  portForwardEntries: () => get<PortForwardEntry[]>('/admin/port-forward/entries'),
  savePortForwardEntry: (data: PortForwardEntryDraft) =>
    post<PortForwardEntry>('/admin/port-forward/entries', data, { ifNoneMatch: '*' }),
  editPortForwardEntry: (id: string, data: PortForwardEntryDraft) =>
    post<PortForwardEntry>(`/admin/port-forward/entries/${encodeURIComponent(id)}`, data, {
      ifMatch: '*',
    }),
  deletePortForwardEntry: (id: string) =>
    remove(`/admin/port-forward/entries/${encodeURIComponent(id)}`),
  portForwardAllocations: () => get<PortForward[]>('/admin/port-forward/allocations'),
  revokePortForward: (id: string) =>
    post(`/admin/port-forward/allocations/${encodeURIComponent(id)}/revoke`),
  portForwardPolicy: (user: UserTarget) =>
    userRequest<PortForwardPolicy>(user, 'get', '/port-forward-policy'),
  savePortForwardPolicy: (user: UserTarget, data: PortForwardPolicy) =>
    userRequest<PortForwardPolicy>(user, 'post', '/port-forward-policy', data),
};

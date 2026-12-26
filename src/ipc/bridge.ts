import { invoke, isTauri } from "@tauri-apps/api/core";
import type {
  InvitationRequest,
  InvitationResult,
} from "../../shared/invitations.ts";
import type {
  ClientSnapshot,
  PortForwardProtocol,
  TrafficMode,
} from "../types/client.ts";
import { snapshotFrom } from "./snapshot.ts";

interface Arguments {
  get_status: undefined;
  login: { username: string; password: string };
  logout: undefined;
  change_password: { currentPassword: string; newPassword: string };
  connect: undefined;
  disconnect: undefined;
  select_node: { nodeId: string | null };
  list_nodes: undefined;
  set_traffic_mode: { ipv4Mode: TrafficMode; ipv6Mode: TrafficMode };
  set_p2p: { enabled: boolean };
  list_port_forward_entries: undefined;
  list_port_forward_quota: undefined;
  list_port_forwards: undefined;
  create_port_forward: {
    entryId: string | null;
    protocols: PortForwardProtocol[];
    targetPort: number;
  };
  release_port_forward: { forwardId: string };
  upload_diagnostics: undefined;
  check_update: { channel: "stable" };
  download_update: { channel: "stable" };
}

export type SnapshotCommand = keyof Arguments;
export type Operation =
  | Exclude<SnapshotCommand, "get_status">
  | "invitation_request"
  | "install_update";
export type Params<T extends SnapshotCommand> = Arguments[T] extends undefined
  ? []
  : [args: Arguments[T]];

export interface ClientBridge {
  snapshot<T extends SnapshotCommand>(
    command: T,
    ...params: Params<T>
  ): Promise<ClientSnapshot>;
  invitation(request: InvitationRequest): Promise<InvitationResult>;
  signal(command: "cancel_connect" | "install_update"): Promise<void>;
}

function requireDesktop() {
  if (!isTauri())
    throw new Error(
      "此页面需要 Windows 客户端提供的后台服务。请打开 Pmman Network。",
    );
}

export const desktopBridge: ClientBridge = {
  async snapshot(command, ...params) {
    requireDesktop();
    return snapshotFrom(await invoke<unknown>(command, params[0]));
  },
  async invitation(request) {
    requireDesktop();
    return invoke<InvitationResult>("invitation_request", { request });
  },
  async signal(command) {
    requireDesktop();
    await invoke<void>(command);
  },
};

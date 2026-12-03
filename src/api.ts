// What the Rust side (src-tauri) returns, and one place that calls it.
import { invoke } from "@tauri-apps/api/core";

export type MachineState = "none" | "created" | "running" | "paused" | "stopped" | "failed" | "busy" | "foreign" | "no-podman";

export interface MachineStatus {
  state: MachineState;
  exit_code: number | null;
  detail: string;
}

export interface MachineConfig {
  edition: string;
  language: string;
  username: string;
  cpu_cores: number;
  ram_gb: number;
  disk_gb: number;
  install_dir: string;
  share_home: boolean;
  rdp_port: number;
  web_port: number;
}

export interface Check {
  id: string;
  title: string;
  status: "ok" | "fail";
  detail: string;
  help: string;
}

export interface WinappsConf {
  path: string;
  exists: boolean;
  values: Record<string, string>;
  has_password: boolean;
}

export interface Change {
  key: string;
  from: string | null;
  to: string;
}

export type MachineAction = "start" | "stop" | "restart" | "pause" | "unpause";

export const api = {
  machineStatus: () => invoke<MachineStatus>("machine_status"),
  machineConfig: () => invoke<MachineConfig | null>("get_machine_config"),
  defaultMachineConfig: () => invoke<MachineConfig>("default_machine_config"),
  machineAction: (action: MachineAction) => invoke<void>(`machine_${action}`),
  runChecks: (installDir: string | null) => invoke<Check[]>("run_checks", { installDir }),
  winappsConf: () => invoke<WinappsConf>("get_winapps_conf"),
  previewWinappsSync: () => invoke<Change[]>("preview_winapps_sync"),
  syncWinappsConf: () => invoke<Change[]>("sync_winapps_conf"),
};

/** An error from the Rust side is a plain string. */
export function errorText(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
}

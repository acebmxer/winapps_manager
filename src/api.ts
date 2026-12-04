// What the Rust side (src-tauri) returns, and one place that calls it.
import { invoke } from "@tauri-apps/api/core";

export type MachineState = "none" | "created" | "running" | "paused" | "stopped" | "failed" | "busy" | "foreign" | "no-engine";

export interface MachineStatus {
  state: MachineState;
  exit_code: number | null;
  detail: string;
}

/** The program that runs the Windows machine's container. */
export type EngineId = "podman" | "docker";

/** A container program found on this computer. */
export interface InstalledEngine {
  id: EngineId;
  name: string;
  version: string;
}

export interface MachineConfig {
  engine: EngineId;
  edition: string;
  language: string;
  username: string;
  cpu_cores: number;
  ram_gb: number;
  disk_gb: number;
  install_dir: string;
  share_dir: string | null;
  rdp_port: number;
  web_port: number;
  guest_port: number;
  guest_token: string;
  keyring: boolean;
  usb_passthrough: boolean;
  usb_devices: { vendor_id: number; product_id: number; name: string }[];
}

export interface Check {
  id: string;
  title: string;
  status: "ok" | "warn" | "fail";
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

export interface SetupOptions {
  editions: [id: string, name: string][];
  languages: string[];
  custom_edition: string;
  engines: [id: EngineId, name: string][];
  home: string | null;
}

export type StepState = "waiting" | "running" | "done" | "failed" | "skipped";

export interface InstallStep {
  id: string;
  title: string;
  state: StepState;
  detail: string;
}

export interface InstallStatus {
  running: boolean;
  done: boolean;
  error: string | null;
  steps: InstallStep[];
  log: string[];
  browser_url: string | null;
}

export interface Metrics {
  cpu_percent: number;
  cpu_mhz: number;
  ram_used_mb: number;
  ram_total_mb: number;
  disk_used_gb: number;
  disk_total_gb: number;
}

export interface WindowsInfo {
  product: string;
  version: string;
  build: string;
}

export interface MachineInfo {
  runtime: string | null;
  guest_version: string | null;
  /** False when the WinApps service in Windows is not the one this app carries; null when that cannot be told. */
  guest_current: boolean | null;
  windows: WindowsInfo | null;
}

export interface Live {
  guest_online: boolean;
  metrics: Metrics | null;
  rdp_connected: boolean | null;
}

export interface App {
  id: string;
  name: string;
  path: string;
  args: string;
  workdir: string;
  /** Where it comes from: "windows" (the Start menu), "store" (a Microsoft Store app) or "custom" (added here). */
  source: string;
  /** A `data:image/png;base64,...` address, or null when Windows gave no icon. */
  icon: string | null;
}

export interface Usage {
  count: number;
  /** Seconds since 1970. */
  last: number;
}

export interface AppsView {
  apps: App[];
  /** When the list was read from Windows (seconds since 1970); 0 when never. */
  fetched_at: number;
  favourites: string[];
  usage: Record<string, Usage>;
}

/** What the custom app form sends; `id` is set when an existing custom app is edited. */
export interface CustomAppInput {
  id: string | null;
  name: string;
  /** The program's path inside Windows. */
  path: string;
  args: string;
  /** A `data:image/...;base64,...` address, or null. */
  icon: string | null;
}

/** What the settings change on an existing machine (it is made again). */
export interface MachineChange {
  cpu_cores: number;
  ram_gb: number;
  share_dir: string | null;
  usb_passthrough: boolean;
}

export interface HostResources {
  threads: number;
  ram_gb: number;
}

export interface UsbRow {
  vendor_id: number;
  product_id: number;
  name: string;
  plugged: boolean;
  in_windows: boolean;
  allowed: boolean;
  /** The udev rule that gives this user access, when the device is not allowed. */
  rule: string | null;
}

export interface UsbView {
  enabled: boolean;
  running: boolean;
  devices: UsbRow[];
  rule_file: string;
}

export interface GuestUpdateResult {
  outcome: "current" | "updated" | "manual";
  /** Why it has to be done by hand. */
  detail: string;
}

export interface ManualGuestUpdate {
  /** Where Windows sees the files. */
  folder: string;
  /** What to type in a PowerShell window opened as administrator. */
  command: string;
  host_folder: string;
}

export interface AppUpdate {
  version: string;
  notes: string;
  page: string;
  can_install: boolean;
  /** How the update would be installed, or why it cannot be from here. */
  note: string;
}

export type MachineAction = "start" | "stop" | "restart" | "pause" | "unpause";

export const api = {
  machineStatus: () => invoke<MachineStatus>("machine_status"),
  machineConfig: () => invoke<MachineConfig | null>("get_machine_config"),
  defaultMachineConfig: () => invoke<MachineConfig>("default_machine_config"),
  setupOptions: () => invoke<SetupOptions>("setup_options"),
  validateMachineConfig: (config: MachineConfig) => invoke<void>("validate_machine_config", { config }),
  machineAction: (action: MachineAction) => invoke<void>(`machine_${action}`),
  runChecks: (installDir: string | null, engine: EngineId | null) => invoke<Check[]>("run_checks", { installDir, engine }),
  containerEngines: () => invoke<InstalledEngine[]>("container_engines"),
  checkInstallDir: (dir: string) => invoke<void>("check_install_dir", { dir }),
  installStart: (config: MachineConfig, password: string, iso: string | null) => invoke<void>("install_start", { config, password, iso }),
  installStatus: () => invoke<InstallStatus>("install_status"),
  installCancel: () => invoke<void>("install_cancel"),
  installReset: () => invoke<void>("install_reset"),
  openBrowserView: () => invoke<void>("open_browser_view"),
  openDesktop: () => invoke<void>("open_desktop"),
  machineInfo: () => invoke<MachineInfo>("machine_info"),
  machineLive: () => invoke<Live>("machine_live"),
  syncClock: () => invoke<boolean>("sync_clock"),
  appsLoad: () => invoke<AppsView>("apps_load"),
  appsRefresh: () => invoke<AppsView>("apps_refresh"),
  appLaunch: (id: string) => invoke<void>("app_launch", { id }),
  appSetFavourite: (id: string, favourite: boolean) => invoke<void>("app_set_favourite", { id, favourite }),
  customAppSave: (input: CustomAppInput) => invoke<AppsView>("custom_app_save", { input }),
  customAppRemove: (id: string) => invoke<AppsView>("custom_app_remove", { id }),
  appIconFromFile: (path: string) => invoke<string>("app_icon_from_file", { path }),
  appIconFromWindows: (path: string) => invoke<string | null>("app_icon_from_windows", { path }),
  containerLog: (lines: number) => invoke<string>("container_log", { lines }),
  appLog: () => invoke<string>("get_app_log"),
  machineChange: (change: MachineChange) => invoke<void>("machine_change", { change }),
  smartcardService: () => invoke<boolean>("smartcard_service"),
  hostResources: () => invoke<HostResources>("host_resources"),
  usbList: () => invoke<UsbView>("usb_list"),
  usbSet: (row: { vendor_id: number; product_id: number; name: string }, on: boolean) =>
    invoke<void>("usb_set", { vendorId: row.vendor_id, productId: row.product_id, name: row.name, on }),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (on: boolean) => invoke<void>("set_autostart", { on }),
  winappsConf: () => invoke<WinappsConf>("get_winapps_conf"),
  previewWinappsSync: () => invoke<Change[]>("preview_winapps_sync"),
  machineRemove: (deleteData: boolean) => invoke<void>("machine_remove", { deleteData }),
  guestUpdate: () => invoke<GuestUpdateResult>("guest_update"),
  guestUpdateFiles: () => invoke<ManualGuestUpdate>("guest_update_files"),
  appVersion: () => invoke<string>("app_version"),
  checkUpdate: () => invoke<AppUpdate | null>("check_update"),
  installUpdate: (version: string) => invoke<void>("install_update", { version }),
  cancelUpdate: () => invoke<void>("cancel_update"),
  openProjectPage: (url: string) => invoke<void>("open_project_page", { url }),
  syncWinappsConf: () => invoke<Change[]>("sync_winapps_conf"),
};

/** An error from the Rust side is a plain string. */
export function errorText(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
}

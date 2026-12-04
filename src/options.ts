// The editions and languages the wizard offers, asked of the Rust side once so
// the window keeps no copy of the lists.
import { api, type SetupOptions } from "./api";

let loaded: SetupOptions | null = null;
let loading: Promise<SetupOptions> | null = null;

export function loadOptions(): Promise<SetupOptions> {
  loading ??= api.setupOptions().then((o) => (loaded = o));
  return loading;
}

/** The name shown for a container program id, "Podman" or "Docker" (the id itself until the lists have loaded). */
export function engineName(id: string): string {
  return loaded?.engines.find(([e]) => e === id)?.[1] ?? id;
}

/** The name shown for an edition id (the id itself until the lists have loaded). */
export function editionName(id: string): string {
  return loaded?.editions.find(([e]) => e === id)?.[1] ?? id;
}

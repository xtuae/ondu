import { invoke, addPluginListener } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Route = "direct" | "snowflake" | "webTunnel" | "obfs4" | "custom";

export type Status =
  | { state: "disconnected" }
  | { state: "connecting"; progress: number; message: string }
  | { state: "connected"; proxyAddr: string; tun: boolean }
  | { state: "error"; message: string };

export interface Settings {
  route: { route: Route; bridgeLines: string[]; ptBinary: string | null };
  proxyPort: number;
  systemProxy: boolean;
  exitCountry: string | null;
}

export interface Region {
  code: string;
  name: string;
  exits: number;
  stableExits: number;
  exitShare: number;
  rating: "excellent" | "good" | "limited" | "unavailable";
}

export interface Stats {
  bytesUp: number;
  bytesDown: number;
  activeConnections: number;
  totalConnections: number;
}

export interface Snapshot {
  status: Status;
  stats: Stats;
  settings: Settings;
  platform: string;
  fullTunnel: boolean;
  /** Desktop: whether Ondu currently has the OS proxy pointed at itself. */
  systemProxyActive: boolean;
}

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  /** Resolves to a warning to show the user (e.g. system proxy not set), or null. */
  connect: () => invoke<string | null>("connect"),
  disconnect: () => invoke<void>("disconnect"),
  newIdentity: () => invoke<void>("new_identity"),
  regions: () => invoke<Region[]>("regions"),
  onStatus: (cb: (s: Status) => void): Promise<UnlistenFn> => listen<Status>("status", (e) => cb(e.payload)),
  /** Android: the user turned the VPN off in system settings. */
  onVpnRevoked: async (cb: () => void) => {
    try {
      return await addPluginListener("vpn", "revoked", cb);
    } catch {
      return null; // desktop: plugin has no native side
    }
  },
};

export const ROUTES: { id: Route; name: string; blurb: string }[] = [
  { id: "direct", name: "Direct", blurb: "Fastest. Connects straight to Tor relays." },
  { id: "snowflake", name: "Snowflake", blurb: "Looks like a video call. Works in most censored countries." },
  { id: "webTunnel", name: "WebTunnel", blurb: "Looks like ordinary HTTPS browsing. Needs bridge lines." },
  { id: "obfs4", name: "obfs4", blurb: "Scrambled traffic to unlisted bridges. Needs bridge lines." },
  { id: "custom", name: "Custom", blurb: "Paste any bridge lines you received." },
];

export function formatBytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
}

/** Featured exit locations (two-letter codes as used by Tor's GeoIP). */
export const EXITS: { code: string | null; name: string; flag: string }[] = [
  { code: null, name: "Fastest", flag: "⚡" },
  { code: "us", name: "United States", flag: "🇺🇸" },
  { code: "gb", name: "United Kingdom", flag: "🇬🇧" },
  { code: "sg", name: "Singapore", flag: "🇸🇬" },
  { code: "ae", name: "UAE", flag: "🇦🇪" },
  { code: "ru", name: "Russia", flag: "🇷🇺" },
  { code: "de", name: "Germany", flag: "🇩🇪" },
  { code: "nl", name: "Netherlands", flag: "🇳🇱" },
  { code: "ch", name: "Switzerland", flag: "🇨🇭" },
];

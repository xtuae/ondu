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
  notifications: boolean;
  launchAtLogin: boolean;
  connectOnLaunch: boolean;
  showInDock: boolean;
  autoUpdate: boolean;
  /** Android: package names of apps that skip Tor so calls work. */
  callApps: string[];
  /** Android: carry voice/video calls (UDP) through Tor to a call relay. On by default. */
  calls: boolean;
  /** Android: custom call relay "IP:port"; null uses Ondu's built-in relay. */
  callRelay: string | null;
}

export interface CallApp {
  package: string;
  name: string;
}

export interface IpInfo {
  ip: string;
  isTor: boolean;
  countryCode?: string | null;
  country?: string | null;
}

export interface UpdateInfo {
  version: string;
  notes?: string | null;
  /** Release page to download from (Android: no built-in updater). */
  url?: string | null;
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
  version: string;
  update: UpdateInfo | null;
  defaultCallRelay: string;
}

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  /** Resolves to a warning to show the user (e.g. system proxy not set), or null. */
  connect: () => invoke<string | null>("connect"),
  disconnect: () => invoke<void>("disconnect"),
  newIdentity: () => invoke<void>("new_identity"),
  regions: () => invoke<Region[]>("regions"),
  checkUpdate: () => invoke<UpdateInfo | null>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
  openLink: (url: string) => invoke<void>("open_link", { url }),
  myIp: () => invoke<IpInfo>("my_ip"),
  callApps: () => invoke<CallApp[]>("call_apps"),
  /** Resolves to the round-trip time in ms. */
  testRelay: (address: string) => invoke<number>("test_relay", { address }),
  on: <T,>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> => listen<T>(event, (e) => cb(e.payload)),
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

/** Exit locations offered in the app (two-letter codes as used by Tor's GeoIP), grouped by region.
 *  Europe is ordered by how many stable Tor exits each country had on 1 Dec 2026. */
export type Exit = { code: string | null; name: string; flag: string; region: string };
export const EXITS: Exit[] = [
  { code: null, name: "Fastest", flag: "⚡", region: "" },
  { code: "nl", name: "Netherlands", flag: "🇳🇱", region: "Europe" },
  { code: "de", name: "Germany", flag: "🇩🇪", region: "Europe" },
  { code: "se", name: "Sweden", flag: "🇸🇪", region: "Europe" },
  { code: "at", name: "Austria", flag: "🇦🇹", region: "Europe" },
  { code: "fr", name: "France", flag: "🇫🇷", region: "Europe" },
  { code: "no", name: "Norway", flag: "🇳🇴", region: "Europe" },
  { code: "ro", name: "Romania", flag: "🇷🇴", region: "Europe" },
  { code: "ch", name: "Switzerland", flag: "🇨🇭", region: "Europe" },
  { code: "dk", name: "Denmark", flag: "🇩🇰", region: "Europe" },
  { code: "lu", name: "Luxembourg", flag: "🇱🇺", region: "Europe" },
  { code: "bg", name: "Bulgaria", flag: "🇧🇬", region: "Europe" },
  { code: "it", name: "Italy", flag: "🇮🇹", region: "Europe" },
  { code: "fi", name: "Finland", flag: "🇫🇮", region: "Europe" },
  { code: "gb", name: "United Kingdom", flag: "🇬🇧", region: "Europe" },
  { code: "ru", name: "Russia", flag: "🇷🇺", region: "Europe" },
  { code: "us", name: "United States", flag: "🇺🇸", region: "Americas" },
  { code: "sg", name: "Singapore", flag: "🇸🇬", region: "Asia & Middle East" },
  { code: "ae", name: "UAE", flag: "🇦🇪", region: "Asia & Middle East" },
];

/** EXITS split into region groups, in order. */
export const EXIT_GROUPS: { region: string; exits: Exit[] }[] = EXITS.reduce((groups, x) => {
  const g = groups.find((g) => g.region === x.region);
  if (g) g.exits.push(x);
  else groups.push({ region: x.region, exits: [x] });
  return groups;
}, [] as { region: string; exits: Exit[] }[]);

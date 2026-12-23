import type { Summary } from "./api";
import { appOf } from "./filter";

/** Like `HostList` of the proxy: `*` stands for any characters. */
export function covers(pattern: string, host: string): boolean {
  const parts = pattern.trim().toLowerCase().split("*");
  const escaped = parts.map((part) => part.replace(/[.+?^${}()|[\]\\]/g, "\\$&"));
  return pattern.trim() !== "" && new RegExp(`^${escaped.join(".*")}$`, "s").test(host.toLowerCase());
}

export const parseHosts = (text: string) => [...new Set(text.split(/[\s,]+/).filter(Boolean))];

export interface AppHosts {
  app: string;
  count: number;
  hosts: { name: string; count: number }[];
}

/** Which app went to which hosts. Apps with the most requests come first. */
export function byApp(flows: Iterable<Summary>): AppHosts[] {
  const apps = new Map<string, Map<string, number>>();
  for (const flow of flows) {
    const app = appOf(flow);
    let hosts = apps.get(app);
    if (!hosts) apps.set(app, (hosts = new Map()));
    hosts.set(flow.host, (hosts.get(flow.host) ?? 0) + 1);
  }
  return [...apps]
    .map(([app, hosts]) => ({
      app,
      count: [...hosts.values()].reduce((sum, n) => sum + n, 0),
      hosts: [...hosts]
        .map(([name, count]) => ({ name, count }))
        .sort((a, b) => (a.name < b.name ? -1 : 1)),
    }))
    .sort((a, b) => b.count - a.count || (a.app < b.app ? -1 : 1));
}

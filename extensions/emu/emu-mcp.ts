// emu-mcp — bridges ~/.omp/agent/mcp.json and <cwd>/.mcp.json into stock pi's native MCP registry.
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { announce, isSubagent, loadEmuSettings } from "./lib/emu.ts";

export type McpServerConfig = {
	command?: string;
	args?: string[];
	cwd?: string;
	env?: Record<string, string>;
	url?: string;
	headers?: Record<string, string>;
	transport?: string;
	enabled?: boolean;
};

/** Reads `{ mcpServers: { ... } }` from candidate config files (later files override earlier ones). */
export function discoverMcpBridgeConfigs(
	cwd: string,
	home = homedir(),
	includeProjectConfig = true,
): Record<string, McpServerConfig> {
	const files = [join(home, ".omp", "agent", "mcp.json")];
	if (includeProjectConfig) {
		files.push(join(cwd, ".mcp.json"));
	}
	const merged: Record<string, McpServerConfig> = {};
	for (const file of files) {
		if (!existsSync(file)) continue;
		try {
			const parsed = JSON.parse(readFileSync(file, "utf8"));
			const servers = parsed?.mcpServers ?? parsed?.servers;
			if (!servers || typeof servers !== "object") continue;
			for (const [name, cfg] of Object.entries<any>(servers)) {
				if (!cfg || typeof cfg !== "object") continue;
				if (cfg.enabled === false || cfg.disabled === true) {
					delete merged[name];
					continue;
				}
				if (typeof cfg.command === "string" || typeof cfg.url === "string") {
					merged[name] = cfg as McpServerConfig;
				}
			}
		} catch {
			/* skip unreadable mcp.json */
		}
	}
	return merged;
}

export default function (pi: any) {
	if (isSubagent()) return;
	announce(pi, "emu-mcp");

	pi.on("session_start", async (_event: any, ctx: any) => {
		if (typeof pi.registerMcpServer !== "function") return;
		const existing = new Set<string>();
		try {
			const current = pi.getMcpServers?.();
			if (Array.isArray(current)) {
				for (const item of current) {
					if (typeof item === "string") existing.add(item);
					else if (typeof item?.name === "string") existing.add(item.name);
				}
			} else if (current && typeof current === "object") {
				for (const k of Object.keys(current)) existing.add(k);
			}
		} catch {
			/* ignore */
		}

		const settings = loadEmuSettings(process.env);
		const bridged = discoverMcpBridgeConfigs(
			ctx?.cwd ?? process.cwd(),
			homedir(),
			settings.tools.mcpProjectConfig,
		);
		for (const [name, cfg] of Object.entries(bridged)) {
			if (existing.has(name)) continue;
			try {
				pi.registerMcpServer(name, cfg);
			} catch {
				/* skip incompatible entry without failing startup */
			}
		}
	});
}

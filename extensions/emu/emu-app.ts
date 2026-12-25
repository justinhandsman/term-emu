// emu-app — first-class tool for TermEmu surfaces, backed by the loopback app bridge.
import { announce, bridge, text } from "./lib/emu.ts";

export type Route = { method: "GET" | "POST"; path: string; body?: unknown };

/** Maps a `termemu` action to its bridge HTTP route. */
export function routeFor(action: string, a: Record<string, any> = {}): Route | { error: string } {
	switch (action) {
		case "state":
			return { method: "GET", path: "/state" };
		case "navigate":
			return a.target
				? { method: "POST", path: "/navigate", body: { target: a.target } }
				: { error: "navigate needs target" };
		case "notify":
			return a.title
				? { method: "POST", path: "/notify", body: pick(a, ["title", "body", "is_error"]) }
				: { error: "notify needs title" };
		case "open_file":
			return a.path
				? { method: "POST", path: "/editor/open", body: pick(a, ["path", "line"]) }
				: { error: "open_file needs path" };
		case "open_diff":
			return { method: "POST", path: "/diff/open", body: {} };
		case "terminal_run":
			return a.command
				? { method: "POST", path: "/terminal/run", body: pick(a, ["command", "new_tab"]) }
				: { error: "terminal_run needs command" };
		default:
			return { error: `unknown action '${action}'` };
	}
}

function pick(src: Record<string, any>, keys: string[]) {
	const out: Record<string, unknown> = {};
	for (const k of keys) if (src[k] !== undefined) out[k] = src[k];
	return out;
}

export const ACTIONS = [
	"state",
	"navigate",
	"notify",
	"open_file",
	"open_diff",
	"terminal_run",
] as const;

export default function (pi: any) {
	announce(pi, "emu-app");

	pi.registerTool({
		name: "termemu",
		label: "TermEmu",
		description:
			"Inspect or control TermEmu workspace surfaces. Actions: " +
			ACTIONS.join(", ") +
			". Pass action-specific fields in `args` (e.g. navigate: {target: 'editor'|'files'|'search'|'git'|'diff'|'terminal'|'agent'}; open_file: {path, line}; terminal_run: {command, new_tab}; notify: {title, body, is_error}).",
		parameters: {
			type: "object",
			properties: {
				action: { type: "string", enum: [...ACTIONS], description: "TermEmu surface action to invoke" },
				args: {
					type: "object",
					description: "Action-specific arguments",
					additionalProperties: true,
				},
			},
			required: ["action"],
		},
		async execute(_id: string, params: any) {
			const route = routeFor(params.action, params.args ?? {});
			if ("error" in route) return text(`Error: ${route.error}`, { ok: false });
			const res = await bridge(route.method, route.path, route.body);
			const body = JSON.stringify(res.data ?? null, null, 2);
			return text(res.ok ? body : `Bridge error (${res.status}): ${body}`, {
				ok: res.ok,
				status: res.status,
				data: res.data,
			});
		},
	});
}

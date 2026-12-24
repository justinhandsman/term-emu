// emu-app — first-class tool for TermEmu surfaces, backed by the loopback app bridge.
import { announce, bridge, text } from "./lib/emu.ts";

export type Route = { method: "GET" | "POST"; path: string; body?: unknown };

const qs = (args: Record<string, unknown>, keys: string[]) => {
	const p = keys
		.filter((k) => args[k] !== undefined && args[k] !== "")
		.map((k) => `${k}=${encodeURIComponent(String(args[k]))}`);
	return p.length ? `?${p.join("&")}` : "";
};

const DESIGN_TARGET = ["space_id", "design_id", "artboard_id"];

/** Maps a `termemu` action to its bridge HTTP route. */
export function routeFor(
	action: string,
	a: Record<string, any> = {},
	paneId = process.env.TERMEMU_AGENT_PANE_ID,
): Route | { error: string } {
	switch (action) {
		case "state":
			return { method: "GET", path: "/state" };
		case "navigate":
			return a.target ? { method: "POST", path: "/navigate", body: { target: a.target } } : { error: "navigate needs target" };
		case "kanban_list":
			return { method: "GET", path: `/kanban/tasks${qs(a, ["column", "assignee", "search"])}` };
		case "kanban_create":
			return a.title
				? { method: "POST", path: "/kanban/tasks", body: pick(a, ["title", "description", "column", "priority", "assignee", "labels"]) }
				: { error: "kanban_create needs title" };
		case "kanban_update":
			return a.task_id
				? { method: "POST", path: "/kanban/tasks/update", body: pick(a, ["task_id", "title", "description", "column", "priority", "assignee"]) }
				: { error: "kanban_update needs task_id" };
		case "inbox_list":
			return { method: "GET", path: `/inbox${qs(a, ["source"])}` };
		case "inbox_notify":
			return a.title ? { method: "POST", path: "/inbox/notify", body: pick(a, ["title", "body", "is_error"]) } : { error: "inbox_notify needs title" };
		case "notes_list":
			return { method: "GET", path: "/notes/list" };
		case "note_write":
			return a.title && a.content !== undefined
				? { method: "POST", path: "/notes/write", body: pick(a, ["title", "content", "open"]) }
				: { error: "note_write needs title and content" };
		case "open_file":
			return a.path ? { method: "POST", path: "/editor/open", body: pick(a, ["path", "line"]) } : { error: "open_file needs path" };
		case "open_url": {
			if (!a.url) return { error: "open_url needs url" };
			const agentPaneId = paneId?.trim();
			return {
				method: "POST",
				path: "/browser/open",
				body: agentPaneId ? { url: a.url, pane_id: agentPaneId } : { url: a.url },
			};
		}
		case "open_diff":
			return { method: "POST", path: "/diff/open", body: {} };
		case "whiteboard_mermaid":
			return a.mermaid ? { method: "POST", path: "/whiteboard/mermaid", body: pick(a, ["mermaid", "board_name"]) } : { error: "whiteboard_mermaid needs mermaid" };
		case "design_list":
			return designRoute("list", a, paneId, [], ["space_id"]);
		case "design_inspect":
			return designRoute("inspect", a, paneId, DESIGN_TARGET);
		case "design_create":
			return designRoute("create", a, paneId, ["artboard_title", "html"], ["space_id", "design_id", "design_title", "viewport"]);
		case "design_update":
			return designRoute("update", a, paneId, [...DESIGN_TARGET, "revision", "html"]);
		case "design_capture":
			return designRoute("capture", a, paneId, [...DESIGN_TARGET, "revision"], ["viewport"]);
		default:
			return { error: `unknown action '${action}'` };
	}
}

function pick(src: Record<string, any>, keys: string[]) {
	const out: Record<string, unknown> = {};
	for (const k of keys) if (src[k] !== undefined) out[k] = src[k];
	return out;
}

function designRoute(
	action: string,
	args: Record<string, any>,
	paneId: string | undefined,
	required: string[],
	optional?: string[],
): Route | { error: string } {
	const missing = required.filter((key) => typeof args[key] !== "string" || !args[key].trim());
	if (missing.length) return { error: `design_${action} needs ${missing.join(", ")}` };
	const body = pick(args, optional ? [...required, ...optional] : required);
	const agentPaneId = paneId?.trim();
	if (agentPaneId) body.pane_id = agentPaneId;
	return { method: "POST", path: `/design/${action}`, body };
}

export const ACTIONS = [
	"state", "navigate", "kanban_list", "kanban_create", "kanban_update", "inbox_list", "inbox_notify",
	"notes_list", "note_write", "open_file", "open_url", "open_diff", "whiteboard_mermaid",
	"design_list", "design_inspect", "design_create", "design_update", "design_capture",
] as const;

export default function (pi: any) {
	announce(pi, "emu-app");

	pi.registerTool({
		name: "termemu",
		label: "TermEmu",
		description:
			"Read or change TermEmu workspace surfaces. Actions: " +
			ACTIONS.join(", ") +
			". Pass action-specific fields in `args` (e.g. kanban_create: {title, column, priority}; note_write: {title, content}; open_file: {path, line}). " +
			"Design Studio: `design_list` discovers space, design, and artboard IDs. `design_inspect` takes {space_id, design_id, artboard_id} and returns HTML and its revision. " +
			"`design_create` takes {artboard_title, html} and optionally space_id. Choose an existing design by design_id, or use design_title to find or create a design by title. On create, viewport applies only to new designs. " +
			"`design_update` takes {space_id, design_id, artboard_id, revision, html} and replaces the HTML only. Inspect again if the revision is stale. " +
			"`design_capture` takes {space_id, design_id, artboard_id, revision} and returns a PNG image of the saved artboard. Pass viewport to capture another size without changing the design.",
		parameters: {
			type: "object",
			properties: {
				action: { type: "string", enum: [...ACTIONS], description: "TermEmu surface action to invoke" },
				args: {
					type: "object",
					description: "Action-specific arguments",
					properties: {
						space_id: { type: "string", minLength: 1, description: "Studio space ID from design_list; required for inspect, update, and capture" },
						design_id: { type: "string", minLength: 1, description: "Design ID; optional on create, required for inspect, update, and capture" },
						artboard_id: { type: "string", minLength: 1, description: "Artboard ID; required for inspect, update, and capture" },
						revision: { type: "string", minLength: 1, description: "Saved artboard revision from inspect, create, or update; required for update and capture" },
						html: { type: "string", minLength: 1, description: "Complete artboard HTML; required for create or update" },
						artboard_title: { type: "string", minLength: 1, description: "New artboard title; required for create" },
						design_title: { type: "string", minLength: 1, description: "Find or create a design by title on create; omit if using design_id" },
						viewport: { type: "string", enum: ["desktop", "tablet", "mobile"], description: "Optional viewport for a new design or a one-time capture override" },
					},
					additionalProperties: true,
				},
			},
			required: ["action"],
		},
		async execute(_id: string, params: any) {
			const route = routeFor(params.action, params.args ?? {});
			if ("error" in route) return text(`Error: ${route.error}`, { ok: false });
			const res = await bridge(route.method, route.path, route.body);
			if (res.ok && params.action === "design_capture") {
				const { png_base64: image, html: _html, ...data } = res.data ?? {};
				if (typeof image !== "string" || !image) {
					return text("Bridge error: design_capture returned no PNG image", { ok: false, status: res.status, data });
				}
				return {
					content: [
						{ type: "text", text: JSON.stringify(data, null, 2) },
						{ type: "image", data: image, mimeType: "image/png" },
					],
					details: { ok: true, status: res.status, data },
				};
			}
			const body = JSON.stringify(res.data ?? null, null, 2);
			return text(res.ok ? body : `Bridge error (${res.status}): ${body}`, { ok: res.ok, status: res.status, data: res.data });
		},
	});
}

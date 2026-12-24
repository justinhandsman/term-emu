// emu-workflows — reusable multi-step Markdown workflows in .term-emu/workflows/ and ~/.config/term-emu/workflows/.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { announce, emit, slugify, text } from "./lib/emu.ts";

export type Workflow = {
	slug: string;
	name: string;
	description: string;
	scope: "workspace" | "global";
	path: string;
	body: string;
};

export function workspaceWorkflowDir(cwd: string): string {
	return join(cwd, ".term-emu", "workflows");
}

export function globalWorkflowDir(home = homedir()): string {
	return join(home, ".config", "term-emu", "workflows");
}

function parseWorkflowFile(path: string, file: string, scope: "workspace" | "global"): Workflow {
	const raw = readFileSync(path, "utf8");
	const slug = file.replace(/\.md$/i, "");
	let name = slug;
	let description = "";
	let body = raw.trim();
	const m = raw.match(/^---\n([\s\S]*?)\n---\n+([\s\S]*)$/);
	if (m) {
		body = m[2].trim();
		const nameMatch = m[1].match(/^name:\s*(.*)$/m);
		const descMatch = m[1].match(/^description:\s*(.*)$/m);
		if (nameMatch) {
			try {
				name = JSON.parse(nameMatch[1].trim());
			} catch {
				name = nameMatch[1].trim() || name;
			}
		}
		if (descMatch) {
			try {
				description = JSON.parse(descMatch[1].trim());
			} catch {
				description = descMatch[1].trim();
			}
		}
	}
	if (!description) {
		description = body.split("\n").find((l) => l.trim() && !l.trim().startsWith("#"))?.trim().slice(0, 140) ?? "";
	}
	return { slug, name, description, scope, path, body };
}

export function loadWorkflows(cwd: string, globalDir = globalWorkflowDir()): Workflow[] {
	const bySlug = new Map<string, Workflow>();
	const dirs: [string, "global" | "workspace"][] = [
		[globalDir, "global"],
		[workspaceWorkflowDir(cwd), "workspace"],
	];
	for (const [dir, scope] of dirs) {
		if (!existsSync(dir)) continue;
		for (const file of readdirSync(dir).filter((f) => f.endsWith(".md")).sort()) {
			const wf = parseWorkflowFile(join(dir, file), file, scope);
			bySlug.set(wf.slug, wf);
		}
	}
	return [...bySlug.values()].sort((a, b) => a.slug.localeCompare(b.slug));
}

export function saveWorkflow(cwd: string, name: string, description: string, body: string): Workflow {
	const dir = workspaceWorkflowDir(cwd);
	mkdirSync(dir, { recursive: true });
	const slug = slugify(name);
	const file = `${slug}.md`;
	const path = join(dir, file);
	const front = `---\nname: ${JSON.stringify(name)}\ndescription: ${JSON.stringify(description)}\n---\n\n`;
	writeFileSync(path, `${front}${body.trim()}\n`);
	return { slug, name, description, scope: "workspace", path, body: body.trim() };
}

export function renderWorkflow(workflow: Workflow, variables: Record<string, string> = {}): string {
	return workflow.body.replace(/\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}/g, (_match, key: string) => {
		return Object.prototype.hasOwnProperty.call(variables, key) ? variables[key] : `{{${key}}}`;
	});
}

export default function (pi: any) {
	announce(pi, "emu-workflows");

	pi.registerTool({
		name: "workflow_list",
		label: "List workflows",
		description: "List reusable multi-step Markdown workflows in .term-emu/workflows/ and ~/.config/term-emu/workflows/.",
		parameters: { type: "object", properties: {} },
		async execute(_id: string, _params: any, _s: any, _u: any, ctx: any) {
			const workflows = loadWorkflows(ctx?.cwd ?? process.cwd());
			if (!workflows.length) {
				return text("No workflows found. Use workflow_save to create one in .term-emu/workflows/.", { count: 0, workflows: [] });
			}
			const summary = workflows
				.map((w) => `- ${w.slug} (${w.scope}): ${w.name}${w.description ? ` — ${w.description}` : ""}`)
				.join("\n");
			return text(summary, {
				count: workflows.length,
				workflows: workflows.map(({ slug, name, description, scope }) => ({ slug, name, description, scope })),
			});
		},
	});

	pi.registerTool({
		name: "workflow_run",
		label: "Load workflow",
		description: "Load a named workflow and substitute optional {{variable}} placeholders so you can execute its steps.",
		parameters: {
			type: "object",
			properties: {
				name: { type: "string", minLength: 1, description: "Workflow slug or name" },
				variables: {
					type: "object",
					additionalProperties: { type: "string" },
					description: "Values for {{key}} placeholders",
				},
			},
			required: ["name"],
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const workflows = loadWorkflows(ctx?.cwd ?? process.cwd());
			const needle = params.name.trim().toLowerCase();
			const wf = workflows.find((w) => w.slug.toLowerCase() === needle || w.name.toLowerCase() === needle);
			if (!wf) {
				const available = workflows.map((w) => w.slug).join(", ") || "(none)";
				return text(`Workflow "${params.name}" not found. Available: ${available}`, { found: false });
			}
			const rendered = renderWorkflow(wf, params.variables ?? {});
			emit(ctx, "emu.workflow", { slug: wf.slug, name: wf.name, state: "running" });
			return text(`# Workflow: ${wf.name}\n\n${rendered}`, { found: true, slug: wf.slug, name: wf.name, scope: wf.scope });
		},
	});

	pi.registerTool({
		name: "workflow_save",
		label: "Save workflow",
		description: "Create or update a reusable Markdown workflow in .term-emu/workflows/<slug>.md.",
		parameters: {
			type: "object",
			properties: {
				name: { type: "string", minLength: 1, description: "Workflow name" },
				description: { type: "string", description: "Short workflow summary" },
				body: { type: "string", minLength: 1, description: "Markdown workflow steps (may contain {{variable}} placeholders)" },
			},
			required: ["name", "body"],
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const wf = saveWorkflow(ctx?.cwd ?? process.cwd(), params.name, params.description ?? "", params.body);
			return text(`Saved workflow "${wf.name}" (.term-emu/workflows/${wf.slug}.md)`, { slug: wf.slug, path: wf.path });
		},
	});

	pi.registerCommand?.("workflow", {
		description: "List available Emu workspace workflows",
		handler: async (_args: string, ctx: any) => {
			const workflows = loadWorkflows(ctx?.cwd ?? process.cwd());
			const msg = workflows.length
				? `Emu workflows: ${workflows.map((w) => w.slug).join(", ")}`
				: "No workflows yet — add .md files to .term-emu/workflows/ or ask Emu to save one.";
			ctx.ui.notify(msg, "info");
		},
	});
}

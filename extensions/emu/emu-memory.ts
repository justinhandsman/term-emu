// emu-memory — durable per-workspace memory in <cwd>/.term-emu/memory/
// Supports Markdown Graph (default), Local SQLite (via bun:sqlite when available), or Off,
// plus Auto-Learn prompt nudging via TERMEMU_EMU_SETTINGS_FILE.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { announce, appendSystemPrompt, isSubagent, loadEmuSettings, slugify, text } from "./lib/emu.ts";

export type Memory = { file: string; title: string; tags: string[]; body: string };

export function memoryDir(cwd: string): string {
	return join(cwd, ".term-emu", "memory");
}

function isMemoryOff(backend: string): boolean {
	return backend.trim().toLowerCase() === "off";
}

function isSqliteBackend(backend: string): boolean {
	return backend.trim().toLowerCase().includes("sqlite");
}

async function openSqliteDb(cwd: string): Promise<any | null> {
	try {
		const mod = await import("bun:sqlite");
		const Database = mod?.Database;
		if (!Database) return null;
		const dir = memoryDir(cwd);
		mkdirSync(dir, { recursive: true });
		const db = new Database(join(dir, "memory.sqlite"));
		db.run(
			"CREATE TABLE IF NOT EXISTS memories (slug TEXT PRIMARY KEY, title TEXT NOT NULL, tags TEXT NOT NULL, body TEXT NOT NULL, updated TEXT NOT NULL)",
		);
		return db;
	} catch {
		return null;
	}
}

export function saveMemory(cwd: string, title: string, content: string, tags: string[] = []): string {
	const dir = memoryDir(cwd);
	mkdirSync(dir, { recursive: true });
	const file = `${slugify(title)}.md`;
	const front = `---\ntitle: ${JSON.stringify(title)}\ntags: ${JSON.stringify(tags)}\nupdated: ${new Date().toISOString()}\n---\n\n`;
	writeFileSync(join(dir, file), `${front}${content.trim()}\n`);
	return file;
}

export async function saveMemoryWithBackend(
	cwd: string,
	title: string,
	content: string,
	tags: string[] = [],
	backend = "Markdown Graph",
): Promise<string> {
	if (isSqliteBackend(backend)) {
		const db = await openSqliteDb(cwd);
		if (db) {
			try {
				const slug = slugify(title);
				db.query(
					"INSERT INTO memories (slug, title, tags, body, updated) VALUES (?, ?, ?, ?, ?) ON CONFLICT(slug) DO UPDATE SET title=excluded.title, tags=excluded.tags, body=excluded.body, updated=excluded.updated",
				).run(slug, title, JSON.stringify(tags), content.trim(), new Date().toISOString());
				return `memory.sqlite#${slug}`;
			} finally {
				db.close?.();
			}
		}
	}
	return saveMemory(cwd, title, content, tags);
}

export function loadMemories(cwd: string): Memory[] {
	const dir = memoryDir(cwd);
	if (!existsSync(dir)) return [];
	const out: Memory[] = [];
	for (const file of readdirSync(dir).filter((f) => f.endsWith(".md")).sort()) {
		const raw = readFileSync(join(dir, file), "utf8");
		const m = raw.match(/^---\n([\s\S]*?)\n---\n+([\s\S]*)$/);
		let title = file.replace(/\.md$/, "");
		let tags: string[] = [];
		let body = raw;
		if (m) {
			body = m[2].trim();
			const t = m[1].match(/^title:\s*(.*)$/m);
			const g = m[1].match(/^tags:\s*(.*)$/m);
			try {
				if (t) title = JSON.parse(t[1]);
			} catch {
				title = t?.[1] ?? title;
			}
			try {
				if (g) tags = JSON.parse(g[1]);
			} catch {
				tags = [];
			}
		}
		out.push({ file, title, tags, body });
	}
	return out;
}

export async function loadMemoriesWithBackend(cwd: string, backend = "Markdown Graph"): Promise<Memory[]> {
	const md = loadMemories(cwd);
	if (!isSqliteBackend(backend)) return md;
	const db = await openSqliteDb(cwd);
	if (!db) return md;
	try {
		const rows = db.query("SELECT slug, title, tags, body FROM memories ORDER BY updated ASC").all() as Array<{
			slug: string;
			title: string;
			tags: string;
			body: string;
		}>;
		const byTitle = new Map<string, Memory>();
		for (const item of md) byTitle.set(item.title.toLowerCase(), item);
		for (const row of rows) {
			let parsedTags: string[] = [];
			try {
				const t = JSON.parse(row.tags);
				if (Array.isArray(t)) parsedTags = t.map(String);
			} catch {
				/* ignore */
			}
			byTitle.set(row.title.toLowerCase(), {
				file: `memory.sqlite#${row.slug}`,
				title: row.title,
				tags: parsedTags,
				body: row.body,
			});
		}
		return [...byTitle.values()];
	} finally {
		db.close?.();
	}
}

export function searchMemories(memories: Memory[], query: string): Memory[] {
	const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
	if (!terms.length) return memories;
	return memories
		.map((m) => {
			const hay = `${m.title} ${m.tags.join(" ")} ${m.body}`.toLowerCase();
			return { m, score: terms.reduce((n, t) => n + (hay.includes(t) ? 1 : 0), 0) };
		})
		.filter((x) => x.score > 0)
		.sort((a, b) => b.score - a.score)
		.map((x) => x.m);
}

export default function (pi: any) {
	announce(pi, "emu-memory");

	pi.on("before_agent_start", async (event: any, ctx: any) => {
		if (isSubagent(ctx)) return;
		const settings = loadEmuSettings(process.env);
		if (isMemoryOff(settings.memory.backend)) return;

		const memories = await loadMemoriesWithBackend(ctx?.cwd ?? process.cwd(), settings.memory.backend);
		const notes: string[] = [];
		if (memories.length > 0) {
			const index = memories
				.slice(-20)
				.map((m) => `- ${m.title}${m.tags.length ? ` [${m.tags.join(", ")}]` : ""}`)
				.join("\n");
			notes.push(`Workspace memory (${settings.memory.backend}; use memory_search to read details, memory_save to add):\n${index}`);
		}
		if (settings.memory.autoLearn) {
			notes.push(
				"Auto-Learn is enabled: when you discover durable project conventions, build/test commands, or recurring pitfalls worth remembering across sessions, proactively call `memory_save`.",
			);
		}
		if (!notes.length) return;
		return {
			systemPrompt: appendSystemPrompt(event.systemPrompt, notes.join("\n\n")),
		};
	});

	pi.registerTool({
		name: "memory_save",
		label: "Save memory",
		description: "Save a durable note about this workspace (decisions, conventions, gotchas) for future sessions.",
		parameters: {
			type: "object",
			properties: {
				title: { type: "string", minLength: 1, description: "Short memory title" },
				content: { type: "string", minLength: 1, description: "Markdown body to remember" },
				tags: { type: "array", maxItems: 8, items: { type: "string" }, description: "Optional topic tags" },
			},
			required: ["title", "content"],
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const settings = loadEmuSettings(process.env);
			if (isMemoryOff(settings.memory.backend)) {
				return text("Workspace memory is disabled (Memory Backend = Off in Emu Settings).", { disabled: true });
			}
			const file = await saveMemoryWithBackend(
				ctx?.cwd ?? process.cwd(),
				params.title,
				params.content,
				params.tags ?? [],
				settings.memory.backend,
			);
			return text(`Saved memory "${params.title}" (.term-emu/memory/${file})`, { file, backend: settings.memory.backend });
		},
	});

	pi.registerTool({
		name: "memory_search",
		label: "Search memory",
		description: "Search saved workspace memories. Empty query lists everything.",
		parameters: {
			type: "object",
			properties: {
				query: { type: "string", description: "Keywords to match (empty lists all)" },
			},
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const settings = loadEmuSettings(process.env);
			if (isMemoryOff(settings.memory.backend)) {
				return text("Workspace memory is disabled (Memory Backend = Off in Emu Settings).", { count: 0, disabled: true });
			}
			const memories = await loadMemoriesWithBackend(ctx?.cwd ?? process.cwd(), settings.memory.backend);
			const hits = searchMemories(memories, params.query ?? "").slice(0, 8);
			if (!hits.length) return text("No matching memories.", { count: 0 });
			return text(hits.map((m) => `## ${m.title}\n${m.body}`).join("\n\n"), { count: hits.length });
		},
	});
}

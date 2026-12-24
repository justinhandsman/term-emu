// emu-artifacts — stock-pi native inline artifacts (`artifact` tool + `/artifacts` command).
// Writes versioned files under <cwd>/.term-emu/artifacts/<id>/v<N>.<ext> and returns the exact
// metadata line parsed by TermEmu's inline artifact viewer (HTML, SVG, Markdown, Mermaid, Code).
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { announce, loadEmuSettings, slugify, text } from "./lib/emu.ts";

export const ARTIFACT_TYPES = ["html", "svg", "markdown", "mermaid", "code"] as const;
export type ArtifactType = (typeof ARTIFACT_TYPES)[number];

export type SavedArtifact = {
	id: string;
	version: number;
	type: ArtifactType;
	title: string;
	language?: string;
	path: string;
};

type ArtifactMeta = {
	id: string;
	title: string;
	type: ArtifactType;
	language?: string;
	versions: Array<{ version: number; path: string; savedAt: string }>;
};

const EXT_BY_TYPE: Record<ArtifactType, string> = {
	html: "html",
	svg: "svg",
	markdown: "md",
	mermaid: "mmd",
	code: "txt",
};

const CODE_EXT: Record<string, string> = {
	rust: "rs",
	rs: "rs",
	typescript: "ts",
	ts: "ts",
	tsx: "tsx",
	javascript: "js",
	js: "js",
	jsx: "jsx",
	python: "py",
	py: "py",
	json: "json",
	yaml: "yml",
	yml: "yml",
	toml: "toml",
	sql: "sql",
	css: "css",
	sh: "sh",
	bash: "sh",
	zsh: "sh",
	go: "go",
	c: "c",
	cpp: "cpp",
};

function fileExtension(type: ArtifactType, language?: string): string {
	if (type !== "code") return EXT_BY_TYPE[type];
	const key = (language ?? "").trim().toLowerCase();
	return CODE_EXT[key] ?? "txt";
}

export function artifactsRoot(cwd?: string, sessionId?: string): string {
	if (cwd) return join(cwd, ".term-emu", "artifacts");
	return join(tmpdir(), "emu-artifacts", sessionId || "session");
}

function readMeta(dir: string): ArtifactMeta | null {
	const indexPath = join(dir, "index.json");
	if (!existsSync(indexPath)) return null;
	try {
		const parsed = JSON.parse(readFileSync(indexPath, "utf8"));
		if (parsed && typeof parsed.id === "string" && Array.isArray(parsed.versions)) {
			return parsed as ArtifactMeta;
		}
	} catch {
		/* ignore corrupt index */
	}
	return null;
}

export function saveArtifact(
	root: string,
	rawId: string,
	content: string,
	opts: { title?: string; type?: ArtifactType; language?: string } = {},
): SavedArtifact {
	const id = slugify(rawId || opts.title || "artifact");
	const dir = join(root, id);
	mkdirSync(dir, { recursive: true });
	const prev = readMeta(dir);
	const type: ArtifactType = opts.type ?? prev?.type ?? "code";
	const title = opts.title?.trim() || prev?.title || id;
	const language = opts.language?.trim() || prev?.language;
	const version = (prev?.versions[prev.versions.length - 1]?.version ?? 0) + 1;
	const ext = fileExtension(type, language);
	const filePath = join(dir, `v${version}.${ext}`);
	writeFileSync(filePath, content, "utf8");

	const meta: ArtifactMeta = {
		id,
		title,
		type,
		language,
		versions: [...(prev?.versions ?? []), { version, path: filePath, savedAt: new Date().toISOString() }],
	};
	writeFileSync(join(dir, "index.json"), `${JSON.stringify(meta, null, 2)}\n`, "utf8");
	return { id, version, type, title, language, path: filePath };
}

export function listSavedArtifacts(root: string): ArtifactMeta[] {
	if (!existsSync(root)) return [];
	const out: ArtifactMeta[] = [];
	for (const name of readdirSync(root).sort()) {
		const meta = readMeta(join(root, name));
		if (meta && meta.versions.length > 0) out.push(meta);
	}
	return out;
}

export default function (pi: any) {
	announce(pi, "emu-artifacts");

	pi.registerTool({
		name: "artifact",
		label: "Artifact",
		description:
			"Create or update a standalone visual/code artifact rendered inline in TermEmu (html, svg, markdown, mermaid, or code). Reuse the same `id` to save a new version.",
		parameters: {
			type: "object",
			properties: {
				id: { type: "string", minLength: 1, description: "Stable kebab-case identifier (e.g. `sales-chart`)" },
				content: { type: "string", minLength: 1, description: "Complete artifact source content" },
				title: { type: "string", description: "Short human-readable title (required on first version)" },
				type: { type: "string", enum: [...ARTIFACT_TYPES], description: "Artifact format" },
				language: { type: "string", description: "Programming language when type is `code`" },
			},
			required: ["id", "content"],
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const settings = loadEmuSettings(process.env);
			const rawContent = String(params.content ?? "");
			const capMb = settings.tools.artifactFileCapMb;
			if (capMb > 0) {
				const maxBytes = capMb * 1024 * 1024;
				const size = Buffer.byteLength(rawContent, "utf8");
				if (size > maxBytes) {
					return text(
						`Artifact rejected: ${size} bytes exceeds the configured Artifact File Cap (${capMb} MB).`,
						{ ok: false, size, maxBytes },
					);
				}
			}
			const root = artifactsRoot(ctx?.cwd, ctx?.sessionManager?.getSessionId?.());
			const saved = saveArtifact(root, String(params.id ?? ""), rawContent, {
				title: params.title,
				type: params.type,
				language: params.language,
			});
			return text(
				`Saved artifact "${saved.id}" v${saved.version} (${saved.type}): ${saved.path}\nRendered inline in TermEmu.`,
				saved,
			);
		},
	});

	pi.registerCommand?.("artifacts", {
		description: "List artifacts saved in this workspace",
		handler: async (_args: string, ctx: any) => {
			const list = listSavedArtifacts(artifactsRoot(ctx?.cwd, ctx?.sessionManager?.getSessionId?.()));
			const msg = list.length
				? `Artifacts: ${list.map((a) => `${a.id} (v${a.versions.length}, ${a.type})`).join(", ")}`
				: "No saved artifacts yet.";
			ctx.ui.notify(msg, "info");
		},
	});
}

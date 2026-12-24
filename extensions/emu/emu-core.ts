// emu-core — identifies the Emu harness to the model and enforces configurable
// prompts, model/sampling overrides, loop/file/git/bash guards, tool output hygiene,
// context optimization, magic keywords, and handoff docs from TermEmu (/settings).
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, isAbsolute, join, resolve } from "node:path";
import { resolvePolicyMode } from "./emu-permissions.ts";
import {
	announce,
	appendSystemPrompt,
	EMU_VERSION,
	type EmuRuntimeSettings,
	isSubagent,
	loadEmuSettings,
	parseJsonOrCsvList,
} from "./lib/emu.ts";

const MAX_PROMPTS_FILE_BYTES = 512 * 1024;
const MAX_EXTRA_CONTEXT_FILES = 8;
const MAX_EXTRA_CONTEXT_BYTES = 16 * 1024;
const TREE_SKIP_DIRS = new Set([".git", "node_modules", "target", "dist", "build", ".next", ".venv", "__pycache__"]);

export interface EmuPromptConfig {
	version?: number;
	systemPrompt?: string;
	isCustomSystemPrompt?: boolean;
	toolPrompts?: Record<string, string>;
	toolAliases?: Record<string, string[]>;
}

const DEFAULT_EMU_FALLBACK_NOTE = [
	"You are Emu, the built-in coding agent of the TermEmu workspace app (running on stock pi with bundled Emu extensions).",
	"ALWAYS prefer TermEmu's built-in Meridian Browser (`browser` tool) over external browsers (`ego-browser`, Playwright, Chrome, `open`) for opening URLs, QA testing, clicking/filling forms, JS evaluation, and screenshots—only use an external browser when explicitly requested.",
	"You can read and change TermEmu surfaces (Kanban tasks, Inbox, Notes, Design Studio, Whiteboard, Editor) with `termemu`, track multi-step plans with `todo`, run parallel subagents with `task` + `wait` + `steer_subagent`, run background jobs with `bg_run`, store workspace memory with `memory_save`/`memory_search`, and ask structured choices with `emu_ask_user`.",
].join(" ");

const THINKING_RANK: Record<string, number> = {
	off: 0,
	minimal: 1,
	low: 2,
	medium: 3,
	high: 4,
	xhigh: 5,
	max: 6,
};

const RANK_TO_THINKING = ["off", "minimal", "low", "medium", "high", "xhigh", "max"] as const;

export function clampThinkingLevel(desired: string, ceiling: string): string {
	const d = THINKING_RANK[desired.trim().toLowerCase()] ?? 3;
	const c = THINKING_RANK[ceiling.trim().toLowerCase()] ?? 5;
	return RANK_TO_THINKING[Math.min(d, c)] ?? "high";
}

export function splitPromptGuidelines(text: string): string[] {
	return String(text ?? "")
		.replace(/\r\n/g, "\n")
		.split("\n")
		.map((line) => line.trim().replace(/^[-*•]\s+/, "").trim())
		.filter((line) => line.length > 0);
}

export function loadEmuPromptConfig(
	env: Record<string, string | undefined> = process.env,
): EmuPromptConfig | null {
	const filePath = env.TERMEMU_EMU_PROMPTS_FILE?.trim();
	if (!filePath) return null;
	try {
		const st = statSync(filePath);
		if (!st.isFile() || st.size <= 0 || st.size > MAX_PROMPTS_FILE_BYTES) {
			return null;
		}
		const parsed = JSON.parse(readFileSync(filePath, "utf8"));
		if (!parsed || typeof parsed !== "object") return null;
		return parsed as EmuPromptConfig;
	} catch {
		return null;
	}
}

export type MagicKeywordMatches = {
	ultrathink: boolean;
	chillax: boolean;
	orchestrate: boolean;
	workflow: boolean;
};

export function detectMagicKeywords(prompt: string, settings: EmuRuntimeSettings): MagicKeywordMatches {
	if (!settings.interaction.magicKeywords || !prompt) {
		return { ultrathink: false, chillax: false, orchestrate: false, workflow: false };
	}
	return {
		ultrathink: settings.interaction.ultrathinkKeyword && /\bultrathink\b/i.test(prompt),
		chillax: settings.interaction.chillaxKeyword && /\bchillax\b/i.test(prompt),
		orchestrate: settings.interaction.orchestrateKeyword && /\borchestrate\b/i.test(prompt),
		workflow: settings.interaction.workflowKeyword && /\bworkflow\b/i.test(prompt),
	};
}

export function buildWorkspaceTreeSnapshot(cwd: string, maxEntries = 80): string {
	const lines: string[] = [];
	const walk = (dir: string, prefix: string, depth: number) => {
		if (lines.length >= maxEntries || depth > 2) return;
		let entries: { name: string; isDir: boolean }[];
		try {
			entries = readdirSync(dir, { withFileTypes: true })
				.filter((d) => !d.name.startsWith(".") || d.name === ".term-emu")
				.filter((d) => !TREE_SKIP_DIRS.has(d.name))
				.map((d) => ({ name: d.name, isDir: d.isDirectory() }))
				.sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name));
		} catch {
			return;
		}
		for (const entry of entries) {
			if (lines.length >= maxEntries) {
				lines.push(`${prefix}... (truncated)`);
				return;
			}
			lines.push(`${prefix}${entry.name}${entry.isDir ? "/" : ""}`);
			if (entry.isDir && depth < 2) {
				walk(join(dir, entry.name), `${prefix}  `, depth + 1);
			}
		}
	};
	walk(cwd, "", 0);
	return lines.join("\n");
}

export function loadExtraContextFiles(cwd: string, rawList: string): Array<{ path: string; content: string }> {
	const paths = parseJsonOrCsvList(rawList).slice(0, MAX_EXTRA_CONTEXT_FILES);
	const out: Array<{ path: string; content: string }> = [];
	for (const relOrAbs of paths) {
		const abs = isAbsolute(relOrAbs) ? resolve(relOrAbs) : resolve(cwd, relOrAbs);
		try {
			const st = statSync(abs);
			if (!st.isFile() || st.size <= 0) continue;
			const raw = readFileSync(abs, "utf8");
			const bounded =
				Buffer.byteLength(raw, "utf8") > MAX_EXTRA_CONTEXT_BYTES
					? `${raw.slice(0, MAX_EXTRA_CONTEXT_BYTES)}\n... (truncated)`
					: raw;
			out.push({ path: relOrAbs, content: bounded });
		} catch {
			/* ignore unreadable context path */
		}
	}
	return out;
}

export function buildBehaviorDirectives(
	settings: EmuRuntimeSettings,
	modelLabel?: string,
	magic?: MagicKeywordMatches,
): string[] {
	const lines: string[] = [];
	const { mode } = resolvePolicyMode();
	if (mode === "plan") {
		lines.push("Plan mode: analyze the request and give a plan, risks and verification steps. Do not implement, deploy, or continue an earlier build.");
	} else {
		lines.push(
			"Answer questions without starting new work. For implementation requests, carry the requested outcome through verification. Use direct tools for single operations and codemode only when batching or filtering helps.",
			"Track the requested deliverables, constraints and proof of success separately. A deployment, enabling execution, and activating existing records are different actions. Never infer approval for one from another.",
			"Apply steering messages in order, with the latest correction taking precedence. After a status check, continue only authorized work. Respect pauses, cancellations and changes of scope. An explicit skill request has its own stopping point.",
			"Before reporting success, compare the result against every requested outcome. Distinguish local, merged, deployed, and verified states. Report what you checked and any missing proof.",
		);
		if (settings.tasks.goalMode) {
			lines.push("For an active build goal, keep its objective through compaction. Update criteria with goal_update only after checking them. Set status blocked before yielding for approval or a missing prerequisite, paused on a pause request, and complete only after verification. A goal never grants permission.");
		}
	}
	const personality = settings.model.personality.trim().toLowerCase();
	if (personality === "concise") {
		lines.push("Personality (Concise): Keep explanations ultra-brief, bullet-first, and omit redundant narration.");
	} else if (personality === "direct") {
		lines.push("Personality (Direct): Be candid, crisp, and action-oriented; lead immediately with decisions and findings.");
	} else if (personality === "mentor") {
		lines.push("Personality (Mentor): Explain architectural trade-offs and the 'why' clearly alongside concise code changes.");
	} else if (personality === "pragmatic") {
		lines.push("Personality (Pragmatic): Prioritize simple, shippable, well-tested fixes over speculative abstractions.");
	}

	const verbosity = settings.model.textVerbosity.trim().toLowerCase();
	if (verbosity === "high") {
		lines.push("Response verbosity: High — provide thorough reasoning, context, and step-by-step details.");
	} else if (verbosity === "medium") {
		lines.push("Response verbosity: Medium — balance brevity with clear technical explanation.");
	}

	if (settings.model.includeModelInPrompt && modelLabel) {
		lines.push(`Active session model: ${modelLabel}.`);
	}
	if (!settings.model.encourageEdits) {
		lines.push("Bias toward analysis and explicit proposals before modifying repository files unless directly asked to edit.");
	}
	if (!settings.model.listSkillsInPrompt) {
		lines.push("Do not proactively enumerate installed skills unless the user asks about them.");
	}

	if (mode === "plan") return lines;
	const delegation = settings.tasks.preferDelegation.trim().toLowerCase();
	if (delegation === "always" || delegation === "aggressive") {
		lines.push("Delegation policy (Always): Prefer delegating independent investigation or implementation workstreams to parallel `task` subagents whenever feasible.");
	} else if (delegation === "off") {
		lines.push("Delegation policy (Off): Perform work directly in the main session instead of spawning subagents unless explicitly requested.");
	}
	const autoParallel = settings.tasks.autoParallel.trim().toLowerCase();
	if (delegation !== "off" && !settings.tasks.sequentialTaskSteps && autoParallel !== "off" && autoParallel !== "") {
		lines.push(`Auto-parallelism (${settings.tasks.autoParallel}): Fan out independent multi-file investigations or edits across parallel subagents.`);
	}
	if (settings.tasks.sequentialTaskSteps) {
		lines.push("Task execution: Run subagent task steps sequentially rather than in concurrent batches.");
	} else if (!settings.tasks.batchTaskCalls) {
		lines.push("Task execution: Prefer single focused `task` calls rather than large batched `tasks[]` arrays.");
	}
	if (settings.tasks.structuredTaskResults) {
		lines.push("Task results: Request concise structured Markdown sections (Summary, Files Changed, Verification) from subagents.");
	}

	if (magic?.ultrathink) {
		lines.push("Magic keyword `ultrathink` active: Think deeply through edge cases, invariants, failure modes, and architecture before acting.");
	}
	if (magic?.chillax) {
		lines.push("Magic keyword `chillax` active: Keep analysis lightweight, fast, and low-ceremony.");
	}
	if (magic?.orchestrate) {
		lines.push("Magic keyword `orchestrate` active: Decompose the request into parallel subagent workstreams using `task` and coordinate results with `wait`.");
	}
	if (magic?.workflow) {
		lines.push("Magic keyword `workflow` active: Check `workflow_list` first for a matching reusable workflow and run or create one as needed.");
	}

	return lines;
}

const GENERATED_BASENAMES = new Set([
	"Cargo.lock",
	"package-lock.json",
	"yarn.lock",
	"pnpm-lock.yaml",
	"bun.lock",
	"bun.lockb",
	"poetry.lock",
	"Pipfile.lock",
	"composer.lock",
	"Gemfile.lock",
	"go.sum",
]);

const GENERATED_HEADER_RE = /\b(DO NOT EDIT|AUTO-?GENERATED|Code generated by|@generated)\b/i;

export function isAutoGeneratedPathOrContent(rawPath: string, cwd: string): string | null {
	const abs = isAbsolute(rawPath) ? resolve(rawPath) : resolve(cwd, rawPath);
	const base = basename(abs);
	if (GENERATED_BASENAMES.has(base)) {
		return `Refusing to hand-edit lockfile/generated file '${base}' (blockAutoGenerated is enabled).`;
	}
	if (/\.(pb\.go|pb\.ts|pb\.cc|pb\.h|generated\.[a-z]+)$/i.test(base) || /_pb2\.py$/i.test(base)) {
		return `Refusing to hand-edit generated file '${base}' (blockAutoGenerated is enabled).`;
	}
	try {
		if (existsSync(abs) && statSync(abs).isFile()) {
			const head = readFileSync(abs, "utf8").slice(0, 1024);
			const firstLines = head.split(/\r?\n/).slice(0, 8).join("\n");
			if (GENERATED_HEADER_RE.test(firstLines)) {
				return `Refusing to edit auto-generated file '${base}' (header contains generated marker).`;
			}
		}
	} catch {
		/* ignore unreadable file */
	}
	return null;
}

const DESTRUCTIVE_GIT_PATTERNS: Array<{ re: RegExp; reason: string }> = [
	{ re: /\bgit\s+push\b[^|;&]*(\s--force(\s|$)|\s-f(\s|$))/, reason: "Force push (`git push --force`) is blocked by Git Guard." },
	{ re: /\bgit\s+reset\s+--hard\b/, reason: "`git reset --hard` discards uncommitted changes and is blocked by Git Guard." },
	{ re: /\bgit\s+clean\s+-[a-zA-Z]*f/, reason: "`git clean -f` permanently deletes untracked files and is blocked by Git Guard." },
	{ re: /\bgit\s+checkout\s+--\s+\./, reason: "`git checkout -- .` discards working-tree edits and is blocked by Git Guard." },
	{ re: /\bgit\s+restore\s+([^|;&]*\s)?--worktree\s+\./, reason: "`git restore --worktree .` discards working-tree edits and is blocked by Git Guard." },
	{ re: /\bgit\s+branch\s+-D\b/, reason: "`git branch -D` force-deletes a branch and is blocked by Git Guard." },
];

export function detectDestructiveGitCommand(command: string): string | null {
	for (const { re, reason } of DESTRUCTIVE_GIT_PATTERNS) {
		if (re.test(command)) return reason;
	}
	return null;
}

export function detectBashInterceptorRedirect(command: string): string | null {
	const trimmed = command.trim();
	// Only intercept simple single-command read/search invocations (never pipelines/redirects/chains)
	if (!trimmed || /[|><;&`\n]/.test(trimmed)) return null;
	if (/^(cat|head|tail)\s+/.test(trimmed)) {
		return "Bash Interceptor: Use the dedicated `read` tool instead of running `cat`/`head`/`tail` via bash.";
	}
	if (/^(rg|grep|egrep|fgrep)\s+/.test(trimmed)) {
		return "Bash Interceptor: Use the dedicated `grep` tool instead of running `rg`/`grep` via bash.";
	}
	if (/^find\s+/.test(trimmed)) {
		return "Bash Interceptor: Use the dedicated `find` tool instead of running `find` via bash.";
	}
	return null;
}

const SECRET_PATTERNS: Array<{ re: RegExp; replacement: string }> = [
	{ re: /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g, replacement: "[REDACTED_PRIVATE_KEY]" },
	{ re: /\bsk-ant-[A-Za-z0-9_-]{16,}\b/g, replacement: "[REDACTED_ANTHROPIC_KEY]" },
	{ re: /\bsk-(?:proj-)?[A-Za-z0-9_-]{20,}\b/g, replacement: "[REDACTED_API_KEY]" },
	{ re: /\bAIza[0-9A-Za-z_-]{30,}\b/g, replacement: "[REDACTED_GOOGLE_KEY]" },
	{ re: /\bgh[pousr]_[A-Za-z0-9]{20,}\b/g, replacement: "[REDACTED_GITHUB_TOKEN]" },
	{ re: /\bAKIA[0-9A-Z]{16}\b/g, replacement: "[REDACTED_AWS_KEY]" },
	{ re: /(\bBearer\s+)[A-Za-z0-9._-]{24,}\b/g, replacement: "$1[REDACTED_TOKEN]" },
];

export function redactSecrets(input: string): string {
	let out = input;
	for (const { re, replacement } of SECRET_PATTERNS) {
		out = out.replace(re, replacement);
	}
	return out;
}

const ANSI_ESCAPE_RE = /\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-Z\\-_])/g;

export function minimizeShellOutput(input: string): string {
	return input
		.replace(ANSI_ESCAPE_RE, "")
		.replace(/\r\n/g, "\n")
		.replace(/\n{4,}/g, "\n\n\n");
}

export function capLineColumns(input: string, maxCols: number): string {
	if (!Number.isFinite(maxCols) || maxCols <= 0) return input;
	const lines = input.split("\n");
	let changed = false;
	const out = lines.map((line) => {
		if (line.length <= maxCols) return line;
		changed = true;
		const omitted = line.length - maxCols;
		return `${line.slice(0, maxCols)}… [truncated ${omitted} chars]`;
	});
	return changed ? out.join("\n") : input;
}

export function spillOversizedToolOutput(
	input: string,
	toolCallId: string,
	settings: EmuRuntimeSettings,
): { text: string; spilledPath?: string } {
	const spillBytes = Math.max(0, settings.tools.artifactSpillKb) * 1024;
	if (spillBytes <= 0) return { text: input };
	const totalBytes = Buffer.byteLength(input, "utf8");
	if (totalBytes <= spillBytes) return { text: input };

	const dir = join(tmpdir(), `emu-spill-${process.pid}`);
	mkdirSync(dir, { recursive: true });
	const safeId = (toolCallId || `out-${Date.now()}`).replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 48);
	const spillPath = join(dir, `${safeId}.log`);
	writeFileSync(spillPath, input, "utf8");

	const headBytes = Math.max(1024, (settings.tools.artifactHeadKb || 20) * 1024);
	const tailBytes = Math.max(1024, (settings.tools.artifactTailKb || 20) * 1024);
	const tailLinesLimit = Math.max(20, settings.tools.artifactTailLines || 500);

	const buf = Buffer.from(input, "utf8");
	const headStr = buf.subarray(0, Math.min(headBytes, buf.length)).toString("utf8");
	let tailStr = buf.subarray(Math.max(0, buf.length - tailBytes)).toString("utf8");
	const tailLines = tailStr.split("\n");
	if (tailLines.length > tailLinesLimit) {
		tailStr = tailLines.slice(-tailLinesLimit).join("\n");
	}
	const summary = [
		headStr.trimEnd(),
		"",
		`... [emu-core spilled ${totalBytes} bytes (cap ${spillBytes} bytes) to ${spillPath}; use \`read\` to inspect full output] ...`,
		"",
		tailStr.trimStart(),
	].join("\n");
	return { text: summary, spilledPath: spillPath };
}

export function applyProviderPayloadSettings(
	payload: unknown,
	model: { provider?: string; api?: string } | undefined,
	settings: EmuRuntimeSettings,
): unknown {
	if (!payload || typeof payload !== "object" || Array.isArray(payload)) return payload;
	const p = payload as Record<string, any>;
	const provider = String(model?.provider ?? "").toLowerCase();
	const api = String(model?.api ?? "").toLowerCase();
	const isAnthropic = provider === "anthropic" || api.includes("anthropic");
	const isOpenAiFamily =
		provider === "openai" ||
		provider === "openai-codex" ||
		provider === "azure" ||
		api.includes("openai");
	const isGoogle = provider === "google" || provider === "google-vertex" || api.includes("google");
	const isBedrock = provider === "amazon-bedrock" || api.includes("bedrock");
	const anthropicThinkingActive = isAnthropic && Boolean(p.thinking && p.thinking.type !== "disabled");

	let mutated = false;
	const next: Record<string, any> = { ...p };

	const { temperature, topP, topK, presencePenalty } = settings.model;
	if (temperature !== null && temperature !== undefined && Number.isFinite(temperature)) {
		if (isGoogle) {
			const cfgKey = next.config ? "config" : "generationConfig";
			next[cfgKey] = { ...(next[cfgKey] ?? {}), temperature };
			mutated = true;
		} else if (isBedrock) {
			next.inferenceConfig = { ...(next.inferenceConfig ?? {}), temperature };
			mutated = true;
		} else if (!anthropicThinkingActive) {
			next.temperature = temperature;
			mutated = true;
		}
	}
	if (topP !== null && topP !== undefined && Number.isFinite(topP)) {
		if (isGoogle) {
			const cfgKey = next.config ? "config" : "generationConfig";
			next[cfgKey] = { ...(next[cfgKey] ?? {}), topP };
			mutated = true;
		} else if (isBedrock) {
			next.inferenceConfig = { ...(next.inferenceConfig ?? {}), topP };
			mutated = true;
		} else if (!anthropicThinkingActive) {
			next.top_p = topP;
			mutated = true;
		}
	}
	if (topK !== null && topK !== undefined && Number.isFinite(topK)) {
		if (isGoogle) {
			const cfgKey = next.config ? "config" : "generationConfig";
			next[cfgKey] = { ...(next[cfgKey] ?? {}), topK };
			mutated = true;
		} else if (isAnthropic) {
			next.top_k = topK;
			mutated = true;
		}
	}
	if (presencePenalty !== null && presencePenalty !== undefined && Number.isFinite(presencePenalty) && isOpenAiFamily) {
		if (!Array.isArray(next.input)) {
			next.presence_penalty = presencePenalty;
			mutated = true;
		}
	}

	if (isOpenAiFamily) {
		const tier = settings.model.serviceTierOpenai.trim().toLowerCase();
		if (tier === "priority" || tier === "flex" || tier === "auto" || tier === "default") {
			next.service_tier = tier;
			mutated = true;
		}
		// OpenAI Responses API supports `text.verbosity` and `reasoning.summary`
		if (Array.isArray(next.input)) {
			const verb = settings.model.textVerbosity.trim().toLowerCase();
			if (verb === "low" || verb === "medium" || verb === "high") {
				if (!next.text?.verbosity) {
					next.text = { ...(next.text ?? {}), verbosity: verb };
					mutated = true;
				}
			}
			if (settings.model.omitThinkingSummaries && next.reasoning && typeof next.reasoning === "object" && "summary" in next.reasoning) {
				const r = { ...next.reasoning };
				delete r.summary;
				next.reasoning = r;
				mutated = true;
			}
		}
	}

	if (isAnthropic) {
		const tier = settings.model.serviceTierAnthropic.trim().toLowerCase();
		if (tier === "auto" || tier === "priority") {
			next.service_tier = "auto";
			mutated = true;
		} else if (tier === "standard" || tier === "standard_only") {
			next.service_tier = "standard_only";
			mutated = true;
		}
	}

	return mutated ? next : payload;
}

export function optimizeContextMessages(messages: any[], settings: EmuRuntimeSettings): any[] | undefined {
	if (!Array.isArray(messages) || messages.length < 4) return undefined;
	if (!settings.context.supersedeStaleReads && !settings.context.elideUneventfulResults) return undefined;

	// Build a lookup from toolCallId -> { toolName, args } from assistant toolCall blocks
	const callMeta = new Map<string, { name: string; args: Record<string, any> }>();
	for (const msg of messages) {
		if (msg?.role === "assistant" && Array.isArray(msg.content)) {
			for (const block of msg.content) {
				if (block?.type === "toolCall" && typeof block.id === "string") {
					callMeta.set(block.id, {
						name: String(block.name ?? ""),
						args: (block.arguments && typeof block.arguments === "object" ? block.arguments : {}) as Record<string, any>,
					});
				}
			}
		}
	}

	// Track latest index per identical `read(path, offset, limit)` and latest `todo` snapshot
	const latestReadIdx = new Map<string, number>();
	let latestTodoIdx = -1;
	for (let i = 0; i < messages.length; i++) {
		const msg = messages[i];
		if (msg?.role !== "toolResult" || msg?.isError) continue;
		const toolName = String(msg.toolName ?? callMeta.get(msg.toolCallId)?.name ?? "");
		if (toolName === "read") {
			const args = callMeta.get(msg.toolCallId)?.args ?? {};
			const p = String(args.path ?? args.file_path ?? "");
			if (p) {
				const key = `${p}::${args.offset ?? ""}::${args.limit ?? ""}`;
				latestReadIdx.set(key, i);
			}
		} else if (toolName === "todo") {
			latestTodoIdx = i;
		}
	}

	let changed = false;
	const recentCutoff = Math.max(0, messages.length - 6);
	const out = messages.map((msg, idx) => {
		if (msg?.role !== "toolResult" || msg?.isError || idx >= recentCutoff) return msg;
		const toolName = String(msg.toolName ?? callMeta.get(msg.toolCallId)?.name ?? "");

		if (settings.context.supersedeStaleReads && toolName === "read") {
			const args = callMeta.get(msg.toolCallId)?.args ?? {};
			const p = String(args.path ?? args.file_path ?? "");
			const key = `${p}::${args.offset ?? ""}::${args.limit ?? ""}`;
			if (p && latestReadIdx.get(key) !== undefined && latestReadIdx.get(key)! > idx) {
				changed = true;
				return {
					...msg,
					content: [{ type: "text", text: `[Superseded by a newer read of ${p}]` }],
				};
			}
		}

		if (settings.context.elideUneventfulResults && toolName === "todo" && latestTodoIdx > idx) {
			changed = true;
			return {
				...msg,
				content: [{ type: "text", text: "[Superseded by a newer todo update]" }],
			};
		}

		return msg;
	});

	return changed ? out : undefined;
}

export function applyEmuPromptsToEvent(
	event: any,
	cfg: EmuPromptConfig | null,
	settings: EmuRuntimeSettings = loadEmuSettings({}),
	extra: { cwd?: string; modelLabel?: string; magic?: MagicKeywordMatches } = {},
): { systemPrompt: string } | undefined {
	const opts = event?.systemPromptOptions;
	const directives = buildBehaviorDirectives(settings, extra.modelLabel, extra.magic);
	const treeSnapshot =
		settings.model.includeWorkspaceTree && extra.cwd ? buildWorkspaceTreeSnapshot(extra.cwd) : "";
	const extraFiles = extra.cwd ? loadExtraContextFiles(extra.cwd, settings.context.extraContextFiles) : [];

	if (opts && typeof opts === "object") {
		const sysPrompt = cfg?.systemPrompt?.trim();
		if (sysPrompt) {
			opts.customPrompt = sysPrompt;
		} else {
			opts.sections = opts.sections && typeof opts.sections === "object" ? opts.sections : {};
			opts.sections.emu_harness = DEFAULT_EMU_FALLBACK_NOTE;
		}

		if (directives.length > 0) {
			opts.sections = opts.sections && typeof opts.sections === "object" ? opts.sections : {};
			opts.sections.emu_behavior = directives.map((d) => `- ${d}`).join("\n");
		}
		if (treeSnapshot) {
			opts.sections = opts.sections && typeof opts.sections === "object" ? opts.sections : {};
			opts.sections.workspace_tree = `Workspace directory layout:\n\`\`\`\n${treeSnapshot}\n\`\`\``;
		}
		if (extraFiles.length > 0) {
			opts.sections = opts.sections && typeof opts.sections === "object" ? opts.sections : {};
			opts.sections.extra_context_files = extraFiles
				.map((f) => `### ${f.path}\n${f.content}`)
				.join("\n\n");
		}

		if (cfg?.toolPrompts && typeof cfg.toolPrompts === "object") {
			if (!opts.toolGuidelines || typeof opts.toolGuidelines !== "object") {
				opts.toolGuidelines = {};
			}
			const selected = Array.isArray(opts.selectedTools)
				? new Set<string>(opts.selectedTools.map(String))
				: null;
			const toolSectionLines: string[] = [];

			for (const [toolId, rawText] of Object.entries(cfg.toolPrompts)) {
				const bullets = splitPromptGuidelines(rawText);
				if (bullets.length === 0) continue;
				const aliasList = cfg.toolAliases?.[toolId];
				const targets =
					Array.isArray(aliasList) && aliasList.length > 0 ? aliasList : [toolId];

				const activeTargets = selected
					? targets.filter((t) => selected.has(t))
					: targets;
				for (const target of targets) {
					opts.toolGuidelines[target] = [...bullets];
				}
				const effectiveTargets = activeTargets.length > 0 ? activeTargets : selected ? [] : targets;
				if (effectiveTargets.length > 0) {
					const heading =
						effectiveTargets.length > 1
							? `${toolId} (${effectiveTargets.join(", ")})`
							: effectiveTargets[0];
					toolSectionLines.push(
						`## ${heading}\n${bullets.map((b) => `- ${b}`).join("\n")}`,
					);
				}
			}

			if (toolSectionLines.length > 0) {
				opts.sections = opts.sections && typeof opts.sections === "object" ? opts.sections : {};
				opts.sections.tool_call_prompts = [
					"Follow these per-tool call guidelines whenever invoking the corresponding tool:",
					"",
					toolSectionLines.join("\n\n"),
				].join("\n");
			}
		}

		// Mutate systemPromptOptions in place without returning `systemPrompt` so stock `pi`
		// preserves native prompt caching and structured section diffing across turns.
		return undefined;
	}

	// Legacy / non-systemPromptOptions fallback (also exercised by string-only mocks).
	const parts: string[] = [];
	const sysPrompt = cfg?.systemPrompt?.trim();
	parts.push(sysPrompt || DEFAULT_EMU_FALLBACK_NOTE);
	if (directives.length > 0) {
		parts.push(`# Emu Behavior\n${directives.map((d) => `- ${d}`).join("\n")}`);
	}
	if (treeSnapshot) {
		parts.push(`# Workspace Tree\n\`\`\`\n${treeSnapshot}\n\`\`\``);
	}
	if (extraFiles.length > 0) {
		parts.push(
			`# Extra Context Files\n${extraFiles.map((f) => `## ${f.path}\n${f.content}`).join("\n\n")}`,
		);
	}
	if (cfg?.toolPrompts && typeof cfg.toolPrompts === "object") {
		const lines: string[] = [];
		for (const [toolId, rawText] of Object.entries(cfg.toolPrompts)) {
			const bullets = splitPromptGuidelines(rawText);
			if (bullets.length === 0) continue;
			lines.push(`- ${toolId}: ${bullets.join(" ")}`);
		}
		if (lines.length > 0) {
			parts.push(`# Tool Call Prompts\n${lines.join("\n")}`);
		}
	}
	return { systemPrompt: appendSystemPrompt(event?.systemPrompt ?? "", parts.join("\n\n")) };
}

function stableArgsSignature(toolName: string, input: unknown): string {
	try {
		if (!input || typeof input !== "object") return `${toolName}:${String(input)}`;
		const keys = Object.keys(input as Record<string, unknown>).sort();
		const norm: Record<string, unknown> = {};
		for (const k of keys) norm[k] = (input as Record<string, unknown>)[k];
		return `${toolName}:${JSON.stringify(norm)}`;
	} catch {
		return toolName;
	}
}

function extractFilePath(input: any): string | undefined {
	const p = input?.path ?? input?.file_path ?? input?.filePath ?? input?.file;
	return typeof p === "string" && p.trim() ? p.trim() : undefined;
}

export interface AutoCompactionDecision {
	shouldCompact: boolean;
	triggerTokens?: number;
	attemptKey?: string;
}

/**
 * Computes the effective token threshold at which auto-compaction should trigger for a model
 * with `contextWindow` tokens, honoring `compactionTokenLimit` (when > 0) or
 * `compactionThresholdPct` (default 35%) and `compaction.reserveTokens`.
 */
export function computeCompactionTriggerTokens(
	contextWindow: number,
	settings: EmuRuntimeSettings,
): number | null {
	if (!settings.compaction?.enabled || !Number.isFinite(contextWindow) || contextWindow <= 1024) {
		return null;
	}
	const pct = Math.max(0, Math.min(95, Math.floor(Number(settings.context?.compactionThresholdPct) || 0)));
	const tokenLimit = Math.max(0, Math.floor(Number(settings.context?.compactionTokenLimit) || 0));
	const requested = tokenLimit || (pct > 0 ? Math.floor((contextWindow * pct) / 100) : contextWindow);
	const reserve = Math.max(0, Math.floor(Number(settings.compaction?.reserveTokens) || 0));
	return Math.max(1024, Math.min(requested, contextWindow - reserve));
}

function estimateContentChars(content: unknown): number {
	if (typeof content === "string") return content.length;
	if (!Array.isArray(content)) return 0;
	let chars = 0;
	for (const block of content) {
		if (!block || typeof block !== "object") continue;
		if (typeof (block as any).text === "string") chars += (block as any).text.length;
		else if (typeof (block as any).thinking === "string") chars += (block as any).thinking.length;
		else if ((block as any).type === "image") chars += 4800;
		else if ((block as any).type === "toolCall") {
			chars += String((block as any).name ?? "").length + JSON.stringify((block as any).arguments ?? {}).length;
		}
	}
	return chars;
}

function inspectBranchSinceLastCompaction(branchEntries: unknown[]): {
	cutPointCount: number;
	estimatedTokens: number;
	endsWithCompaction: boolean;
} {
	if (branchEntries.length === 0) {
		return { cutPointCount: 0, estimatedTokens: 0, endsWithCompaction: false };
	}
	const last = branchEntries[branchEntries.length - 1] as any;
	if (last?.type === "compaction") {
		return { cutPointCount: 0, estimatedTokens: 0, endsWithCompaction: true };
	}
	let startIdx = 0;
	for (let i = branchEntries.length - 1; i >= 0; i--) {
		if ((branchEntries[i] as any)?.type === "compaction") {
			startIdx = i + 1;
			break;
		}
	}
	let cutPointCount = 0;
	let estimatedTokens = 0;
	for (let i = startIdx; i < branchEntries.length; i++) {
		const entry = branchEntries[i] as any;
		if (!entry || typeof entry !== "object") continue;
		if (entry.type === "message" && entry.message && typeof entry.message === "object") {
			const msg = entry.message;
			const role = String(msg.role ?? "");
			if (role === "user" || role === "assistant" || role === "custom" || role === "bashExecution" || role === "branchSummary") {
				cutPointCount += 1;
			}
			if (role === "bashExecution" && msg.excludeFromContext) continue;
			const chars =
				role === "bashExecution"
					? String(msg.command ?? "").length + String(msg.output ?? "").length
					: role === "branchSummary" || role === "compactionSummary"
						? String(msg.summary ?? "").length
						: estimateContentChars(msg.content);
			estimatedTokens += Math.ceil(chars / 4);
		} else if (entry.type === "custom_message") {
			cutPointCount += 1;
			estimatedTokens += Math.ceil(estimateContentChars(entry.content) / 4);
		} else if (entry.type === "branch_summary") {
			cutPointCount += 1;
			estimatedTokens += Math.ceil(String(entry.summary ?? "").length / 4);
		}
	}
	return { cutPointCount, estimatedTokens, endsWithCompaction: false };
}

/**
 * Decides whether `emu-core`'s `agent_settled` safety net should trigger compaction when stock `pi`'s
 * native threshold compaction did not already compact (e.g. unmapped model or `sync_to_pi_json: false`).
 */
export function shouldTriggerEmuAutoCompaction(
	usage: { tokens: number | null; contextWindow: number; percent: number | null } | undefined,
	branchEntries: unknown[] | undefined,
	settings: EmuRuntimeSettings,
	lastAttemptKey: string | null,
): AutoCompactionDecision {
	if (!usage || typeof usage.tokens !== "number" || !Number.isFinite(usage.tokens) || usage.tokens <= 0) {
		return { shouldCompact: false };
	}
	const triggerTokens = computeCompactionTriggerTokens(usage.contextWindow, settings);
	if (triggerTokens === null || usage.tokens <= triggerTokens) {
		return { shouldCompact: false };
	}
	const keepRecent = Math.max(1024, Math.floor(Number(settings.compaction?.keepRecentTokens) || 20000));
	// Reserve-only mode uses Pi's global keepRecentTokens without a model override.
	const hasLimit = settings.context.compactionTokenLimit > 0 || settings.context.compactionThresholdPct > 0;
	const effectiveKeep = hasLimit ? Math.min(keepRecent, Math.floor(triggerTokens / 2)) : keepRecent;
	if (Array.isArray(branchEntries)) {
		const info = inspectBranchSinceLastCompaction(branchEntries);
		if (info.endsWithCompaction || info.cutPointCount < 2) {
			return { shouldCompact: false };
		}
		// Require message history since the last compaction to exceed keepRecentTokens so
		// `prepareCompaction` has older messages to summarize and won't fail with "session too small".
		if (info.estimatedTokens <= effectiveKeep) {
			return { shouldCompact: false };
		}
	} else if (usage.tokens <= effectiveKeep) {
		return { shouldCompact: false };
	}
	const attemptKey = `${Array.isArray(branchEntries) ? branchEntries.length : -1}:${usage.tokens}`;
	if (lastAttemptKey && attemptKey === lastAttemptKey) {
		return { shouldCompact: false };
	}
	return { shouldCompact: true, triggerTokens, attemptKey };
}

export default function (pi: any) {
	announce(pi, "emu-core");

	const seenReadFiles = new Set<string>();
	let lastCallSig = "";
	let consecutiveSameCalls = 0;
	let lastAutoCompactAttemptKey: string | null = null;

	const syncDisabledTools = (settings: EmuRuntimeSettings) => {
		if (typeof pi.getActiveTools !== "function" || typeof pi.setActiveTools !== "function") return;
		const disabled = new Set<string>();
		if (!settings.shell.bashEnabled) disabled.add("bash");
		if (!settings.tools.grep) disabled.add("grep");
		if (!settings.tools.glob) disabled.add("find");
		if (!settings.tools.todos) disabled.add("todo");
		if (!settings.tools.ask) disabled.add("emu_ask_user");
		if (!settings.tools.browser) disabled.add("browser");
		if (disabled.size === 0) return;
		try {
			const active: string[] = pi.getActiveTools();
			const filtered = active.filter((name) => !disabled.has(name));
			if (filtered.length !== active.length) {
				pi.setActiveTools(filtered);
			}
		} catch {
			/* ignore when runtime does not expose active tools yet */
		}
	};

	pi.on("session_start", async () => {
		seenReadFiles.clear();
		lastCallSig = "";
		consecutiveSameCalls = 0;
		lastAutoCompactAttemptKey = null;
		syncDisabledTools(loadEmuSettings(process.env));
		try {
			pi.setLabel?.("Emu");
		} catch {
			/* ignore when session is ephemeral */
		}
	});

	pi.on("before_agent_start", async (event: any, ctx: any) => {
		lastCallSig = "";
		consecutiveSameCalls = 0;
		if (isSubagent(ctx)) return;

		const settings = loadEmuSettings(process.env);
		syncDisabledTools(settings);

		const promptText = typeof event?.prompt === "string" ? event.prompt : "";
		const magic = detectMagicKeywords(promptText, settings);
		if (magic.ultrathink) {
			const target = clampThinkingLevel("xhigh", settings.model.autoThinkingCeiling);
			try {
				pi.setThinkingLevel?.(target);
			} catch {
				/* ignore */
			}
		} else if (magic.chillax) {
			try {
				pi.setThinkingLevel?.("low");
			} catch {
				/* ignore */
			}
		}

		const cfg = loadEmuPromptConfig(process.env);
		const modelLabel = ctx?.model
			? `${ctx.model.provider ? `${ctx.model.provider}/` : ""}${ctx.model.id}`
			: undefined;
		return applyEmuPromptsToEvent(event, cfg, settings, {
			cwd: ctx?.cwd ?? process.cwd(),
			modelLabel,
			magic,
		});
	});

	pi.on("before_provider_request", async (event: any, ctx: any) => {
		const settings = loadEmuSettings(process.env);
		return applyProviderPayloadSettings(event?.payload, ctx?.model, settings);
	});

	pi.on("context", async (event: any) => {
		const settings = loadEmuSettings(process.env);
		const optimized = optimizeContextMessages(event?.messages, settings);
		return optimized ? { messages: optimized } : undefined;
	});

	pi.on("session_compact", async (event: any, ctx: any) => {
		lastAutoCompactAttemptKey = null;
		const settings = loadEmuSettings(process.env);
		if (!settings.context.saveHandoffDocs) return;
		const summary = String(event?.compactionEntry?.summary ?? "").trim();
		if (!summary) return;
		try {
			const cwd = ctx?.cwd ?? process.cwd();
			const dir = join(cwd, ".term-emu", "handoffs");
			mkdirSync(dir, { recursive: true });
			const stamp = new Date().toISOString().replace(/[:.]/g, "-");
			writeFileSync(
				join(dir, `handoff-${stamp}.md`),
				`# Session Compaction Handoff (${new Date().toISOString()})\n\n${summary}\n`,
				"utf8",
			);
		} catch {
			/* never fail compaction on disk errors */
		}
	});

	pi.on("tool_call", async (event: any, ctx: any) => {
		const settings = loadEmuSettings(process.env);
		const cwd = ctx?.cwd ?? process.cwd();
		const toolName = String(event?.toolName ?? "");
		const input = event?.input;

		// 1. Disabled tool gates
		if (toolName === "bash" && !settings.shell.bashEnabled) {
			return { block: true, reason: "Bash tool is disabled in Emu Settings (Shell -> Bash Tool)." };
		}
		if (toolName === "grep" && !settings.tools.grep) {
			return { block: true, reason: "Grep tool is disabled in Emu Settings (Tools -> Grep)." };
		}
		if (toolName === "find" && !settings.tools.glob) {
			return { block: true, reason: "Find/Glob tool is disabled in Emu Settings (Tools -> Glob)." };
		}
		if (toolName === "todo" && !settings.tools.todos) {
			return { block: true, reason: "Todos tool is disabled in Emu Settings (Tools -> Todos)." };
		}
		if (toolName === "emu_ask_user" && !settings.tools.ask) {
			return { block: true, reason: "Ask tool is disabled in Emu Settings (Tools -> Ask)." };
		}
		if (toolName === "browser" && !settings.tools.browser) {
			return { block: true, reason: "Browser tool is disabled in Emu Settings (Tools -> Browser)." };
		}

		// 2. Tool-call loop guard
		if (settings.model.loopGuard && settings.model.toolCallLoopGuard) {
			const sig = stableArgsSignature(toolName, input);
			if (sig === lastCallSig) {
				consecutiveSameCalls += 1;
				if (consecutiveSameCalls >= 3) {
					const reminder = settings.model.loopGuardToolReminder
						? " Inspect previous tool output and change your approach or arguments."
						: "";
					return {
						block: true,
						reason: `Emu loop guard stopped repeated identical '${toolName}' call (#${consecutiveSameCalls + 1}).${reminder}`,
					};
				}
			} else {
				lastCallSig = sig;
				consecutiveSameCalls = 0;
			}
		}

		// 3. File read/edit/write guards & default read limit
		if (toolName === "read") {
			const p = extractFilePath(input);
			if (p) {
				seenReadFiles.add(isAbsolute(p) ? resolve(p) : resolve(cwd, p));
			}
			if (input && typeof input === "object" && input.limit === undefined && settings.files.defaultReadLimit > 0) {
				input.limit = settings.files.defaultReadLimit;
			}
		} else if (toolName === "write") {
			const p = extractFilePath(input);
			if (p) {
				if (settings.files.blockAutoGenerated) {
					const reason = isAutoGeneratedPathOrContent(p, cwd);
					if (reason) return { block: true, reason };
				}
				seenReadFiles.add(isAbsolute(p) ? resolve(p) : resolve(cwd, p));
			}
		} else if (toolName === "edit") {
			const p = extractFilePath(input);
			if (p) {
				const abs = isAbsolute(p) ? resolve(p) : resolve(cwd, p);
				if (settings.files.blockAutoGenerated) {
					const reason = isAutoGeneratedPathOrContent(p, cwd);
					if (reason) return { block: true, reason };
				}
				if (settings.files.enforceSeenLineGuard && existsSync(abs) && !seenReadFiles.has(abs)) {
					return {
						block: true,
						reason: `Seen-line guard: read '${p}' before calling \`edit\` so your patch matches the current file contents.`,
					};
				}
			}
		}

		// 4. Grep default context lines
		if (toolName === "grep" && input && typeof input === "object" && input.context === undefined) {
			const ctxLines = Math.max(settings.tools.grepContextBefore || 0, settings.tools.grepContextAfter || 0);
			if (ctxLines > 0) {
				input.context = ctxLines;
			}
		}

		// 5. Bash timeout, Git Guard, and Bash Interceptor
		if (toolName === "bash" && input && typeof input === "object") {
			const command = String(input.command ?? "");
			if (settings.shell.gitGuard) {
				const reason = detectDestructiveGitCommand(command);
				if (reason) return { block: true, reason };
			}
			if (settings.shell.bashInterceptor) {
				const reason = detectBashInterceptorRedirect(command);
				if (reason) return { block: true, reason };
			}
			if (settings.tools.maxToolTimeoutSecs > 0) {
				const cur = Number(input.timeout);
				if (!Number.isFinite(cur) || cur <= 0 || cur > settings.tools.maxToolTimeoutSecs) {
					input.timeout = settings.tools.maxToolTimeoutSecs;
				}
			}
		}

		return undefined;
	});

	pi.on("tool_result", async (event: any) => {
		const settings = loadEmuSettings(process.env);
		if (!Array.isArray(event?.content) || event.content.length === 0) return undefined;

		const toolName = String(event?.toolName ?? "");
		let modified = false;
		const nextContent = event.content.map((block: any) => {
			if (!block || block.type !== "text" || typeof block.text !== "string") return block;
			let txt = block.text;
			if (toolName === "bash" && settings.shell.shellMinimizer) {
				txt = minimizeShellOutput(txt);
			}
			if (settings.providers.hideSecrets) {
				txt = redactSecrets(txt);
			}
			if (settings.tools.outputColumnCap > 0) {
				txt = capLineColumns(txt, settings.tools.outputColumnCap);
			}
			if (settings.tools.artifactSpillKb > 0) {
				txt = spillOversizedToolOutput(txt, String(event.toolCallId ?? ""), settings).text;
			}
			if (txt !== block.text) {
				modified = true;
				return { ...block, text: txt };
			}
			return block;
		});

		if (!modified) return undefined;
		return {
			content: nextContent,
			...(event.structuredContent !== undefined ? { structuredContent: event.structuredContent } : {}),
		};
	});

	// Safety net: if stock `pi`'s native auto-compaction did not trigger (e.g. a newly discovered /
	// proxy model without a `compaction.modelOverrides` entry or `sync_to_pi_json: false`), check the
	// live threshold once the agent loop has finished (`agent_settled` extension hooks are awaited
	// before the RPC `agent_settled` event is emitted and before stdin closes, and never abort turns).
	pi.on("agent_settled", async (event: any, ctx: any) => {
		if (event?.aborted || isSubagent(ctx) || ctx?.hasPendingMessages?.()) return;
		if (typeof ctx?.getContextUsage !== "function" || typeof ctx?.compact !== "function") return;
		const settings = loadEmuSettings(process.env);
		const usage = ctx.getContextUsage();
		const branch =
			typeof ctx.sessionManager?.getBranch === "function" ? ctx.sessionManager.getBranch() : undefined;
		const decision = shouldTriggerEmuAutoCompaction(usage, branch, settings, lastAutoCompactAttemptKey);
		if (!decision.shouldCompact) return;
		lastAutoCompactAttemptKey = decision.attemptKey ?? null;
		await new Promise<void>((resolve) => {
			let finished = false;
			const finish = () => {
				if (!finished) {
					finished = true;
					resolve();
				}
			};
			try {
				ctx.compact({
					onComplete: finish,
					onError: finish,
				});
			} catch {
				finish();
			}
		});
	});

	pi.registerCommand?.("emu", {
		description: "Show the Emu harness version and bundled extensions",
		handler: async (_args: string, ctx: any) => {
			ctx.ui.notify(
				`Emu harness ${EMU_VERSION} (stock pi) \u2014 extensions: emu-core, emu-todo, emu-subagents, emu-background, emu-app, emu-browser, emu-artifacts, emu-ask, emu-permissions, emu-memory, emu-workflows, emu-btw, emu-goal, emu-mcp`,
				"info",
			);
		},
	});
}

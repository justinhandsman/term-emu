// emu-permissions — policy gate on tool calls (deny / ask / allow) with TermEmu approval cards.
//
// Optional user policy: ~/.config/term-emu/emu-policy.json
//   { "disableDefaults": false,
//     "rules": [{ "tool": "bash", "match": "git push", "action": "ask", "reason": "pushes need review" }] }
// Also honors live Emu Settings (`TERMEMU_EMU_SETTINGS_FILE`):
//   - interaction.toolApproval ("Yolo", "Write", "Ask and remember", "Always ask")
//   - interaction.toolApprovalPolicies (JSON map of tool or "tool:substring" -> "allow" | "ask" | "deny")
//   - interaction.restrictedFolders (JSON array or CSV of blocked folders)
//   - shell.allowCompoundCommands (gate chained && / || / ; bash calls outside Yolo mode)
// Set TERMEMU_EMU_POLICY=off to disable the gate.
// TERMEMU_AGENT_MODE=bypass or TERMEMU_TOOL_APPROVAL=yolo skips "ask" (never "deny").
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join, resolve, sep } from "node:path";
import {
	announce,
	type EmuRuntimeSettings,
	loadEmuSettings,
	parseJsonOrCsvList,
	parseJsonRecord,
} from "./lib/emu.ts";

export type Action = "deny" | "ask" | "allow";
export type Rule = { tool?: string; match: string; action: Action; reason?: string; field?: string };
export type Policy = { disableDefaults?: boolean; rules?: Rule[] };
export type Decision = { action: Action; reason?: string } | null;
export type ResolvedPolicyMode = { mode: string; approval: string; isYolo: boolean };

export const DEFAULT_RULES: Rule[] = [
	{ tool: "bash", match: "rm\\s+-[a-zA-Z]*r[a-zA-Z]*f?[a-zA-Z]*\\s+(/|~|\\$HOME)(\\s|$)", action: "deny", reason: "Refusing recursive delete of / or ~" },
	{ tool: "bash", match: ":\\(\\)\\s*\\{", action: "deny", reason: "Fork bomb pattern" },
	{ tool: "bash", match: "\\bmkfs(\\.|\\s)", action: "deny", reason: "Formatting a filesystem" },
	{ tool: "bash", match: "\\bdd\\s+[^|;]*of=/dev/", action: "deny", reason: "Writing directly to a device" },
	{ tool: "bash", match: "git\\s+push\\s+[^|;]*(--force|-f)\\b", action: "ask", reason: "Force push" },
	{ tool: "bash", match: "git\\s+reset\\s+--hard", action: "ask", reason: "Discards uncommitted work" },
	{ tool: "bash", match: "git\\s+clean\\s+-[a-zA-Z]*f", action: "ask", reason: "Deletes untracked files" },
	{ tool: "bash", match: "\\bsudo\\b", action: "ask", reason: "Runs with elevated privileges" },
	{ tool: "bash", match: "(curl|wget)[^|;]*\\|\\s*(sudo\\s+)?(ba|z)?sh\\b", action: "ask", reason: "Pipes a download into a shell" },
];

const SENSITIVE_PATHS = [/(^|\/)\.ssh(\/|$)/, /(^|\/)\.aws(\/|$)/, /(^|\/)\.gnupg(\/|$)/, /(^|\/)\.env(\.|$)/, /id_(rsa|ed25519)/];

export function loadPolicy(path = join(homedir(), ".config", "term-emu", "emu-policy.json")): Policy {
	try {
		if (!existsSync(path)) return {};
		const parsed = JSON.parse(readFileSync(path, "utf8"));
		return parsed && typeof parsed === "object" ? parsed : {};
	} catch {
		return {};
	}
}

function targetPath(input: any): string | undefined {
	const p = input?.path ?? input?.file_path ?? input?.filePath ?? input?.file;
	return typeof p === "string" ? p : undefined;
}

function toolText(toolName: string, input: any): string {
	if (toolName === "bash") return String(input?.command ?? "");
	return targetPath(input) ?? JSON.stringify(input ?? {});
}

function expandPathInput(rawPath: string): string {
	let p = rawPath.trim();
	if (p.startsWith("@")) p = p.slice(1);
	if (p === "~") return homedir();
	if (p.startsWith("~/")) return join(homedir(), p.slice(2));
	return p;
}

function canonicalizePath(rawPath: string, cwd: string): string {
	const expanded = expandPathInput(rawPath);
	const abs = isAbsolute(expanded) ? resolve(expanded) : resolve(cwd, expanded);
	try {
		return realpathSync(abs);
	} catch {
		const parts: string[] = [];
		let cur = abs;
		while (true) {
			const parent = dirname(cur);
			if (parent === cur) return abs;
			parts.unshift(basename(cur));
			cur = parent;
			try {
				return join(realpathSync(cur), ...parts);
			} catch {
				// walk up to nearest existing ancestor
			}
		}
	}
}

export function isCompoundShellCommand(command: string): boolean {
	// Detect unquoted shell chaining operators: &&, ||, ;
	let inSingle = false;
	let inDouble = false;
	for (let i = 0; i < command.length; i++) {
		const ch = command[i];
		if (ch === "\\" && !inSingle) {
			i++;
			continue;
		}
		if (ch === "'" && !inDouble) {
			inSingle = !inSingle;
			continue;
		}
		if (ch === '"' && !inSingle) {
			inDouble = !inDouble;
			continue;
		}
		if (!inSingle && !inDouble) {
			if (ch === ";") return true;
			if ((ch === "&" && command[i + 1] === "&") || (ch === "|" && command[i + 1] === "|")) {
				return true;
			}
		}
	}
	return false;
}

function normalizeApprovalLabel(raw: string): string {
	const lower = raw.trim().toLowerCase();
	if (lower === "yolo") return "yolo";
	if (lower === "write") return "write";
	if (lower === "ask and remember" || lower === "always-ask-cached" || lower === "always_ask_cached") {
		return "always-ask-cached";
	}
	if (lower === "always ask" || lower === "always-ask" || lower === "always_ask") {
		return "always-ask";
	}
	return lower;
}

export function resolvePolicyMode(env: Record<string, string | undefined> = process.env): ResolvedPolicyMode {
	let mode = (env.TERMEMU_AGENT_MODE ?? "").trim().toLowerCase();
	let approval = normalizeApprovalLabel(env.TERMEMU_TOOL_APPROVAL ?? "");
	if (!approval && env.TERMEMU_EMU_SETTINGS_FILE) {
		approval = normalizeApprovalLabel(loadEmuSettings(env).interaction.toolApproval);
	}
	const ctrlDir = env.TERMEMU_EMU_CONTROL_DIR?.trim();
	if (ctrlDir) {
		const modeFile = join(ctrlDir, "policy-mode.json");
		try {
			if (existsSync(modeFile)) {
				const parsed = JSON.parse(readFileSync(modeFile, "utf8"));
				if (parsed && typeof parsed === "object") {
					if (typeof parsed.mode === "string" && parsed.mode.trim()) {
						mode = parsed.mode.trim().toLowerCase();
					}
					if (typeof parsed.toolApproval === "string" && parsed.toolApproval.trim()) {
						approval = normalizeApprovalLabel(parsed.toolApproval);
					}
				}
			}
		} catch {
			/* ignore malformed live policy-mode file */
		}
	}
	const isYolo = mode === "bypass" || (mode !== "plan" && approval === "yolo");
	return { mode, approval, isYolo };
}

/** Evaluates Emu Settings `restrictedFolders` and `toolApprovalPolicies` (exported for tests). */
export function evaluateSettingsPolicies(
	settings: EmuRuntimeSettings,
	toolName: string,
	input: any,
	cwd: string,
): Decision {
	const restricted = parseJsonOrCsvList(settings.interaction.restrictedFolders);
	if (restricted.length > 0) {
		const canonicalRestricted = restricted.map((r) => ({ raw: r, abs: canonicalizePath(r, cwd) }));
		const p = targetPath(input);
		if (p) {
			const abs = canonicalizePath(p, cwd);
			for (const entry of canonicalRestricted) {
				if (abs === entry.abs || abs.startsWith(entry.abs + sep)) {
					return { action: "deny", reason: `Access to restricted folder '${entry.raw}' is blocked` };
				}
			}
		} else if (toolName === "bash") {
			const cmd = String(input?.command ?? "");
			for (const entry of canonicalRestricted) {
				if (cmd.includes(entry.abs) || (entry.raw.length >= 2 && cmd.includes(entry.raw))) {
					return { action: "deny", reason: `Command references restricted folder '${entry.raw}'` };
				}
			}
		}
	}

	const policies = parseJsonRecord(settings.interaction.toolApprovalPolicies);
	const haystack = toolText(toolName, input).toLowerCase();
	const toolLower = toolName.toLowerCase();
	for (const [key, rawAction] of Object.entries(policies)) {
		const act = rawAction.trim().toLowerCase();
		if (act !== "allow" && act !== "ask" && act !== "deny") continue;
		const colonIdx = key.indexOf(":");
		if (colonIdx > 0) {
			const kTool = key.slice(0, colonIdx).trim().toLowerCase();
			const kPattern = key.slice(colonIdx + 1).trim().toLowerCase();
			if ((kTool === "*" || kTool === toolLower) && kPattern && haystack.includes(kPattern)) {
				return { action: act, reason: `Matched tool approval policy '${key}'` };
			}
		} else if (key.trim().toLowerCase() === toolLower || key.trim() === "*") {
			return { action: act, reason: `Matched tool approval policy for '${key}'` };
		}
	}

	return null;
}

/** Pure evaluator, exported for tests. Order: user rules, then defaults, then path checks. */
export function evaluate(policy: Policy, toolName: string, input: any, cwd: string): Decision {
	const rules = [...(policy.rules ?? []), ...(policy.disableDefaults ? [] : DEFAULT_RULES)];
	const haystack = toolText(toolName, input);
	for (const rule of rules) {
		if (rule.tool && rule.tool !== toolName) continue;
		let re: RegExp;
		try {
			re = new RegExp(rule.match, "i");
		} catch {
			continue;
		}
		if (re.test(rule.field ? String(input?.[rule.field] ?? "") : haystack)) {
			return { action: rule.action, reason: rule.reason };
		}
	}
	if (toolName === "write" || toolName === "edit") {
		const p = targetPath(input);
		if (p) {
			const abs = canonicalizePath(p, cwd);
			if (SENSITIVE_PATHS.some((re) => re.test(abs))) return { action: "ask", reason: "Touches a credentials path" };
			const root = canonicalizePath(cwd, cwd);
			const termEmuHome = canonicalizePath(join(homedir(), ".term-emu"), cwd);
			if (abs !== root && !abs.startsWith(root + sep) && abs !== termEmuHome && !abs.startsWith(termEmuHome + sep)) {
				return { action: "ask", reason: "Writes outside the workspace" };
			}
		}
	}
	return null;
}

export default function (pi: any) {
	announce(pi, "emu-permissions");
	const sessionApproved = new Set<string>();

	pi.on("tool_call", async (event: any, ctx: any) => {
		if (process.env.TERMEMU_EMU_POLICY === "off") return;
		const cwd = ctx?.cwd ?? process.cwd();
		const settings = loadEmuSettings(process.env);
		const settingsDecision = evaluateSettingsPolicies(settings, event.toolName, event.input, cwd);
		if (settingsDecision?.action === "deny") {
			return { block: true, reason: `Emu policy: ${settingsDecision.reason ?? "Blocked by Emu settings"}` };
		}

		const decision = settingsDecision ?? evaluate(loadPolicy(), event.toolName, event.input, cwd);
		if (decision?.action === "deny") {
			const reason = decision.reason ?? "Blocked by Emu policy";
			return { block: true, reason: `Emu policy: ${reason}` };
		}

		const { mode, approval, isYolo } = resolvePolicyMode(process.env);
		if (isYolo) return;

		if (
			event.toolName === "bash" &&
			!settings.shell.allowCompoundCommands &&
			(approval === "write" || approval === "always-ask" || approval === "always-ask-cached") &&
			isCompoundShellCommand(String(event.input?.command ?? ""))
		) {
			const reason = "Compound shell command (&&, ||, ;) requires approval";
			const cacheKey = `bash-compound:${toolText("bash", event.input)}`;
			if (approval === "always-ask-cached" && sessionApproved.has(cacheKey)) return;
			if (!ctx?.hasUI) {
				return { block: true, reason: `Emu policy requires approval (${reason}) but no UI is available` };
			}
			const ok = await ctx.ui.confirm(`Allow bash? ${reason}`, toolText("bash", event.input).slice(0, 400));
			if (!ok) return { block: true, reason: `Denied by user (${reason})` };
			if (approval === "always-ask-cached") sessionApproved.add(cacheKey);
			return;
		}

		if (decision?.action === "allow") return;

		let askReason: string | undefined;
		if (decision?.action === "ask") {
			if (
				mode === "accept_edits" &&
				(event.toolName === "edit" || event.toolName === "write") &&
				decision.reason !== "Touches a credentials path"
			) {
				return;
			}
			askReason = decision.reason ?? "Requires approval";
		} else if (approval === "write") {
			// "Write" approval mode auto-allows in-workspace edits/writes, asks for shell execution.
			if (event.toolName === "bash") {
				askReason = "Shell command requires approval (Write approval mode)";
			}
		} else if (
			(approval === "always-ask" || approval === "always-ask-cached") &&
			(event.toolName === "edit" || event.toolName === "write" || event.toolName === "bash")
		) {
			if (mode === "accept_edits" && (event.toolName === "edit" || event.toolName === "write")) {
				return;
			}
			askReason = event.toolName === "bash" ? "Shell command requires approval" : "File edit requires approval";
		}

		if (!askReason) return;

		const cacheKey = `${event.toolName}:${toolText(event.toolName, event.input)}`;
		if (approval === "always-ask-cached" && sessionApproved.has(cacheKey)) {
			return;
		}
		if (!ctx?.hasUI) {
			return { block: true, reason: `Emu policy requires approval (${askReason}) but no UI is available` };
		}
		const detail = toolText(event.toolName, event.input).slice(0, 400);
		const ok = await ctx.ui.confirm(`Allow ${event.toolName}? ${askReason}`, detail);
		if (!ok) return { block: true, reason: `Denied by user (${askReason})` };
		if (approval === "always-ask-cached") {
			sessionApproved.add(cacheKey);
		}
	});

	pi.registerCommand?.("emu-policy", {
		description: "Show the active Emu permission rules",
		handler: async (_args: string, ctx: any) => {
			const policy = loadPolicy();
			const settings = loadEmuSettings(process.env);
			const customCount = Object.keys(parseJsonRecord(settings.interaction.toolApprovalPolicies)).length;
			const restrictedCount = parseJsonOrCsvList(settings.interaction.restrictedFolders).length;
			const count = (policy.rules?.length ?? 0) + (policy.disableDefaults ? 0 : DEFAULT_RULES.length);
			ctx.ui.notify(
				`Emu policy: ${count} rules, ${customCount} setting policies, ${restrictedCount} restricted folders`,
				"info",
			);
		},
	});
}

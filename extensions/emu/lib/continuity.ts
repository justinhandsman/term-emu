import { resolvePolicyMode } from "../emu-permissions.ts";
import { isSubagent } from "./emu.ts";

export type RunContext = {
	cwd?: string;
	sessionManager?: {
		getSessionId?(): string;
		getBranch?(): { type: string; customType?: string; data?: unknown }[];
	};
	ui?: { notify?(message: string, level: "info" | "warning"): void };
	signal?: AbortSignal;
	hasPendingMessages?(): boolean;
	isIdle?(): boolean;
};

type ContentBlock = { text?: string };
export type Settlement = {
	entries: unknown[];
	continue: boolean;
	outcome: "completed" | "aborted" | "error";
	context: {
		pendingMessages: unknown[];
		contextMessages: { role: string; content?: string | ContentBlock[] }[];
	};
};

type RunEvents = {
	input: { text: string; source: "interactive" | "rpc" | "extension"; streamingBehavior?: "steer" | "followUp" };
	before_agent_start: {
		messageType: "user" | "custom";
		prompt?: string;
		systemPrompt: string;
		systemPromptOptions?: { sections?: Record<string, string> };
	};
	agent_before_settle: Settlement;
	agent_settled: { aborted: boolean };
	session_start: unknown;
	session_tree: unknown;
	session_shutdown: unknown;
	ui_prompt_start: unknown;
	ui_prompt_end: unknown;
	tool_execution_end: {
		toolName: string;
		isError: boolean;
		result?: { details?: { answered?: boolean; timedOut?: boolean }; content?: ContentBlock[] };
	};
};

export interface RunHooks {
	on<K extends keyof RunEvents>(name: K, handler: (event: RunEvents[K], ctx: RunContext) => unknown): void;
}

// Each extension has a separate module cache in Pi. Use Pi's per-runner bus
// to prevent a todo reminder from bypassing an owned goal's stop decision.
export const GOAL_CONTROLS_RUN = "emu:goal-controls-run";

// Pi expands /skill:name before before_agent_start. A skill that the model
// reads as part of a build is not a new request and must not suspend the build.
export function isEmuSkillRequest(prompt?: string): boolean {
	return prompt?.startsWith('<skill name="emu-') ?? false;
}

export function inPlanMode(): boolean {
	return resolvePolicyMode().mode === "plan";
}

// A final reply can request permission without opening a Pi dialog. Only inspect the
// end of that reply, never the full transcript (or earlier, already resolved asks).
function waitingForUser(event: Settlement): boolean {
	const last = event.context?.contextMessages?.at(-1);
	if (last?.role !== "assistant") return false;
	const content = last.content;
	const tail = typeof content === "string" ? content : content?.at(-1)?.text;
	if (typeof tail !== "string") return false;
	const reply = tail.slice(-1024).trimEnd();
	return /(?:^|\n)\s*(?:\*\*)?(?:blocked\b|I(?: am|['’]m) blocked\b)/i.test(reply) ||
		/\b(?:awaiting|waiting (?:on|for)|need|requires?) (?:your |user |explicit )?(?:approval|permission|confirmation|input)\b/i.test(reply) ||
		/\bplease (?:approve|confirm|authorize)\b|\b(?:should I|may I|can I|would you like me to)\b[^?\n]*\?\s*$/i.test(reply);
}

/** Register per-extension across Pi's low-level retries, compactions and continuations. */
export function settlementGuard(pi: RunHooks) {
	let prompting = false;
	let blocked = false;
	pi.on("ui_prompt_start", () => { prompting = true; });
	pi.on("ui_prompt_end", () => { prompting = false; });
	pi.on("tool_execution_end", (event) => {
		const result = event.result;
		if (event.toolName === "emu_ask_user" && (result?.details?.answered === false || result?.details?.timedOut)) {
			blocked = true;
		}
		if (event.isError && /^(?:Denied by user|Emu policy|Tool execution was blocked)/i.test(result?.content?.[0]?.text ?? "")) {
			blocked = true;
		}
	});
	pi.on("agent_settled", () => { blocked = false; });
	return (event: Settlement, ctx: RunContext) =>
		event.outcome === "completed" && !event.continue && !ctx?.signal?.aborted &&
		!event.context?.pendingMessages?.length && !ctx?.hasPendingMessages?.() &&
		!prompting && !blocked && !isSubagent(ctx) && !inPlanMode() && !waitingForUser(event);
}

export function continueWith(event: Settlement, customType: string, content: string, state?: { type: "custom"; customType: string; data: unknown }) {
	// A final assistant message alone isn't runnable. Pi recomputes canContinue
	// after appending this hidden user-role draft and preserves earlier proposals.
	const entries = [...event.entries];
	if (state) entries.push(state);
	entries.push({ type: "custom_message", customType, content, display: false });
	return { entries, continue: true };
}

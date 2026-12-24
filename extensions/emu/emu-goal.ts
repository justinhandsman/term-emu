// emu-goal — branch-local goals, with read-only access to older workspace goals.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { continueWith, GOAL_CONTROLS_RUN, inPlanMode, isEmuSkillRequest, type RunContext, type RunHooks, settlementGuard } from "./lib/continuity.ts";
import { announce, appendSystemPrompt, emit, isSubagent, loadEmuSettings, text } from "./lib/emu.ts";

export type GoalCriterion = { text: string; done: boolean };
export type GoalState = {
	ownerSessionId?: string;
	objective: string;
	status: "active" | "paused" | "blocked" | "complete";
	autoContinue: boolean;
	criteria: GoalCriterion[];
	continuations: number;
	maxContinuations: number;
	updatedAt: string;
};

interface GoalExtension extends RunHooks {
	appendEntry(type: string, data: unknown): void;
	events?: { emit(channel: string, data: string): void };
	registerTool(definition: unknown): void;
	registerCommand?(name: string, command: { description: string; handler(args: string, ctx: RunContext): void }): void;
}

const DISABLED = "Goal Mode is disabled in Emu Settings (Tasks -> Goal Mode).";
const MAX_CONTINUATIONS = 6;
const ENTRY_TYPE = "emu-goal-state";

export function goalFilePath(cwd: string): string {
	return join(cwd, ".term-emu", "goals", "active-goal.json");
}

function isGoal(value: unknown): value is GoalState {
	if (!value || typeof value !== "object") return false;
	const goal = value as Partial<GoalState>;
	return typeof goal.objective === "string" && Array.isArray(goal.criteria) &&
		goal.criteria.every((c) => typeof c?.text === "string" && typeof c.done === "boolean") &&
		typeof goal.autoContinue === "boolean" && typeof goal.updatedAt === "string" &&
		typeof goal.status === "string" && ["active", "paused", "blocked", "complete"].includes(goal.status) &&
		Number.isSafeInteger(goal.continuations) && Number.isSafeInteger(goal.maxContinuations);
}

// Never start an automatic run from a project-controlled file.
export function loadGoal(cwd: string): GoalState | null {
	const path = goalFilePath(cwd);
	if (!existsSync(path)) return null;
	try {
		const goal: unknown = JSON.parse(readFileSync(path, "utf8"));
		return isGoal(goal) ? goal : null;
	} catch {
		return null;
	}
}

export function formatGoalSummary(goal: GoalState | null): string {
	if (!goal) return "No active goal.";
	const done = goal.criteria.filter((c) => c.done).length;
	const header = `Goal [${goal.status}] (${done}/${goal.criteria.length}): ${goal.objective}`;
	if (!goal.criteria.length) return header;
	return `${header}\n${goal.criteria.map((c) => `- [${c.done ? "x" : " "}] ${c.text}`).join("\n")}`;
}

function publish(ctx: RunContext, goal: GoalState | null) {
	const { goalMode, goalStatusFooter } = loadEmuSettings().tasks;
	if (!goalMode || !goalStatusFooter) return emit(ctx, "emu.goal", undefined);
	emit(ctx, "emu.goal", goal && {
		objective: goal.objective,
		status: goal.status,
		done: goal.criteria.filter((c) => c.done).length,
		total: goal.criteria.length,
	});
}

export default function (pi: GoalExtension) {
	if (isSubagent()) return;
	announce(pi, "emu-goal");
	const canContinue = settlementGuard(pi);
	const goals = new Map<string, GoalState>();
	let build: { sessionId: string; prompt: string; objective: string } | undefined;
	let skillRun = false;

	function current(ctx: RunContext): GoalState | null {
		const id = ctx.sessionManager?.getSessionId?.();
		return id ? goals.get(id) ?? null : null;
	}

	function persist(ctx: RunContext, goal: GoalState | null) {
		const id = ctx.sessionManager?.getSessionId?.();
		if (!id) return;
		pi.appendEntry(ENTRY_TYPE, goal);
		if (goal) goals.set(id, goal);
		else goals.delete(id);
		if (!ctx.isIdle?.()) pi.events?.emit(GOAL_CONTROLS_RUN, id);
		publish(ctx, goal);
	}

	function createGoal(ctx: RunContext, objective: string, autoContinue: boolean, criteria: string[] = []): GoalState {
		const items = criteria.map((value) => value.trim()).filter(Boolean);
		const goal: GoalState = {
			ownerSessionId: ctx.sessionManager?.getSessionId?.(),
			objective,
			status: "active",
			autoContinue,
			criteria: (items.length ? items : [objective]).map((value) => ({ text: value, done: false })),
			continuations: 0,
			maxContinuations: MAX_CONTINUATIONS,
			updatedAt: new Date().toISOString(),
		};
		persist(ctx, goal);
		return goal;
	}

	// A fork can contain another session's snapshots. Never adopt them implicitly.
	// Compaction changes only the projection, not the branch or this live state.
	const restore = (_event: unknown, ctx: RunContext) => {
		build = undefined;
		const id = ctx.sessionManager?.getSessionId?.();
		if (!id || isSubagent(ctx)) return;
		goals.delete(id);
		const entries = ctx.sessionManager?.getBranch?.() ?? [];
		for (let i = entries.length - 1; i >= 0; i--) {
			const entry = entries[i];
			if (entry?.type !== "custom" || entry.customType !== ENTRY_TYPE) continue;
			if (isGoal(entry.data) && entry.data.ownerSessionId === id) goals.set(id, entry.data);
			break;
		}
		publish(ctx, current(ctx));
	};
	pi.on("session_start", restore);
	pi.on("session_tree", restore);
	pi.on("session_shutdown", (_event, ctx) => {
		build = undefined;
		const id = ctx.sessionManager?.getSessionId?.();
		if (id) goals.delete(id);
	});

	// Input precedes template/skill expansion. Require the same user prompt to actually
	// start a run before changing durable state (auth failure, steering, etc. must not).
	pi.on("input", (event, ctx) => {
		build = undefined;
		if (isSubagent(ctx) || (event.source !== "rpc" && event.source !== "interactive") || !/^\/build(?:\s|$)/.test(event.text)) return;
		const objective = event.text.slice(6).trim();
		const sessionId = ctx.sessionManager?.getSessionId?.();
		let reason: string | undefined;
		if (!objective) reason = "Usage: /build <objective>";
		else if (!loadEmuSettings().tasks.goalMode) reason = DISABLED;
		else if (inPlanMode()) reason = "Leave plan mode before starting a build.";
		else if (event.streamingBehavior || ctx.isIdle?.() === false) reason = "Wait for the current run to finish before starting a build.";
		else if (!sessionId) reason = "A build requires an active Pi session.";
		if (reason) {
			ctx.ui?.notify?.(reason, "warning");
			return { action: "handled" };
		}
		if (sessionId) build = { sessionId, prompt: event.text, objective };
	});

	pi.on("before_agent_start", (event, ctx) => {
		const pending = build;
		build = undefined;
		skillRun = isEmuSkillRequest(event.prompt);
		if (skillRun) return;
		if (isSubagent(ctx) || ctx.signal?.aborted || !loadEmuSettings().tasks.goalMode || inPlanMode()) return;
		const goal = pending && event.messageType === "user" && pending.prompt === event.prompt &&
			pending.sessionId === ctx.sessionManager?.getSessionId?.()
			? createGoal(ctx, pending.objective, true)
			: current(ctx);
		if (!goal || goal.status === "complete") return;
		if (goal.ownerSessionId) pi.events?.emit(GOAL_CONTROLS_RUN, goal.ownerSessionId);
		if (goal.status !== "active") return;
		const note = [
			"Active durable goal. Answer side questions without losing this objective. Respect user changes, permissions and stops.",
			"After verifying each criterion, pass its exact text to goal_update(complete_criteria). Only mark complete when all pass.",
			"Use goal_update(status: \"blocked\") before yielding for approval, missing input or another blocker.",
			`Verified criteria: ${goal.criteria.filter((c) => c.done).length}/${goal.criteria.length}. See the session goal message for details.`,
		].join("\n");
		// User and model-supplied objective/criteria stay at user role, never in the system prompt.
		const message = { customType: "emu-goal-context", content: formatGoalSummary(goal), display: false };
		if (event.systemPromptOptions) {
			(event.systemPromptOptions.sections ??= {}).emu_goal = note;
			return { message };
		}
		return { message, systemPrompt: appendSystemPrompt(event.systemPrompt, note) };
	});

	const pauseOnAbort = (ctx: RunContext, entries?: unknown[]) => {
		if (isSubagent(ctx) || !loadEmuSettings().tasks.goalMode) return;
		const goal = current(ctx);
		if (!goal?.ownerSessionId || goal.status !== "active" || !goal.autoContinue) return;
		const paused: GoalState = { ...goal, status: "paused", updatedAt: new Date().toISOString() };
		if (!entries) return persist(ctx, paused);
		goals.set(goal.ownerSessionId, paused);
		publish(ctx, paused);
		return { entries: [...entries, { type: "custom", customType: ENTRY_TYPE, data: paused }] };
	};
	// Escape can skip agent_before_settle altogether, including during compaction.
	pi.on("agent_settled", (event, ctx) => {
		if (!skillRun && event.aborted) pauseOnAbort(ctx);
		skillRun = false;
	});
	pi.on("agent_before_settle", (event, ctx) => {
		if (skillRun) return;
		if (event.outcome === "aborted" || ctx.signal?.aborted) return pauseOnAbort(ctx, event.entries);
		if (!canContinue(event, ctx) || !loadEmuSettings().tasks.goalMode) return;
		const goal = current(ctx);
		if (!goal?.ownerSessionId || goal.status !== "active" || !goal.autoContinue || goal.continuations >= goal.maxContinuations) return;
		const remaining = goal.criteria.filter((c) => !c.done);
		if (!remaining.length) return;
		const next = { ...goal, continuations: goal.continuations + 1, updatedAt: new Date().toISOString() };
		goals.set(goal.ownerSessionId, next);
		return continueWith(event, "emu-goal-nudge",
			`Continue the active goal: ${goal.objective}\nUnchecked: ${remaining.map((c) => c.text).join("; ")}. ` +
			"Verify before marking criteria done with goal_update. If blocked or awaiting approval, mark blocked and stop.",
			{ type: "custom", customType: ENTRY_TYPE, data: next });
	});

	pi.registerTool({
		name: "goal_set",
		label: "Set goal",
		description: "Create or replace this session's durable workspace goal with verification criteria.",
		parameters: {
			type: "object",
			properties: {
				objective: { type: "string", minLength: 1, description: "High-level goal objective" },
				criteria: { type: "array", items: { type: "string" }, description: "Checklist criteria required for completion" },
				auto_continue: { type: "boolean", description: "Automatically continue until criteria are complete (default false)" },
			},
			required: ["objective"],
		},
		execute(_id: string, params: { objective: string; criteria?: string[]; auto_continue?: boolean }, signal: AbortSignal | undefined, _u: unknown, ctx: RunContext) {
			if (!loadEmuSettings().tasks.goalMode) return text(DISABLED, { disabled: true });
			if (skillRun || isSubagent(ctx) || signal?.aborted || inPlanMode() || !ctx.sessionManager?.getSessionId?.()) return text("Cannot create a goal in this context.");
			const objective = params.objective.trim();
			if (!objective) return text("A goal requires an objective.");
			const goal = createGoal(ctx, objective, params.auto_continue === true, params.criteria);
			return text(formatGoalSummary(goal), goal);
		},
	});

	pi.registerTool({
		name: "goal_update",
		label: "Update goal",
		description: "Mark verified criteria done by exact text. Set blocked when awaiting user approval or input.",
		parameters: {
			type: "object",
			properties: {
				status: { type: "string", enum: ["active", "paused", "blocked", "complete"] },
				complete_criteria: { type: "array", items: { type: "string" }, description: "Criteria texts to mark done" },
			},
		},
		execute(_id: string, params: { status?: GoalState["status"]; complete_criteria?: string[] }, signal: AbortSignal | undefined, _u: unknown, ctx: RunContext) {
			if (!loadEmuSettings().tasks.goalMode) return text(DISABLED, { disabled: true });
			if (skillRun || isSubagent(ctx) || signal?.aborted || inPlanMode()) return text("Cannot change a goal in this context.");
			const goal = current(ctx);
			if (!goal) return text("No active goal in this session to update.", { found: false });
			if (goal.status === "paused") return text("Goal paused. Wait for the user to run /goal resume.", goal);
			let criteria = goal.criteria;
			if (params.complete_criteria?.length) {
				const verified = new Set(params.complete_criteria.map((value) => value.trim().toLowerCase()).filter(Boolean));
				criteria = criteria.map((item) => verified.has(item.text.toLowerCase()) ? { ...item, done: true } : item);
			}
			const premature = params.status === "complete" && criteria.some((c) => !c.done);
			const status = params.status && !premature ? params.status : goal.status;
			const next = { ...goal, criteria, status, updatedAt: new Date().toISOString() };
			persist(ctx, next);
			return text((premature ? "Cannot complete a goal with unchecked criteria.\n" : "") + formatGoalSummary(next), next);
		},
	});

	pi.registerTool({
		name: "goal_status",
		label: "Goal status",
		description: "Read this session's goal or inspect the workspace goal and criteria checklist.",
		parameters: { type: "object", properties: {} },
		execute(_id: string, _p: unknown, _s: unknown, _u: unknown, ctx: RunContext) {
			if (!loadEmuSettings().tasks.goalMode) return text(DISABLED, { disabled: true });
			const goal = current(ctx) ?? loadGoal(ctx.cwd ?? process.cwd());
			return text(formatGoalSummary(goal), { goal });
		},
	});

	pi.registerCommand?.("goal", {
		description: "Inspect a goal, set /goal <objective>, or /goal pause | resume | clear",
		handler(args, ctx) {
			const notify = (message: string, level: "info" | "warning" = "info") => ctx.ui?.notify?.(message, level);
			if (isSubagent(ctx)) return;
			if (!loadEmuSettings().tasks.goalMode) return notify(DISABLED, "warning");
			const cwd = ctx.cwd ?? process.cwd();
			const objective = args.trim();
			if (!objective || objective === "status") return notify(formatGoalSummary(current(ctx) ?? loadGoal(cwd)));
			if (!ctx.sessionManager?.getSessionId?.()) return notify("A goal requires an active Pi session.", "warning");
			if (objective === "clear" || objective === "pause" || objective === "resume") {
				const goal = current(ctx);
				if (!goal) return notify("No goal owned by this session.", "warning");
				if (objective === "clear") {
					persist(ctx, null);
					return notify("Goal cleared.");
				}
				if (goal.status === "complete") return notify("Goal already complete.");
				if (objective === "resume" && inPlanMode()) return notify("Leave plan mode before resuming.", "warning");
				const next: GoalState = {
					...goal,
					status: objective === "pause" ? "paused" : "active",
					continuations: objective === "resume" ? 0 : goal.continuations,
					updatedAt: new Date().toISOString(),
				};
				persist(ctx, next);
				return notify(formatGoalSummary(next));
			}
			if (inPlanMode()) return notify("Leave plan mode before setting a goal.", "warning");
			createGoal(ctx, objective, true);
			notify(`Goal set: ${objective}`);
		},
	});
}

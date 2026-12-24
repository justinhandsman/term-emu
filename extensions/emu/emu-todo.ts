// emu-todo — phased session todos for stock pi, emitting structured `emu.todo` snapshots,
// optional plan autosave, auto-clear after completion, and run-scoped settlement reminders.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { continueWith, GOAL_CONTROLS_RUN, isEmuSkillRequest, type RunContext, type Settlement, settlementGuard } from "./lib/continuity.ts";
import { announce, appendSystemPrompt, emit, isSubagent, loadEmuSettings, text } from "./lib/emu.ts";

export type TodoStatus = "pending" | "in_progress" | "completed" | "abandoned";
export type TodoItem = { id: string; content: string; status: TodoStatus };
export type TodoPhase = { name: string; items: TodoItem[] };
export type TodoState = { phases: TodoPhase[]; nextId: number; completedAtMs?: number | null };

const ENTRY_TYPE = "emu-todo-state";

export function emptyTodoState(): TodoState {
	return { phases: [], nextId: 1, completedAtMs: null };
}

function normalizeTaskList(raw: unknown): string[] {
	if (typeof raw === "string") {
		const trimmed = raw.trim();
		return trimmed ? [trimmed] : [];
	}
	if (Array.isArray(raw)) {
		return raw.map((x) => String(x ?? "").trim()).filter(Boolean);
	}
	return [];
}

function advanceActivePointer(state: TodoState): void {
	let activeCount = 0;
	for (const phase of state.phases) {
		for (const item of phase.items) {
			if (item.status === "in_progress") {
				activeCount++;
				if (activeCount > 1) item.status = "pending";
			}
		}
	}
	if (activeCount === 0) {
		for (const phase of state.phases) {
			const next = phase.items.find((i) => i.status === "pending");
			if (next) {
				next.status = "in_progress";
				return;
			}
		}
	}
}

function updateCompletionTimestamp(state: TodoState): void {
	const all = state.phases.flatMap((p) => p.items);
	if (!all.length) {
		state.completedAtMs = null;
		return;
	}
	const hasOpen = all.some((i) => i.status === "pending" || i.status === "in_progress");
	state.completedAtMs = hasOpen ? null : (state.completedAtMs ?? Date.now());
}

function findTasks(state: TodoState, targets: string[]): TodoItem[] {
	const out: TodoItem[] = [];
	for (const t of targets) {
		const lower = t.toLowerCase();
		for (const phase of state.phases) {
			const exact = phase.items.find((i) => i.content.toLowerCase() === lower || i.id === t);
			if (exact) {
				out.push(exact);
				break;
			}
		}
	}
	return out;
}

export function applyTodoOp(state: TodoState, params: Record<string, any>): { state: TodoState; message: string } {
	const op = String(params.op ?? "view").trim().toLowerCase();
	if (op === "view") return { state, message: formatTodoSummary(state) };
	const next: TodoState = {
		phases: state.phases.map((p) => ({ name: p.name, items: p.items.map((i) => ({ ...i })) })),
		nextId: state.nextId,
		completedAtMs: state.completedAtMs ?? null,
	};

	if (op === "init") {
		next.phases = [];
		next.nextId = 1;
		next.completedAtMs = null;
		if (Array.isArray(params.list) && params.list.length > 0) {
			for (const group of params.list) {
				const name = String(group?.phase ?? "Tasks").trim() || "Tasks";
				const items = normalizeTaskList(group?.items).map((content) => ({
					id: `task-${next.nextId++}`,
					content,
					status: "pending" as TodoStatus,
				}));
				if (items.length > 0) next.phases.push({ name, items });
			}
		} else {
			const flat = normalizeTaskList(params.items);
			if (flat.length > 0) {
				next.phases.push({
					name: String(params.phase ?? "Tasks").trim() || "Tasks",
					items: flat.map((content) => ({
						id: `task-${next.nextId++}`,
						content,
						status: "pending" as TodoStatus,
					})),
				});
			}
		}
		advanceActivePointer(next);
		updateCompletionTimestamp(next);
		return { state: next, message: formatTodoSummary(next) };
	}

	if (op === "append") {
		const newItems = normalizeTaskList(params.items);
		if (!newItems.length) return { state, message: "No items supplied to append." };
		const targetName = typeof params.phase === "string" && params.phase.trim() ? params.phase.trim() : null;
		let targetPhase = targetName
			? next.phases.find((p) => p.name.toLowerCase() === targetName.toLowerCase())
			: next.phases.find((p) => p.items.some((i) => i.status === "in_progress")) ??
			  next.phases.find((p) => p.items.some((i) => i.status === "pending")) ??
			  next.phases[next.phases.length - 1];
		if (!targetPhase) {
			targetPhase = { name: targetName ?? "Tasks", items: [] };
			next.phases.push(targetPhase);
		}
		for (const content of newItems) {
			targetPhase.items.push({ id: `task-${next.nextId++}`, content, status: "pending" });
		}
		advanceActivePointer(next);
		updateCompletionTimestamp(next);
		return { state: next, message: formatTodoSummary(next) };
	}

	if (op === "start") {
		const targets = normalizeTaskList(params.task);
		const hits = findTasks(next, targets);
		if (!hits.length) return { state, message: `Task not found: ${targets.join(", ")}` };
		for (const phase of next.phases) {
			for (const item of phase.items) {
				if (item.status === "in_progress") item.status = "pending";
			}
		}
		hits[0].status = "in_progress";
		updateCompletionTimestamp(next);
		return { state: next, message: formatTodoSummary(next) };
	}

	if (op === "done") {
		const targets = normalizeTaskList(params.task);
		const hits = findTasks(next, targets);
		if (!hits.length) return { state, message: `Task not found: ${targets.join(", ")}` };
		for (const item of hits) item.status = "completed";
		advanceActivePointer(next);
		updateCompletionTimestamp(next);
		return { state: next, message: formatTodoSummary(next) };
	}

	if (op === "rm" || op === "drop" || op === "abandon") {
		const targets = normalizeTaskList(params.task);
		const hits = findTasks(next, targets);
		if (!hits.length) return { state, message: `Task not found: ${targets.join(", ")}` };
		for (const item of hits) item.status = "abandoned";
		advanceActivePointer(next);
		updateCompletionTimestamp(next);
		return { state: next, message: formatTodoSummary(next) };
	}

	return { state, message: formatTodoSummary(state) };
}

export function formatTodoSummary(state: TodoState): string {
	const all = state.phases.flatMap((p) => p.items);
	if (!all.length) return "No active todos.";
	const done = all.filter((i) => i.status === "completed").length;
	const open = all.filter((i) => i.status === "pending" || i.status === "in_progress").length;
	const lines = [`Overall: ${done}/${all.length} done, ${open} open.`];
	for (const phase of state.phases) {
		lines.push(`${phase.name}:`);
		for (const item of phase.items) {
			const box =
				item.status === "completed"
					? "[x]"
					: item.status === "in_progress"
						? "[~]"
						: item.status === "abandoned"
							? "[-]"
							: "[ ]";
			lines.push(`  - ${box} ${item.content}`);
		}
	}
	return lines.join("\n");
}

function autosavePlanMarkdown(cwd: string, state: TodoState): void {
	try {
		const dir = join(cwd, ".term-emu", "plans");
		mkdirSync(dir, { recursive: true });
		writeFileSync(
			join(dir, "current-plan.md"),
			`# Current Emu Plan\n\nUpdated: ${new Date().toISOString()}\n\n${formatTodoSummary(state)}\n`,
			"utf8",
		);
	} catch {
		/* ignore disk error */
	}
}

function replayFromBranch(ctx: any): TodoState {
	const entries = ctx?.sessionManager?.getBranch?.();
	if (!Array.isArray(entries)) return emptyTodoState();
	for (let i = entries.length - 1; i >= 0; i--) {
		const entry = entries[i];
		if (entry?.type === "custom" && entry?.customType === ENTRY_TYPE && Array.isArray(entry?.data?.phases)) {
			return entry.data as TodoState;
		}
	}
	return emptyTodoState();
}

export default function (pi: any) {
	announce(pi, "emu-todo");
	const states = new Map<string, TodoState>();
	const canContinue = settlementGuard(pi);
	// A restored checklist remains visible, but only a successful edit in this
	// user run authorizes reminders. Pi continuations do not restart the run.
	const reminderCounts = new Map<string, number>();
	const goalControlled = new Set<string>();
	pi.events?.on(GOAL_CONTROLS_RUN, (id: string) => { goalControlled.add(id); });

	const sessionKey = (ctx: any) => ctx?.sessionManager?.getSessionId?.() ?? "default";
	const getState = (ctx: any) => states.get(sessionKey(ctx)) ?? emptyTodoState();
	const publish = (ctx: any, state: TodoState) => {
		emit(ctx, "emu.todo", { phases: state.phases });
	};

	const restore = (_event: any, ctx: any) => {
		const replayed = replayFromBranch(ctx);
		states.set(sessionKey(ctx), replayed);
		reminderCounts.delete(sessionKey(ctx));
		goalControlled.delete(sessionKey(ctx));
		// Always publish the active session branch's todos (including empty `[]`) so fresh
		// sessions or branches without todos explicitly clear any prior UI panel state.
		publish(ctx, replayed);
	};

	pi.on("session_start", restore);
	pi.on("session_tree", restore);
	// Compaction changes Pi's projection, not the branch, current plan or budget.
	pi.on("session_compact", (_event: unknown, ctx: RunContext) => {
		publish(ctx, getState(ctx));
	});
	pi.on("agent_settled", (_event: unknown, ctx: RunContext) => {
		reminderCounts.delete(sessionKey(ctx));
		goalControlled.delete(sessionKey(ctx));
	});
	pi.on("session_shutdown", (_e: any, ctx: any) => {
		const k = sessionKey(ctx);
		states.delete(k);
		reminderCounts.delete(k);
		goalControlled.delete(k);
	});

	pi.on("before_agent_start", async (event: any, ctx: any) => {
		if (isSubagent(ctx)) return;
		const settings = loadEmuSettings(process.env);
		const k = sessionKey(ctx);
		reminderCounts.delete(k);

		if (isEmuSkillRequest(event.prompt)) {
			goalControlled.add(k);
			return;
		}

		// Auto-clear completed-only todo lists after `todoAutoClearMins`
		const cur = getState(ctx);
		if (
			settings.tools.todoAutoClearMins > 0 &&
			cur.phases.length > 0 &&
			typeof cur.completedAtMs === "number" &&
			Date.now() - cur.completedAtMs >= settings.tools.todoAutoClearMins * 60_000
		) {
			const cleared = emptyTodoState();
			states.set(k, cleared);
			publish(ctx, cleared);
		}

		if (!settings.tools.todos) return;
		const autoMode = settings.tools.createTodosAuto.trim().toLowerCase();
		if (autoMode === "always" || autoMode === "aggressive") {
			const note = "Todo policy (Always): Initialize a phased `todo` checklist before starting work and mark items done as you complete them.";
			if (event?.systemPromptOptions && typeof event.systemPromptOptions === "object") {
				event.systemPromptOptions.sections = event.systemPromptOptions.sections ?? {};
				event.systemPromptOptions.sections.emu_todos = note;
				return undefined;
			}
			return { systemPrompt: appendSystemPrompt(event?.systemPrompt ?? "", note) };
		}
		if (autoMode === "never" || autoMode === "off") {
			const note = "Todo policy (Never): Do not create `todo` lists automatically unless the user explicitly asks for a checklist.";
			if (event?.systemPromptOptions && typeof event.systemPromptOptions === "object") {
				event.systemPromptOptions.sections = event.systemPromptOptions.sections ?? {};
				event.systemPromptOptions.sections.emu_todos = note;
				return undefined;
			}
			return { systemPrompt: appendSystemPrompt(event?.systemPrompt ?? "", note) };
		}
		return undefined;
	});

	pi.on("agent_before_settle", (event: Settlement, ctx: RunContext) => {
		const key = sessionKey(ctx);
		const sent = reminderCounts.get(key);
		if (sent === undefined || goalControlled.has(key) || !canContinue(event, ctx)) return;
		const settings = loadEmuSettings();
		if (!settings.tools.todos || !settings.tools.todoReminders) return;
		const mode = settings.tools.midRunTodoNudges.trim().toLowerCase();
		if (mode === "off") return;
		if (mode !== "unlimited" && mode !== "always" && !(sent < settings.tools.todoReminderLimit)) return;

		const preview: string[] = [];
		let count = 0;
		for (const phase of getState(ctx).phases) {
			for (const item of phase.items) {
				if (item.status !== "pending" && item.status !== "in_progress") continue;
				count++;
				if (preview.length < 4) preview.push(item.content);
			}
		}
		if (!count) return;
		reminderCounts.set(key, sent + 1);
		return continueWith(event, "emu-todo-nudge",
			`${count} todo item(s) remain open (${preview.join("; ")}). Continue the requested work and update \`todo\`. ` +
			"Stop if blocked, awaiting approval, or the user asks to stop.");
	});

	pi.registerTool({
		name: "todo",
		label: "Plan",
		description:
			"Track phased multi-step tasks visible in the TermEmu todo panel. Operations: init (with `list: [{phase, items}]` or flat `items`), start, done, rm/drop, append, view.",
		parameters: {
			type: "object",
			properties: {
				op: {
					type: "string",
					enum: ["init", "start", "done", "rm", "drop", "append", "view"],
					description: "Todo operation",
				},
				list: {
					type: "array",
					description: "Phased task groups for `init`",
					items: {
						type: "object",
						properties: {
							phase: { type: "string" },
							items: { type: "array", items: { type: "string" }, minItems: 1 },
						},
						required: ["phase", "items"],
					},
				},
				phase: { type: "string", description: "Optional phase name for flat `init` or `append`" },
				items: { type: "array", items: { type: "string" }, description: "Task descriptions for flat `init` or `append`" },
				task: {
					description: "Exact task text or id (or array of them) for start/done/rm/drop",
					anyOf: [{ type: "string" }, { type: "array", items: { type: "string" } }],
				},
			},
			required: ["op"],
		},
		async execute(_id: string, params: any, _signal: any, _onUpdate: any, ctx: any) {
			const settings = loadEmuSettings(process.env);
			if (!settings.tools.todos) {
				return text("Todo tool is disabled in Emu Settings (Tools -> Todos).", { disabled: true });
			}
			const current = getState(ctx);
			const { state: updated, message } = applyTodoOp(current, params ?? {});
			if (current !== updated) {
				const key = sessionKey(ctx);
				states.set(key, updated);
				if (!reminderCounts.has(key)) reminderCounts.set(key, 0);
				try {
					pi.appendEntry?.(ENTRY_TYPE, updated);
				} catch {
					/* ephemeral session */
				}
				publish(ctx, updated);
				if (settings.tasks.autosavePlans && ctx?.cwd) {
					autosavePlanMarkdown(ctx.cwd, updated);
				}
			}
			return text(message, { op: params?.op ?? "view", phases: updated.phases });
		},
	});

	pi.registerCommand?.("todos", {
		description: "Show the current Emu session todo list",
		handler: async (_args: string, ctx: any) => {
			ctx.ui.notify(formatTodoSummary(getState(ctx)), "info");
		},
	});
}

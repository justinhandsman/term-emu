// emu-subagents — parallel child `pi --mode rpc` subagents, unified `wait`, A2A messaging, and live steering.
import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, unlinkSync } from "node:fs";
import { isAbsolute, join, resolve } from "node:path";
import { getBgRegistry, jobToWorkerPayload, readBoundedLogTail } from "./emu-background.ts";
import { announce, emit, type EmuRuntimeSettings, isSubagent, loadEmuSettings, text } from "./lib/emu.ts";

const SUBAGENT_THINKING_ORDER = ["off", "minimal", "low", "medium", "high", "xhigh", "max"] as const;

export function resolveMaxRecursionDepth(setting: string): number {
	const lower = setting.trim().toLowerCase();
	if (lower === "single" || lower === "1") return 1;
	if (lower === "double" || lower === "2") return 2;
	if (lower === "triple" || lower === "3") return 3;
	if (lower === "unlimited" || lower === "0" || lower === "none") return Number.POSITIVE_INFINITY;
	return 2;
}

export function clampSubagentThinking(requested: string | undefined, maxEffort: string): string | undefined {
	const req = requested?.trim().toLowerCase();
	if (!req) return undefined;
	const reqIdx = SUBAGENT_THINKING_ORDER.indexOf(req as any);
	if (reqIdx < 0) return req;
	const maxIdx = SUBAGENT_THINKING_ORDER.indexOf(maxEffort.trim().toLowerCase() as any);
	if (maxIdx < 0) return req;
	return SUBAGENT_THINKING_ORDER[Math.min(reqIdx, maxIdx)];
}

export function resolveSubagentModelSpec(
	requestedModel: string | undefined,
	parentModel: { provider?: string; id?: string } | undefined,
	perCallModelSetting: string,
): string {
	const allowOverride = !perCallModelSetting.trim().toLowerCase().startsWith("off");
	if (allowOverride && requestedModel?.trim()) {
		return requestedModel.trim();
	}
	return parentModel?.id
		? parentModel.provider
			? `${parentModel.provider}/${parentModel.id}`
			: parentModel.id
		: "";
}

function createIsolatedWorktree(repoCwd: string, id: string, baseDirSetting: string): string | null {
	try {
		const baseDir = baseDirSetting.trim()
			? isAbsolute(baseDirSetting.trim())
				? resolve(baseDirSetting.trim())
				: resolve(repoCwd, baseDirSetting.trim())
			: join(repoCwd, ".worktrees");
		mkdirSync(baseDir, { recursive: true });
		const target = join(baseDir, `emu-sub-${id}-${randomBytes(2).toString("hex")}`);
		execFileSync("git", ["worktree", "add", "--detach", target, "HEAD"], {
			cwd: repoCwd,
			stdio: "ignore",
		});
		return target;
	} catch {
		return null;
	}
}

function cleanupIsolatedWorktree(repoCwd: string, worktreePath: string): void {
	try {
		execFileSync("git", ["worktree", "remove", "--force", worktreePath], {
			cwd: repoCwd,
			stdio: "ignore",
		});
	} catch {
		/* best-effort cleanup */
	}
}

export type WorkerStep = {
	call_id?: string;
	timestamp_ms?: number;
	tool: string;
	summary: string;
	status: "running" | "succeeded" | "failed";
};

export type SubagentHandle = {
	id: string;
	role: string;
	label: string;
	task: string;
	cwd: string;
	parentToolCallId?: string;
	background?: boolean;
	status: "running" | "succeeded" | "failed";
	startedMs: number;
	durationMs?: number;
	currentTool?: string;
	stepCount: number;
	steps: WorkerStep[];
	costUsd: number;
	tokens: number;
	model?: string;
	recentOutput: string[];
	finalText: string;
	error?: string;
	finalized: boolean;
	proc?: ChildProcess;
	waiters: Array<() => void>;
};

export type ControlMessage = {
	type: "steer_subagent" | "abort_subagent";
	subagentId: string;
	message?: string;
};

/** Pure RPC stdout line processor for a child `pi --mode rpc` subagent; exported for unit tests. */
export function applySubagentRpcEvent(sub: SubagentHandle, ev: any): boolean {
	if (!ev || typeof ev !== "object") return false;
	const type = String(ev.type ?? "");
	const callId = String(ev.toolCallId ?? ev.tool_call_id ?? "");
	switch (type) {
		case "tool_execution_start": {
			const tool = String(ev.toolName ?? ev.name ?? "tool");
			if (callId && sub.steps.some((step) => step.call_id === callId)) return false;
			const args = ev.args ?? {};
			const summary =
				String(args.path ?? args.file_path ?? args.command ?? args.pattern ?? args.query ?? tool).slice(0, 80);
			sub.currentTool = tool;
			sub.stepCount += 1;
			sub.steps.push({
				call_id: callId || `local-${sub.stepCount}`,
				timestamp_ms: Date.now(),
				tool, summary, status: "running",
			});
			if (sub.steps.length > 24) sub.steps = sub.steps.slice(-24);
			return true;
		}
		case "tool_execution_end": {
			const tool = String(ev.toolName ?? ev.name ?? "");
			const failed = Boolean(ev.isError);
			const step = sub.steps.findLast((s) =>
				s.status === "running" && (callId ? s.call_id === callId : !tool || s.tool === tool),
			);
			if (!step) return false;
			step.status = failed ? "failed" : "succeeded";
			sub.currentTool = sub.steps.findLast((s) => s.status === "running")?.tool;
			return true;
		}
		case "message_update": {
			const ame = ev.assistantMessageEvent;
			if (ame?.type === "text_delta" && typeof ame.delta === "string") {
				sub.finalText += ame.delta;
				const lastLine = sub.finalText
					.split(/\r?\n/)
					.map((l) => l.trim())
					.filter(Boolean)
					.pop();
				if (lastLine) {
					sub.recentOutput = [lastLine.slice(0, 140)];
				}
			}
			return false;
		}
		case "message_end": {
			const msg = ev.message;
			if (msg?.role === "assistant") {
				if (typeof msg.model === "string" && msg.model) sub.model = msg.model;
				const cost = Number(msg.usage?.cost?.total ?? 0);
				if (Number.isFinite(cost) && cost > 0) sub.costUsd += cost;
				const tok = Number(msg.usage?.totalTokens ?? 0);
				if (Number.isFinite(tok) && tok > 0) sub.tokens += tok;
				if (Array.isArray(msg.content)) {
					const joined = msg.content
						.filter((b: any) => b?.type === "text" && typeof b.text === "string")
						.map((b: any) => b.text)
						.join("\n")
						.trim();
					if (joined) {
						sub.finalText = joined;
						sub.recentOutput = joined
							.split(/\r?\n/)
							.map((l: string) => l.trim())
							.filter(Boolean)
							.slice(-4)
							.map((l: string) => l.slice(0, 140));
					}
				}
				if (msg.stopReason === "error" && msg.errorMessage) {
					sub.error = String(msg.errorMessage);
				}
				return true;
			}
			return false;
		}
		case "agent_settled": {
			sub.status = ev.aborted || sub.error ? "failed" : "succeeded";
			return true;
		}
		default:
			return false;
	}
}

export function subagentToWorkerPayload(sub: SubagentHandle) {
	const active = sub.status === "running" ? sub.steps.findLast((s) => s.status === "running") : undefined;
	return {
		id: sub.id,
		kind: "subagent",
		role: sub.role,
		label: sub.label,
		status: sub.status,
		parent_tool_call_id: sub.parentToolCallId ?? null,
		background: sub.background ?? false,
		prompt: sub.task,
		tokens: sub.tokens,
		current_tool: active ? (active.summary === active.tool ? active.tool : `${active.tool} ${active.summary}`) : null,
		step_count: sub.stepCount,
		steps: sub.steps.map((step) => ({ ...step })),
		cost_usd: sub.costUsd > 0 ? sub.costUsd : null,
		model: sub.model ?? null,
		summary:
			sub.error ??
			sub.recentOutput[sub.recentOutput.length - 1] ??
			(sub.currentTool ? `Running ${sub.currentTool}...` : sub.label),
		recent_output: sub.recentOutput.slice(-6),
		output_mode: "snapshot",
		output: sub.error ?? sub.finalText.slice(-4000),
		started_ms: sub.startedMs,
		duration_ms: sub.durationMs ?? null,
	};
}

/** Reads and deletes atomic control command files dropped by TermEmu into `$TERMEMU_EMU_CONTROL_DIR/in/`. */
export function drainControlInbox(controlDir: string | undefined): ControlMessage[] {
	if (!controlDir) return [];
	const inbox = join(controlDir, "in");
	if (!existsSync(inbox)) return [];
	const out: ControlMessage[] = [];
	for (const file of readdirSync(inbox).filter((f) => f.endsWith(".json")).sort()) {
		const full = join(inbox, file);
		try {
			const parsed = JSON.parse(readFileSync(full, "utf8"));
			if (parsed && typeof parsed.subagentId === "string" && typeof parsed.type === "string") {
				out.push(parsed as ControlMessage);
			}
		} catch {
			/* ignore partial or malformed file */
		} finally {
			try {
				unlinkSync(full);
			} catch {
				/* already removed */
			}
		}
	}
	return out;
}

function resolvePiBinary(): string {
	return process.env.TERMEMU_PI_BIN?.trim() || process.execPath;
}

type WaitInterruption = "pending_messages" | "aborted";
type WaitContext = { signal?: AbortSignal; hasPendingMessages?(): boolean };
type SubagentSpec = {
	name?: string;
	role?: string;
	task: string;
	cwd?: string;
	model?: string;
	thinking?: string;
	tools?: string;
	isolated?: boolean;
};
type TaskRequest = Partial<SubagentSpec> & { tasks?: SubagentSpec[]; background?: boolean };

function waitResult(body: string, details: object, reason?: WaitInterruption) {
	if (!reason) return text(body, details);
	const notice = reason === "aborted"
		? "Wait aborted. Unfinished workers continue in the background."
		: "Wait interrupted by queued messages. Handle them before waiting again. Unfinished workers continue in the background.";
	return text(`${notice}\n\n${body}`, { ...details, interrupted: true, reason });
}

export default function (pi: any) {
	if (isSubagent()) return;
	announce(pi, "emu-subagents");

	const workers = new Map<string, SubagentHandle>();
	const completionOutbox: SubagentHandle[] = [];
	const activeWaits = new Set<() => void>();
	let shuttingDown = false;
	let triggerTurn = true;
	let outboxTimer: ReturnType<typeof setTimeout> | null = null;
	let inboxTimer: ReturnType<typeof setInterval> | null = null;
	let lastCtx: any = null;

	const emitWorker = (ctx: any, sub: SubagentHandle) => {
		if (!loadEmuSettings(process.env).tools.liveJobWidgets) return;
		emit(ctx ?? lastCtx, "emu.worker", subagentToWorkerPayload(sub));
	};

	const emitA2a = (ctx: any, from: string, to: string | null, body: string, channel: string) => {
		emit(ctx ?? lastCtx, "emu.a2a", { from, to, body, channel });
	};

	const flushOutbox = () => {
		if (outboxTimer) {
			clearTimeout(outboxTimer);
			outboxTimer = null;
		}
		if (!completionOutbox.length) return;
		const batch = completionOutbox.splice(0);
		const lines = batch.map(
			(s) =>
				`Subagent ${s.id} (${s.role}) ${s.status} in ${Math.round((s.durationMs ?? 0) / 1000)}s${s.costUsd > 0 ? ` ($${s.costUsd.toFixed(3)})` : ""}:\n${(s.error || s.finalText || "(no output)").slice(0, 1200)}`,
		);
		try {
			pi.sendMessage?.(
				{
					customType: "emu-subagent-result",
					content: lines.join("\n\n---\n\n"),
					display: true,
					details: { workers: batch.map(subagentToWorkerPayload) },
				},
				{ deliverAs: "followUp", triggerTurn },
			);
		} catch {
			/* session shutting down */
		}
	};

	const scheduleOutbox = (sub: SubagentHandle) => {
		completionOutbox.push(sub);
		if (lastCtx?.isIdle?.()) {
			if (!outboxTimer) {
				outboxTimer = setTimeout(flushOutbox, 200);
				(outboxTimer as any).unref?.();
			}
		}
	};

	const steerSubagent = (id: string, message: string, from: string, ctx?: any): boolean => {
		const sub = workers.get(id);
		if (!sub || sub.finalized || !sub.proc?.stdin?.writable) return false;
		sub.proc.stdin.write(`${JSON.stringify({ type: "steer", message })}\n`);
		emitA2a(ctx, from, sub.id, message, "injected");
		emitWorker(ctx, sub);
		return true;
	};

	const ensureInboxPoller = () => {
		if (inboxTimer || !process.env.TERMEMU_EMU_CONTROL_DIR) return;
		const controlDir = process.env.TERMEMU_EMU_CONTROL_DIR;
		mkdirSync(join(controlDir, "in"), { recursive: true });
		inboxTimer = setInterval(() => {
			const hasRunning = [...workers.values()].some((w) => !w.finalized);
			for (const cmd of drainControlInbox(controlDir)) {
				if (cmd.type === "steer_subagent" && cmd.message) {
					steerSubagent(cmd.subagentId, cmd.message, "user");
				} else if (cmd.type === "abort_subagent") {
					const w = workers.get(cmd.subagentId);
					if (w && !w.finalized && w.proc?.stdin?.writable) {
						w.proc.stdin.write(`${JSON.stringify({ type: "abort" })}\n`);
					}
				}
			}
			if (!hasRunning && inboxTimer) {
				clearInterval(inboxTimer);
				inboxTimer = null;
			}
		}, 150);
		(inboxTimer as any).unref?.();
	};

	const spawnSubagent = (
		spec: SubagentSpec,
		parentToolCallId: string | undefined,
		background: boolean,
		ctx: any,
		settings: EmuRuntimeSettings,
	): SubagentHandle => {
		lastCtx = ctx;
		const baseId = (spec.name || spec.role || "worker").replace(/[^a-zA-Z0-9_-]+/g, "").slice(0, 28) || "worker";
		const id = workers.has(baseId) ? `${baseId}-${randomBytes(2).toString("hex")}` : baseId;
		const role = spec.role?.trim() || "subagent";
		const label = spec.name?.trim() || spec.task.split(/\r?\n/)[0].slice(0, 72);
		const baseCwd = spec.cwd?.trim() || ctx?.cwd || process.cwd();
		let worktreePath: string | null = null;
		if (spec.isolated && settings.tasks.allowIsolatedSubagents) {
			worktreePath = createIsolatedWorktree(baseCwd, id, settings.tasks.worktreeBaseDir);
		}
		const cwd = worktreePath ?? baseCwd;

		const args = ["--mode", "rpc", "--no-session", "--no-extensions"];
		const modelSpec = resolveSubagentModelSpec(spec.model, ctx?.model, settings.tasks.perCallModel);
		if (modelSpec) args.push("--model", modelSpec);
		const effectiveThinking = clampSubagentThinking(spec.thinking, settings.tasks.maxPerSpawnEffort);
		if (effectiveThinking) args.push("--thinking", effectiveThinking);
		if (spec.tools?.trim()) args.push("--tools", spec.tools.trim());
		const structuredSuffix = settings.tasks.structuredTaskResults
			? " Format your final reply with concise Markdown headings: ## Summary, ## Changes, ## Verification."
			: "";
		args.push(
			"--append-system-prompt",
			`You are subagent "${id}" (role: ${role}) spawned by Emu. Focus tightly on your assigned task and return a concise, verified result.${structuredSuffix}`,
		);

		const currentDepth = Number.parseInt(process.env.TERMEMU_SUBAGENT_DEPTH ?? "0", 10) || 0;
		const child = spawn(resolvePiBinary(), args, {
			cwd,
			stdio: ["pipe", "pipe", "pipe"],
			env: {
				...process.env,
				TERMEMU_EMU_ROLE: "subagent",
				TERMEMU_SUBAGENT_ID: id,
				TERMEMU_SUBAGENT_DEPTH: String(currentDepth + 1),
			},
		});

		const sub: SubagentHandle = {
			id,
			role,
			label,
			task: spec.task,
			cwd,
			parentToolCallId,
			background,
			status: "running",
			startedMs: Date.now(),
			stepCount: 0,
			steps: [],
			costUsd: 0,
			tokens: 0,
			model: modelSpec || undefined,
			recentOutput: [],
			finalText: "",
			finalized: false,
			proc: child,
			waiters: [],
		};

		workers.set(id, sub);
		ensureInboxPoller();
		emitWorker(ctx, sub);

		let buf = "";
		let settled = false;
		let lastPreviewMs = 0;
		let budgetNoticed = false;
		let runtimeTimer: ReturnType<typeof setTimeout> | null = null;
		const maxRuntimeSecs = settings.tasks.maxSubagentRuntimeSecs;
		if (maxRuntimeSecs > 0) {
			runtimeTimer = setTimeout(() => {
				if (sub.finalized) return;
				sub.error = `Subagent exceeded max runtime (${maxRuntimeSecs}s)`;
				sub.status = "failed";
				try {
					child.kill("SIGTERM");
				} catch {
					/* ignore */
				}
			}, maxRuntimeSecs * 1000);
			(runtimeTimer as any).unref?.();
		}

		const finalize = () => {
			if (sub.finalized) return;
			sub.finalized = true;
			if (runtimeTimer) {
				clearTimeout(runtimeTimer);
				runtimeTimer = null;
			}
			sub.durationMs = Math.max(0, Date.now() - sub.startedMs);
			if (sub.status === "running") sub.status = sub.error ? "failed" : "succeeded";
			emitWorker(ctx, sub);
			if (sub.finalText) {
				emitA2a(ctx, sub.id, "main", sub.finalText.split(/\r?\n/)[0].slice(0, 180), "finished");
			}
			const exitPolicy = settings.tasks.worktreeOnExit.trim().toLowerCase();
			if (worktreePath && (exitPolicy === "remove" || exitPolicy === "delete")) {
				cleanupIsolatedWorktree(baseCwd, worktreePath);
			}
			for (const w of sub.waiters.splice(0)) w();
			if (sub.background && !shuttingDown) scheduleOutbox(sub);
		};

		child.stdout?.on("data", (chunk: Buffer) => {
			buf += chunk.toString("utf8");
			let nl: number;
			while ((nl = buf.indexOf("\n")) >= 0) {
				const line = buf.slice(0, nl).trim();
				buf = buf.slice(nl + 1);
				if (!line.startsWith("{")) continue;
				try {
					const ev = JSON.parse(line);
					const changed = applySubagentRpcEvent(sub, ev);
					const now = Date.now();
					if (changed || (ev.assistantMessageEvent?.type === "text_delta" && now - lastPreviewMs >= 250)) {
						lastPreviewMs = now;
						emitWorker(ctx, sub);
					}
					if (
						!budgetNoticed &&
						settings.tasks.softRequestBudget > 0 &&
						settings.tasks.softRequestBudgetNotice &&
						sub.stepCount >= settings.tasks.softRequestBudget &&
						child.stdin?.writable
					) {
						budgetNoticed = true;
						child.stdin.write(
							`${JSON.stringify({
								type: "steer",
								message: `Soft step budget (${settings.tasks.softRequestBudget} tool calls) reached. Wrap up your findings and return a concise final result now.`,
							})}\n`,
						);
					}
					if (ev.type === "agent_settled" && !settled) {
						settled = true;
						child.stdin?.end();
					}
				} catch {
					/* ignore non-JSON */
				}
			}
		});

		child.stderr?.on("data", (chunk: Buffer) => {
			const msg = chunk.toString("utf8").trim();
			if (msg && !sub.error && msg.toLowerCase().includes("error")) {
				sub.recentOutput = [msg.slice(0, 140)];
			}
		});

		child.on("close", (code) => {
			if (code && code !== 0 && !settled && !sub.error) {
				sub.error = `Subagent exited with code ${code}`;
				sub.status = "failed";
			}
			finalize();
		});
		child.on("error", (err) => {
			sub.error = String(err);
			sub.status = "failed";
			finalize();
		});

		child.stdin?.write(`${JSON.stringify({ type: "prompt", message: spec.task })}\n`);
		return sub;
	};

	// Both registries drain the same kind of waiter list on finalization. Subscribe
	// directly so interruption removes our callbacks without affecting other waits.
	const waitForWorkers = async (
		targets: Pick<SubagentHandle, "finalized" | "waiters">[],
		signal: AbortSignal | undefined,
		ctx: WaitContext,
		timeoutMs = 240_000,
	): Promise<WaitInterruption | undefined> => {
		if (!targets.some((worker) => !worker.finalized)) return;
		const turnSignal: AbortSignal | undefined = ctx?.signal;
		if (signal?.aborted || turnSignal?.aborted) return "aborted";
		if (ctx?.hasPendingMessages?.()) return "pending_messages";

		const { promise, resolve } = Promise.withResolvers<WaitInterruption | undefined>();
		let remaining = 0;
		const done = () => {
			if (--remaining === 0) resolve(undefined);
		};
		for (const worker of targets) {
			if (worker.finalized) continue;
			remaining++;
			worker.waiters.push(done);
		}

		const abort = () => resolve("aborted");
		activeWaits.add(abort);
		signal?.addEventListener("abort", abort, { once: true });
		if (turnSignal !== signal) turnSignal?.addEventListener("abort", abort, { once: true });
		const timer = setTimeout(() => resolve(undefined), Math.max(100, timeoutMs));
		timer.unref?.();
		// Pi exposes queued input as a predicate, not an event. Check it once
		// per active tool call, independent of the number of children or jobs.
		const poll = ctx?.hasPendingMessages && setInterval(() => {
			if (ctx.hasPendingMessages?.()) resolve("pending_messages");
		}, 100);
		poll?.unref?.();
		try {
			return await promise;
		} finally {
			clearTimeout(timer);
			clearInterval(poll);
			signal?.removeEventListener("abort", abort);
			if (turnSignal !== signal) turnSignal?.removeEventListener("abort", abort);
			activeWaits.delete(abort);
			if (remaining) {
				for (const { waiters } of targets) {
					const index = waiters.indexOf(done);
					if (index >= 0) waiters.splice(index, 1);
				}
			}
		}
	};

	pi.on("turn_end", async (event: { outcome: string }, ctx: WaitContext) => {
		lastCtx = ctx;
		if (ctx?.signal?.aborted || event?.outcome === "aborted" || event?.outcome === "error") return;
		triggerTurn = true;
		if (completionOutbox.length > 0) flushOutbox();
	});

	pi.on("agent_settled", (event: { aborted: boolean }, ctx: WaitContext) => {
		lastCtx = ctx;
		// A child can finish after turn_end but before Pi becomes idle. Deliver
		// its result even on Escape, without restarting the cancelled run.
		triggerTurn = !event.aborted;
		if (completionOutbox.length > 0) flushOutbox();
	});

	pi.on("session_shutdown", async () => {
		shuttingDown = true;
		for (const abort of activeWaits) abort();
		if (inboxTimer) clearInterval(inboxTimer);
		if (outboxTimer) clearTimeout(outboxTimer);
		for (const sub of workers.values()) {
			if (!sub.finalized) {
				try {
					sub.proc?.kill("SIGTERM");
				} catch {
					/* ignore */
				}
			}
		}
	});

	pi.registerTool({
		name: "task",
		label: "Subagents",
		description:
			"Spawn one or more parallel Emu subagents (each runs an isolated `pi --mode rpc` session). Set `background: true` to return immediately and monitor/steer with `wait` and `steer_subagent`.",
		parameters: {
			type: "object",
			properties: {
				task: { type: "string", description: "Single task prompt (when spawning one subagent)" },
				name: { type: "string", description: "Short identifier for the single subagent (e.g. CodeReviewer)" },
				role: { type: "string", description: "Optional role label (e.g. scout, reviewer, worker)" },
				background: { type: "boolean", description: "If true, spawn and return immediately without waiting" },
				isolated: { type: "boolean", description: "If true (and enabled in Emu Settings), run in an isolated git worktree" },
				tasks: {
					type: "array",
					description: "Multiple parallel subagent tasks to spawn together",
					items: {
						type: "object",
						properties: {
							name: { type: "string" },
							role: { type: "string" },
							task: { type: "string" },
							cwd: { type: "string" },
							model: { type: "string" },
							thinking: { type: "string" },
							tools: { type: "string" },
							isolated: { type: "boolean" },
						},
						required: ["task"],
					},
				},
			},
		},
		async execute(toolCallId: string, params: TaskRequest, signal: AbortSignal | undefined, _onUpdate: unknown, ctx: WaitContext) {
			if (signal?.aborted || ctx?.signal?.aborted) {
				return text("Task aborted before starting.", { subagents: [], interrupted: true, reason: "aborted" });
			}
			const settings = loadEmuSettings(process.env);
			const currentDepth = Number.parseInt(process.env.TERMEMU_SUBAGENT_DEPTH ?? "0", 10) || 0;
			const maxDepth = resolveMaxRecursionDepth(settings.tasks.maxTaskRecursion);
			if (currentDepth >= maxDepth) {
				return text(
					`Error: Subagent recursion limit reached (depth ${currentDepth} >= max ${settings.tasks.maxTaskRecursion}). Complete this task directly.`,
					{ ok: false, depth: currentDepth, maxDepth },
				);
			}

			const specs = Array.isArray(params?.tasks) && params.tasks.length > 0
				? params.tasks
				: params?.task
					? [{ name: params.name, role: params.role, task: params.task, isolated: params.isolated }]
					: [];
			if (!specs.length) return text("Error: provide `task` or `tasks[]`.", { ok: false });

			const runningNow = [...workers.values()].filter((w) => !w.finalized).length;
			const maxConcurrent = Math.max(1, settings.tasks.maxConcurrentTasks || 32);
			if (runningNow + specs.length > maxConcurrent) {
				return text(
					`Error: Spawning ${specs.length} subagent(s) would exceed Max Concurrent Tasks (${maxConcurrent}; ${runningNow} active). Wait for running subagents first.`,
					{ ok: false, runningNow, maxConcurrent },
				);
			}

			const background = Boolean(params?.background);
			const spawned = specs.map((s) => spawnSubagent(s, toolCallId, background, ctx, settings));
			if (background) {
				return text(
					`Spawned ${spawned.length} background subagent(s): ${spawned.map((s: SubagentHandle) => s.id).join(", ")}`,
					{ subagents: spawned.map(subagentToWorkerPayload) },
				);
			}
			const interruption = await waitForWorkers(spawned, signal, ctx);
			const body = spawned
				.map((s) => {
					if (interruption && !s.finalized) {
						s.background = true;
						emitWorker(ctx, s);
						return `## ${s.id} (background)`;
					}
					return `## ${s.id} (${s.status}${s.costUsd > 0 ? `, $${s.costUsd.toFixed(3)}` : ""})\n${s.error || s.finalText || "(no output)"}`;
				})
				.join("\n\n");
			return waitResult(body, { subagents: spawned.map(subagentToWorkerPayload) }, interruption);
		},
	});

	pi.registerTool({
		name: "wait",
		label: "Wait",
		description:
			"Wait for running background subagents and/or background shell jobs to finish, returning structured job snapshots.",
		parameters: {
			type: "object",
			properties: {
				ids: { type: "array", items: { type: "string" }, description: "Optional worker IDs to wait on (default: all active)" },
				timeout_ms: { type: "number", description: "Max wait duration in ms (default 240000)" },
			},
		},
		async execute(_toolCallId: string, params: { ids?: string[]; timeout_ms?: number }, signal: AbortSignal | undefined, _onUpdate: unknown, ctx: WaitContext) {
			lastCtx = ctx;
			const bg = getBgRegistry();
			const wanted = Array.isArray(params?.ids) && params.ids.length ? new Set<string>(params.ids) : null;
			const targetSubs = [...workers.values()].filter((s) => (wanted ? wanted.has(s.id) : !s.finalized));
			const targetBg = [...bg.jobs.values()].filter((j) => (wanted ? wanted.has(j.id) : !j.finalized));
			const timeoutMs = Number(params?.timeout_ms ?? 240_000);

			const interruption = await waitForWorkers([...targetSubs, ...targetBg], signal, ctx, timeoutMs);

			// Cancel consumed subagents from outbox so they aren't delivered twice.
			for (const s of targetSubs) {
				const idx = completionOutbox.indexOf(s);
				if (idx >= 0) completionOutbox.splice(idx, 1);
			}

			const allJobs = [
				...targetSubs.map((s) => ({
					id: s.id,
					type: "task",
					status: s.status === "succeeded" ? "completed" : s.status,
					label: s.label,
					durationMs: s.durationMs ?? Math.max(0, Date.now() - s.startedMs),
					cost: s.costUsd > 0 ? s.costUsd : undefined,
					resolvedModel: s.model,
				})),
				...targetBg.map((j) => ({
					...jobToWorkerPayload(j),
					type: "bash",
					status: j.status === "succeeded" ? "completed" : j.status,
					durationMs: j.durationMs ?? Math.max(0, Date.now() - j.startedMs),
				})),
			];

			if (!allJobs.length) return text("No active subagents or background jobs to wait on.", { op: "wait", jobs: [] });
			const summary = [
				...targetSubs.map((s) => interruption && !s.finalized
					? `### ${s.id} [${s.status}]`
					: `### ${s.id} [${s.status}]\n${s.error || s.finalText || "(running)"}`),
				...targetBg.map((j) => {
					if (interruption && !j.finalized) return `### ${j.id} [${j.status}]`;
					const tail = j.bytesWritten > 0 ? readBoundedLogTail(j.logPath, 12_288) : j.recentOutput.join("\n") || "(no output)";
					return `### ${j.id} [${j.status}]\n${tail}`;
				}),
			].join("\n\n");
			return waitResult(summary, { op: "wait", jobs: allJobs }, interruption);
		},
	});

	pi.registerTool({
		name: "steer_subagent",
		label: "Steer subagent",
		description: "Inject a live steering instruction into a running subagent mid-turn and log an A2A message.",
		parameters: {
			type: "object",
			properties: {
				subagent_id: { type: "string", minLength: 1, description: "ID of the running subagent" },
				message: { type: "string", minLength: 1, description: "Steering instruction to inject" },
			},
			required: ["subagent_id", "message"],
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const ok = steerSubagent(params.subagent_id, params.message, "main", ctx);
			return text(
				ok
					? `Steered subagent ${params.subagent_id}.`
					: `Subagent '${params.subagent_id}' is not running or cannot be steered.`,
				{ ok, subagentId: params.subagent_id },
			);
		},
	});

	pi.registerTool({
		name: "agent_message",
		label: "Agent message",
		description: "Send an agent-to-agent message to a running subagent (or log a peer coordination note).",
		parameters: {
			type: "object",
			properties: {
				to: { type: "string", minLength: 1, description: "Recipient subagent ID" },
				message: { type: "string", minLength: 1, description: "Message body" },
				channel: { type: "string", description: "Optional channel tag (injected, woken, note)" },
			},
			required: ["to", "message"],
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const sub = workers.get(params.to);
			if (sub && !sub.finalized && sub.proc?.stdin?.writable) {
				sub.proc.stdin.write(`${JSON.stringify({ type: "steer", message: params.message })}\n`);
				emitA2a(ctx, "main", sub.id, params.message, params.channel || "injected");
				return text(`Delivered message to running subagent ${sub.id}.`, { delivered: true, to: sub.id });
			}
			emitA2a(ctx, "main", params.to, params.message, params.channel || "note");
			return text(`Logged message for ${params.to} (not currently running).`, { delivered: false, to: params.to });
		},
	});
}

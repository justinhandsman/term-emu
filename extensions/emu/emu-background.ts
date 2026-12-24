// emu-background — detached background shell jobs with process-group cleanup and `emu.worker` updates.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { closeSync, createWriteStream, mkdirSync, openSync, readSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { announce, emit, loadEmuSettings, text } from "./lib/emu.ts";

const MAX_OUTPUT_BYTES = 20 * 1024 * 1024;
const MAX_RECENT_LINES = 8;
const MAX_SNAPSHOT_LINES = 200;
const MAX_SNAPSHOT_BYTES = 16 * 1024;
const MAX_CURRENT_LINE_CHARS = 4096;
const EMIT_THROTTLE_MS = 250;
const HEARTBEAT_MS = 3_000;

// Strip ANSI CSI, OSC, and 2-byte ESC sequences for readable UI snapshots and progress parsing.
const ANSI_ESCAPE_RE = /\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-Z\\-_])/g;

export function stripAnsi(input: string): string {
	return input.replace(ANSI_ESCAPE_RE, "");
}

export type OutputStreamState = {
	completedLines: string[];
	currentLine: string;
	pendingCr: boolean;
};

export function createOutputStreamState(): OutputStreamState {
	return { completedLines: [], currentLine: "", pendingCr: false };
}

export function pushOutputChunk(state: OutputStreamState, raw: string): boolean {
	const cleaned = stripAnsi(raw);
	if (!cleaned) return false;
	let changed = false;

	const commitLine = () => {
		state.completedLines.push(state.currentLine.trimEnd());
		if (state.completedLines.length > MAX_SNAPSHOT_LINES) {
			state.completedLines.splice(0, state.completedLines.length - MAX_SNAPSHOT_LINES);
		}
		state.currentLine = "";
		changed = true;
	};

	for (let i = 0; i < cleaned.length; i++) {
		const ch = cleaned[i]!;
		if (state.pendingCr) {
			state.pendingCr = false;
			if (ch === "\n") {
				commitLine();
				continue;
			}
			// Bare CR overwrites the current in-progress line (e.g. pytest "collecting ...").
			state.currentLine = "";
			changed = true;
		}
		if (ch === "\r") {
			state.pendingCr = true;
			continue;
		}
		if (ch === "\n") {
			commitLine();
		} else {
			state.currentLine += ch;
			if (state.currentLine.length > MAX_CURRENT_LINE_CHARS) {
				state.currentLine = `...${state.currentLine.slice(-(MAX_CURRENT_LINE_CHARS / 2))}`;
			}
			changed = true;
		}
	}
	return changed;
}

export function getVisibleOutputLines(state: OutputStreamState): string[] {
	const lines = state.completedLines.slice();
	if (state.currentLine.length > 0) {
		lines.push(state.currentLine.trimEnd());
	}
	return lines;
}

export function getRecentNonEmptyLines(state: OutputStreamState, maxLines = MAX_RECENT_LINES): string[] {
	return getVisibleOutputLines(state)
		.map((l) => l.trim())
		.filter(Boolean)
		.slice(-maxLines);
}

export function getSnapshotOutput(state: OutputStreamState, maxBytes = MAX_SNAPSHOT_BYTES): string {
	const joined = getVisibleOutputLines(state).join("\n");
	if (Buffer.byteLength(joined, "utf8") <= maxBytes) return joined;
	const buf = Buffer.from(joined, "utf8");
	let slice = buf.subarray(buf.length - maxBytes).toString("utf8");
	const firstNl = slice.indexOf("\n");
	if (firstNl >= 0 && firstNl + 1 < slice.length) {
		slice = slice.slice(firstNl + 1);
	}
	return slice;
}

export type JobProgressInfo = {
	progressPct?: number;
	metricHeadline?: string;
};

/** Extracts live test/progress telemetry (especially pytest collection, `[ 42%]`, and final summaries). */
export function extractJobProgress(lines: string[], status: "running" | "succeeded" | "failed"): JobProgressInfo {
	let progressPct: number | undefined;
	let collectedCount: number | undefined;
	let finalSummary: string | undefined;

	for (let i = lines.length - 1; i >= 0; i--) {
		const line = lines[i]!.trim();
		if (!line) continue;

		if (progressPct === undefined) {
			const pctMatch = line.match(/\[\s*(\d{1,3})%\s*\]/);
			if (pctMatch) {
				const parsed = Number.parseInt(pctMatch[1]!, 10);
				if (Number.isFinite(parsed) && parsed >= 0 && parsed <= 100) {
					progressPct = parsed;
				}
			}
		}

		if (finalSummary === undefined) {
			// Match pytest summary lines like "12 passed, 1 failed in 4.21s" or "42 passed in 1.05s".
			const cleaned = line.replace(/^=+\s*|\s*=+$/g, "").trim();
			const summaryParts = cleaned.match(
				/\b\d+\s+(?:passed|failed|error|errors|skipped|xfailed|xpassed)(?:,\s*\d+\s+(?:passed|failed|error|errors|skipped|xfailed|xpassed|warnings?))*/i,
			);
			if (summaryParts && /\bin\s+\d+(?:\.\d+)?s\b/i.test(cleaned)) {
				finalSummary = summaryParts[0]!;
			}
		}

		if (collectedCount === undefined) {
			const collMatch = line.match(/\bcollected\s+(\d+)\s+items?\b/i);
			if (collMatch) {
				const n = Number.parseInt(collMatch[1]!, 10);
				if (Number.isFinite(n) && n >= 0) collectedCount = n;
			}
		}
	}

	if (finalSummary) {
		return {
			progressPct: status === "running" ? progressPct : 100,
			metricHeadline: finalSummary,
		};
	}
	if (progressPct !== undefined) {
		return {
			progressPct,
			metricHeadline: collectedCount !== undefined ? `Tests (${collectedCount}) ${progressPct}%` : `Tests ${progressPct}%`,
		};
	}
	if (collectedCount !== undefined) {
		return {
			metricHeadline: `Collected ${collectedCount} items`,
		};
	}
	return {};
}

export type BgJob = {
	id: string;
	parentToolCallId?: string;
	command: string;
	cwd: string;
	pid?: number;
	status: "running" | "succeeded" | "failed";
	startedMs: number;
	durationMs?: number;
	exitCode?: number | null;
	logPath: string;
	bytesWritten: number;
	recentOutput: string[];
	outputStream: OutputStreamState;
	finalized: boolean;
	waiters: Array<() => void>;
	kill: () => void;
};

export type BgRegistry = {
	jobs: Map<string, BgJob>;
	waitForJob: (job: BgJob, timeoutMs?: number) => Promise<BgJob>;
};

const GLOBAL_KEY = "__emuBgRegistry";

export function getBgRegistry(): BgRegistry {
	const g = globalThis as any;
	if (!g[GLOBAL_KEY]) {
		g[GLOBAL_KEY] = {
			jobs: new Map<string, BgJob>(),
			waitForJob(job: BgJob, timeoutMs = 120_000): Promise<BgJob> {
				if (job.finalized) return Promise.resolve(job);
				return new Promise((resolve) => {
					const done = () => {
						clearTimeout(timer);
						resolve(job);
					};
					const timer = setTimeout(() => {
						const idx = job.waiters.indexOf(done);
						if (idx >= 0) job.waiters.splice(idx, 1);
						resolve(job);
					}, Math.max(100, timeoutMs));
					(timer as any).unref?.();
					job.waiters.push(done);
				});
			},
		} satisfies BgRegistry;
	}
	return g[GLOBAL_KEY] as BgRegistry;
}

export function jobToWorkerPayload(job: BgJob) {
	const visibleLines = getVisibleOutputLines(job.outputStream);
	const outputTail = getSnapshotOutput(job.outputStream);
	const recent = job.recentOutput.slice(-6);
	const progress = extractJobProgress(visibleLines, job.status);
	const defaultSummary =
		job.status === "running"
			? job.pid
				? `running (pid ${job.pid})`
				: "running"
			: `exit ${job.exitCode ?? 0}`;
	return {
		id: job.id,
		parent_tool_call_id: job.parentToolCallId ?? null,
		kind: "background_job",
		role: "bash",
		label: job.command.length > 72 ? `${job.command.slice(0, 69)}...` : job.command,
		prompt: job.command,
		status: job.status,
		summary: recent[recent.length - 1] ?? defaultSummary,
		output: outputTail,
		output_mode: "snapshot",
		recent_output: recent,
		progress_pct: progress.progressPct ?? null,
		metric_headline: progress.metricHeadline ?? null,
		bytes_written: job.bytesWritten,
		pid: job.pid ?? null,
		exit_code: job.exitCode ?? null,
		log_path: job.logPath,
		cwd: job.cwd,
		started_ms: job.startedMs,
		duration_ms: job.durationMs ?? null,
	};
}

export function readBoundedLogTail(logPath: string, maxBytes = 16_384): string {
	try {
		const size = statSync(logPath).size;
		if (size <= 0) return "(no output)";
		const readLen = Math.min(size, maxBytes);
		const start = Math.max(0, size - readLen);
		const fd = openSync(logPath, "r");
		try {
			const buf = Buffer.alloc(readLen);
			const n = readSync(fd, buf, 0, readLen, start);
			const slice = buf.subarray(0, n).toString("utf8");
			return start > 0 ? `... (showing last ${n} of ${size} bytes; full log: ${logPath})\n${slice}` : slice;
		} finally {
			closeSync(fd);
		}
	} catch (err) {
		return `Failed to read log (${logPath}): ${String(err)}`;
	}
}

export function startBackgroundJob(
	command: string,
	cwd: string,
	onUpdate: (job: BgJob) => void,
	onFinish?: (job: BgJob) => void,
	parentToolCallId?: string,
): BgJob {
	const id = `bg-${randomBytes(3).toString("hex")}`;
	const logDir = join(tmpdir(), `emu-bg-${process.pid}`);
	mkdirSync(logDir, { recursive: true });
	const logPath = join(logDir, `${id}.log`);
	const out = createWriteStream(logPath, { flags: "a" });
	const shell = process.env.SHELL || "/bin/zsh";
	const isWin = process.platform === "win32";
	// Ensure Python (pytest, uvicorn, etc.) flushes stdout immediately on non-TTY pipes instead of
	// block-buffering 8 KiB until process exit.
	const childEnv = {
		...process.env,
		PYTHONUNBUFFERED: process.env.PYTHONUNBUFFERED ?? "1",
	};
	const child = spawn(isWin ? "cmd.exe" : shell, isWin ? ["/d", "/s", "/c", command] : ["-c", command], {
		cwd,
		env: childEnv,
		detached: !isWin,
		stdio: ["ignore", "pipe", "pipe"],
	});

	const job: BgJob = {
		id,
		parentToolCallId,
		command,
		cwd,
		pid: child.pid,
		status: "running",
		startedMs: Date.now(),
		logPath,
		bytesWritten: 0,
		recentOutput: [],
		outputStream: createOutputStreamState(),
		finalized: false,
		waiters: [],
		kill() {
			if (job.finalized) return;
			try {
				if (!isWin && child.pid) process.kill(-child.pid, "SIGTERM");
				else child.kill("SIGTERM");
			} catch {
				/* already exited */
			}
			const killer = setTimeout(() => {
				if (job.finalized) return;
				try {
					if (!isWin && child.pid) process.kill(-child.pid, "SIGKILL");
					else child.kill("SIGKILL");
				} catch {
					/* ignore */
				}
			}, 2500);
			(killer as any).unref?.();
		},
	};

	const reg = getBgRegistry();
	reg.jobs.set(id, job);
	onUpdate(job);

	// Leading + trailing throttle: the very first output chunk emits immediately (lastEmit starts
	// at 0) and any burst within EMIT_THROTTLE_MS flushes via a trailing timer so live output is
	// never dropped during long quiet phases between tests.
	let lastEmit = 0;
	let pendingEmitTimer: ReturnType<typeof setTimeout> | null = null;
	const emitNow = () => {
		if (pendingEmitTimer) {
			clearTimeout(pendingEmitTimer);
			pendingEmitTimer = null;
		}
		lastEmit = Date.now();
		onUpdate(job);
	};
	const scheduleUpdate = () => {
		if (job.finalized) return;
		const elapsed = Date.now() - lastEmit;
		if (elapsed >= EMIT_THROTTLE_MS) {
			emitNow();
		} else if (!pendingEmitTimer) {
			pendingEmitTimer = setTimeout(() => {
				pendingEmitTimer = null;
				if (!job.finalized) emitNow();
			}, Math.max(10, EMIT_THROTTLE_MS - elapsed));
			(pendingEmitTimer as any).unref?.();
		}
	};

	// Gentle heartbeat keeps the host UI in sync during silent stretches (e.g. fixture/DB setup).
	const heartbeat = setInterval(() => {
		if (job.finalized) return;
		if (Date.now() - lastEmit >= HEARTBEAT_MS) {
			emitNow();
		}
	}, HEARTBEAT_MS);
	(heartbeat as any).unref?.();

	const ingest = (chunk: Buffer) => {
		if (job.finalized) return;
		if (job.bytesWritten < MAX_OUTPUT_BYTES) {
			out.write(chunk);
			job.bytesWritten += chunk.length;
			if (job.bytesWritten >= MAX_OUTPUT_BYTES) {
				out.write("\n[emu-background] output limit (20 MiB) exceeded; terminating job.\n");
				job.kill();
			}
		}
		if (pushOutputChunk(job.outputStream, chunk.toString("utf8"))) {
			job.recentOutput = getRecentNonEmptyLines(job.outputStream, MAX_RECENT_LINES);
			scheduleUpdate();
		}
	};

	child.stdout?.on("data", ingest);
	child.stderr?.on("data", ingest);

	const finalize = (code: number | null) => {
		if (job.finalized) return;
		job.finalized = true;
		clearInterval(heartbeat);
		if (pendingEmitTimer) {
			clearTimeout(pendingEmitTimer);
			pendingEmitTimer = null;
		}
		job.exitCode = code;
		job.durationMs = Math.max(0, Date.now() - job.startedMs);
		job.status = code === 0 ? "succeeded" : "failed";
		job.recentOutput = getRecentNonEmptyLines(job.outputStream, MAX_RECENT_LINES);
		out.end();
		onUpdate(job);
		for (const w of job.waiters.splice(0)) w();
		onFinish?.(job);
	};

	child.on("close", (code) => finalize(code));
	child.on("error", (err) => {
		pushOutputChunk(job.outputStream, `${String(err)}\n`);
		job.recentOutput = getRecentNonEmptyLines(job.outputStream, MAX_RECENT_LINES);
		finalize(1);
	});

	return job;
}

export default function (pi: any) {
	announce(pi, "emu-background");
	const reg = getBgRegistry();

	pi.on("session_shutdown", async () => {
		for (const job of reg.jobs.values()) {
			if (!job.finalized) job.kill();
		}
	});

	pi.registerTool({
		name: "bg_run",
		label: "Background bash",
		description:
			"Run a shell command in the background (detached process group) and return immediately with a job ID. Use `bg_status`, `bg_logs`, `bg_kill`, or `wait` to monitor it.",
		parameters: {
			type: "object",
			properties: {
				command: { type: "string", minLength: 1, description: "Shell command to run in the background" },
				cwd: { type: "string", description: "Optional working directory (defaults to session cwd)" },
			},
			required: ["command"],
		},
		async execute(toolCallId: string, params: any, _s: any, _u: any, ctx: any) {
			const settings = loadEmuSettings(process.env);
			if (!settings.shell.bashEnabled) {
				return text("Bash tool is disabled in Emu Settings (Shell -> Bash Tool).", { ok: false, disabled: true });
			}
			if (!settings.tools.asyncExecution) {
				return text("Async background execution is disabled in Emu Settings (Tools -> Async Execution).", { ok: false, disabled: true });
			}
			const emitWorker = (j: BgJob) => {
				if (loadEmuSettings(process.env).tools.liveJobWidgets) {
					emit(ctx, "emu.worker", jobToWorkerPayload(j));
				}
			};
			const job = startBackgroundJob(
				params.command,
				params.cwd || ctx?.cwd || process.cwd(),
				emitWorker,
				(j) => {
					try {
						pi.sendMessage?.(
							{
								customType: "emu-bg-done",
								content: `Background job ${j.id} (${j.command}) ${j.status} (exit ${j.exitCode ?? "?"}) in ${Math.round((j.durationMs ?? 0) / 1000)}s.\n${j.recentOutput.slice(-6).join("\n")}`,
								display: true,
								details: jobToWorkerPayload(j),
							},
							{ deliverAs: "followUp", triggerTurn: false },
						);
					} catch {
						/* ignore on shutdown */
					}
				},
				toolCallId,
			);
			return text(`Started background job ${job.id} (pid ${job.pid ?? "?"}): ${job.command}`, jobToWorkerPayload(job));
		},
	});

	pi.registerTool({
		name: "bg_status",
		label: "Background status",
		description: "List all background jobs or inspect one job by ID.",
		parameters: {
			type: "object",
			properties: { id: { type: "string", description: "Optional job ID" } },
		},
		async execute(_id: string, params: any) {
			const list = params?.id
				? [reg.jobs.get(params.id)].filter((j): j is BgJob => Boolean(j))
				: [...reg.jobs.values()];
			if (!list.length) return text("No background jobs.", { jobs: [] });
			const lines = list.map(
				(j) => `- ${j.id} [${j.status}${j.exitCode !== undefined && j.exitCode !== null ? ` exit ${j.exitCode}` : ""}]: ${j.command}`,
			);
			return text(lines.join("\n"), { jobs: list.map(jobToWorkerPayload) });
		},
	});

	pi.registerTool({
		name: "bg_logs",
		label: "Background logs",
		description: "Read the tail output of a background job's log file.",
		parameters: {
			type: "object",
			properties: {
				id: { type: "string", minLength: 1, description: "Background job ID" },
				max_bytes: { type: "number", description: "Maximum bytes to read from tail (default 16384)" },
			},
			required: ["id"],
		},
		async execute(_id: string, params: any, _s: any, _u: any, ctx: any) {
			const job = reg.jobs.get(params.id);
			if (!job) return text(`Background job '${params.id}' not found.`, { found: false });
			emit(ctx, "emu.worker", jobToWorkerPayload(job));
			return text(readBoundedLogTail(job.logPath, params.max_bytes ?? 16_384), { id: job.id, logPath: job.logPath });
		},
	});

	pi.registerTool({
		name: "bg_kill",
		label: "Kill background job",
		description: "Terminate a running background job and its process group.",
		parameters: {
			type: "object",
			properties: { id: { type: "string", minLength: 1, description: "Background job ID" } },
			required: ["id"],
		},
		async execute(_id: string, params: any) {
			const job = reg.jobs.get(params.id);
			if (!job) return text(`Background job '${params.id}' not found.`, { killed: false });
			if (job.finalized) return text(`Background job '${params.id}' already finished (${job.status}).`, { killed: false });
			job.kill();
			return text(`Sent SIGTERM to background job ${job.id}.`, { killed: true, id: job.id });
		},
	});

	pi.registerCommand?.("bg", {
		description: "Run a shell command in the background or list running jobs",
		handler: async (args: string, ctx: any) => {
			const cmd = (args ?? "").trim();
			if (!cmd) {
				const running = [...reg.jobs.values()].filter((j) => !j.finalized);
				ctx.ui.notify(
					running.length
						? `Running background jobs: ${running.map((j) => `${j.id} (${j.command.slice(0, 32)})`).join(", ")}`
						: "No running background jobs.",
					"info",
				);
				return;
			}
			const job = startBackgroundJob(cmd, ctx?.cwd || process.cwd(), (j) => emit(ctx, "emu.worker", jobToWorkerPayload(j)));
			ctx.ui.notify(`Started background job ${job.id}: ${cmd}`, "info");
		},
	});
}

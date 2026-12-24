import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type BgJob, createOutputStreamState, getBgRegistry } from "../emu-background.ts";
import emuSubagents from "../emu-subagents.ts";

type Tool = {
	name: string;
	execute(id: string, params: object, signal: AbortSignal | undefined, update: undefined, ctx: object):
		Promise<{ content: { text: string }[]; details: unknown }>;
};
type Hook = (event: object, ctx: object) => void | Promise<void>;

class Harness {
	readonly tools: Record<string, Tool> = {};
	readonly hooks: Record<string, Hook> = {};
	readonly messages: { content: string; triggerTurn: boolean }[] = [];
	readonly quickDone = Promise.withResolvers<void>();
	readonly heldDone = Promise.withResolvers<void>();
	readonly turn = new AbortController();
	pending = false;
	checks = 0;
	readonly ctx = {
		signal: this.turn.signal,
		isIdle: () => false,
		hasPendingMessages: () => {
			this.checks++;
			return this.pending;
		},
		ui: {
			setStatus: (key: string, value: string) => {
				if (key !== "emu.worker") return;
				const worker = JSON.parse(value);
				if (worker.duration_ms === null) return;
				if (worker.id === "quick") this.quickDone.resolve();
				if (worker.id === "held") this.heldDone.resolve();
			},
		},
	};
	readonly job: BgJob = {
		id: "bg-interrupt-test", command: "fixture", cwd: tmpdir(), status: "running", startedMs: Date.now(),
		logPath: "", bytesWritten: 0, recentOutput: [], outputStream: createOutputStreamState(),
		finalized: false, waiters: [],
		kill() { throw new Error("Interrupting a wait must not kill the job"); },
	};

	constructor() {
		emuSubagents({
			registerTool: (tool: Tool) => { this.tools[tool.name] = tool; },
			on: (name: string, hook: Hook) => { this.hooks[name] = hook; },
			sendMessage: ({ content }: { content: string }, { triggerTurn }: { triggerTurn: boolean }) => {
				this.messages.push({ content, triggerTurn });
			},
		});
		getBgRegistry().jobs.set(this.job.id, this.job);
	}

	call(name: string, params: object, signal?: AbortSignal) {
		return this.tools[name].execute(`call-${name}`, params, signal, undefined, this.ctx);
	}

	async finishHeld() {
		const response = await this.call("steer_subagent", { subagent_id: "held", message: "finish" });
		expect(response.details).toMatchObject({ ok: true });
		await this.heldDone.promise;
	}
}

describe("interruptible Emu waits", () => {
	let h: Harness;
	let dir: string;
	const saved = new Map<string, string | undefined>();
	beforeEach(() => {
		dir = mkdtempSync(join(tmpdir(), "emu-wait-"));
		const bin = join(dir, "pi");
		// A real child that exits immediately for 'quick', or only upon steering for 'held'.
		writeFileSync(bin, `#!/bin/sh
IFS= read -r prompt || exit 1
if [ "$TERMEMU_SUBAGENT_ID" = held ]; then
  IFS= read -r steer || exit 2
  case "$steer" in *finish*) ;; *) exit 3 ;; esac
fi
printf '{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"%s result"}]}}\\n' "$TERMEMU_SUBAGENT_ID"
printf '{"type":"agent_settled","aborted":false}\\n'
`, { mode: 0o700 });
		for (const key of ["TERMEMU_PI_BIN", "TERMEMU_EMU_ROLE", "TERMEMU_EMU_SETTINGS_FILE", "TERMEMU_EMU_CONTROL_DIR", "TERMEMU_SUBAGENT_DEPTH"]) {
			saved.set(key, process.env[key]);
			delete process.env[key];
		}
		process.env.TERMEMU_PI_BIN = bin;
		h = new Harness();
	});
	afterEach(async () => {
		await h.hooks.session_shutdown({}, h.ctx);
		getBgRegistry().jobs.delete(h.job.id);
		for (const [key, value] of saved) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		rmSync(dir, { recursive: true, force: true });
	});

	test("queued input releases a mixed wait; the live child still delivers exactly once", async () => {
		await h.call("task", { task: "work", name: "held", background: true });
		const waiting = h.call("wait", { ids: ["held", h.job.id] });
		h.pending = true;
		const result = await waiting;
		expect(result.details).toMatchObject({
			interrupted: true, reason: "pending_messages",
			jobs: [{ id: "held", status: "running" }, { id: h.job.id, status: "running" }],
		});
		expect(h.job.waiters).toHaveLength(0);
		const checks = h.checks;
		h.pending = false;
		await h.finishHeld();
		await h.hooks.turn_end({ outcome: "completed" }, h.ctx);
		await h.hooks.agent_settled({ aborted: false }, h.ctx);
		expect(h.messages).toEqual([{ content: expect.stringContaining("held result"), triggerTurn: true }]);
		// An independent wait must still time out normally; the previous poll must be gone.
		const timeout = await h.tools.wait.execute("timeout", { ids: [h.job.id], timeout_ms: 150 }, undefined, undefined, {});
		expect(timeout.details).toMatchObject({ jobs: [{ status: "running" }] });
		expect(timeout.details).not.toHaveProperty("interrupted");
		expect(h.job.waiters).toHaveLength(0);
		expect(h.checks).toBe(checks);
	});

	test("aborting one wait leaves other subscribers attached to the same job", async () => {
		const params = { ids: [h.job.id] };
		const other = h.call("wait", params);
		const controller = new AbortController();
		const waiting = h.call("wait", params, controller.signal);
		controller.abort();
		expect((await waiting).details).toMatchObject({ interrupted: true, reason: "aborted" });
		expect(h.job.waiters).toHaveLength(1);
		h.job.finalized = true;
		h.job.status = "succeeded";
		for (const notify of h.job.waiters.splice(0)) notify();
		expect((await other).details).toMatchObject({ jobs: [{ id: h.job.id, status: "completed" }] });
	});

	test("input already pending skips subscription, and an already aborted task never spawns", async () => {
		h.pending = true;
		const waiting = h.call("wait", { ids: [h.job.id] });
		expect(h.job.waiters).toHaveLength(0);
		expect((await waiting).details).toMatchObject({ reason: "pending_messages" });
		h.turn.abort();
		const task = await h.call("task", { task: "work", name: "held" });
		expect(task.details).toEqual({ subagents: [], interrupted: true, reason: "aborted" });
	});

	test("foreground batches return finished work and detach only unfinished children", async () => {
		const task = h.call("task", { tasks: [{ name: "quick", task: "first" }, { name: "held", task: "second" }] });
		await h.quickDone.promise;
		h.pending = true;
		const result = await task;
		expect(result.content[0].text).toContain("quick result");
		expect(result.details).toMatchObject({
			interrupted: true, reason: "pending_messages",
			subagents: [{ id: "quick", background: false }, { id: "held", background: true, parent_tool_call_id: "call-task" }],
		});
		h.pending = false;
		await h.finishHeld();
		await h.hooks.turn_end({ outcome: "completed" }, h.ctx);
		expect(h.messages).toEqual([{ content: expect.stringContaining("held result"), triggerTurn: true }]);
		expect(h.messages[0].content).not.toContain("quick result");
	});

	test("Escape interrupts foreground work; a result arriving before settle does not restart Pi", async () => {
		const task = h.call("task", { name: "held", task: "work" });
		h.turn.abort();
		expect((await task).details).toMatchObject({ reason: "aborted", subagents: [{ background: true }] });
		await h.hooks.turn_end({ outcome: "completed" }, h.ctx);
		await h.finishHeld();
		await h.hooks.agent_settled({ aborted: true }, h.ctx);
		expect(h.messages).toEqual([{ content: expect.stringContaining("held result"), triggerTurn: false }]);
	});

	test("uninterrupted task and explicit wait return results without duplicate follow-ups", async () => {
		const task = await h.call("task", { name: "quick", task: "first" });
		expect(task.content[0].text).toContain("quick result");
		expect(task.details).not.toHaveProperty("interrupted");
		await h.call("task", { name: "held", task: "second", background: true });
		const waiting = h.call("wait", { ids: ["held"] });
		await h.finishHeld();
		expect((await waiting).content[0].text).toContain("held result");
		await h.hooks.turn_end({ outcome: "completed" }, h.ctx);
		expect(h.messages).toEqual([]);
	});
});

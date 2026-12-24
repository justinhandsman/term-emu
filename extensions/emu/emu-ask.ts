// emu-ask — structured multiple-choice / free-text questions rendered by the TermEmu UI.
import { announce, loadEmuSettings, text } from "./lib/emu.ts";

const OTHER = "Other\u2026";

function isOtherOption(opt: string): boolean {
	const trimmed = opt.trim();
	const lower = trimmed.toLowerCase();
	return trimmed === OTHER || lower === "other" || lower === "other...";
}

function normalizeSelectOptions(raw: unknown): string[] {
	if (!Array.isArray(raw)) return [];
	const cleaned: string[] = [];
	for (const item of raw) {
		const s = typeof item === "string" ? item.trim() : "";
		if (!s || isOtherOption(s)) continue;
		cleaned.push(s);
	}
	return cleaned.length > 0 ? [...cleaned, OTHER] : [];
}

async function withOptionalTimeout<T>(promise: Promise<T>, timeoutMs: number): Promise<{ timedOut: boolean; value?: T }> {
	if (!Number.isFinite(timeoutMs) || timeoutMs <= 0) {
		return { timedOut: false, value: await promise };
	}
	return new Promise((resolve) => {
		let settled = false;
		const timer = setTimeout(() => {
			if (!settled) {
				settled = true;
				resolve({ timedOut: true });
			}
		}, timeoutMs);
		(timer as any).unref?.();
		promise.then(
			(val) => {
				if (!settled) {
					settled = true;
					clearTimeout(timer);
					resolve({ timedOut: false, value: val });
				}
			},
			() => {
				if (!settled) {
					settled = true;
					clearTimeout(timer);
					resolve({ timedOut: false, value: undefined });
				}
			},
		);
	});
}

export default function (pi: any) {
	announce(pi, "emu-ask");

	pi.registerTool({
		name: "emu_ask_user",
		label: "Ask user",
		description:
			"Ask the user one or more short questions when you would otherwise have to guess. Each question may offer options; the user can always type a custom answer.",
		parameters: {
			type: "object",
			properties: {
				questions: {
					type: "array",
					minItems: 1,
					maxItems: 5,
					items: {
						type: "object",
						properties: {
							question: { type: "string", description: "The question to show" },
							options: {
								type: "array",
								maxItems: 8,
								items: { type: "string" },
								description: "Suggested answers",
							},
							placeholder: { type: "string", description: "Hint for free-text answers" },
						},
						required: ["question"],
					},
				},
			},
			required: ["questions"],
		},
		async execute(_id: string, params: any, _signal: any, _onUpdate: any, ctx: any) {
			const settings = loadEmuSettings(process.env);
			if (!settings.tools.ask) {
				return text("Ask tool is disabled in Emu Settings (Tools -> Ask). Proceed with your best judgment.", {
					answered: false,
					disabled: true,
				});
			}
			if (!ctx?.hasUI) {
				return text("No interactive UI is available in this session. Ask the question in your reply instead.", {
					answered: false,
				});
			}
			const timeoutMs = settings.interaction.askTimeoutSecs > 0 ? settings.interaction.askTimeoutSecs * 1000 : 0;
			const uiOpts = timeoutMs > 0 ? { timeout: timeoutMs } : undefined;
			const questions = Array.isArray(params?.questions) ? params.questions : [];
			if (questions.length === 0) {
				return text("No questions provided.", { answered: false, answers: [] });
			}
			const total = questions.length;
			const answers: { question: string; answer: string | null; timedOut?: boolean }[] = [];
			for (let i = 0; i < total; i++) {
				const q = questions[i];
				const questionText = String(q?.question ?? "").trim();
				const promptTitle = total > 1 ? `[${i + 1}/${total}] ${questionText}` : questionText;
				const selectOptions = normalizeSelectOptions(q?.options);
				let answer: string | undefined;
				let timedOut = false;
				if (selectOptions.length > 0) {
					const sel = await withOptionalTimeout<string | undefined>(
						uiOpts ? ctx.ui.select(promptTitle, selectOptions, uiOpts) : ctx.ui.select(promptTitle, selectOptions),
						timeoutMs,
					);
					if (sel.timedOut) {
						timedOut = true;
					} else if (sel.value === OTHER) {
						const inp = await withOptionalTimeout<string | undefined>(
							uiOpts ? ctx.ui.input(promptTitle, q.placeholder, uiOpts) : ctx.ui.input(promptTitle, q.placeholder),
							timeoutMs,
						);
						timedOut = inp.timedOut;
						answer = inp.value;
					} else {
						answer = sel.value;
					}
				} else {
					const inp = await withOptionalTimeout<string | undefined>(
						uiOpts ? ctx.ui.input(promptTitle, q.placeholder, uiOpts) : ctx.ui.input(promptTitle, q.placeholder),
						timeoutMs,
					);
					timedOut = inp.timedOut;
					answer = inp.value;
				}
				answers.push({ question: questionText, answer: answer ?? null, ...(timedOut ? { timedOut: true } : {}) });
			}
			const summary = answers
				.map((a) => `Q: ${a.question}\nA: ${a.answer ?? (a.timedOut ? "(timed out)" : "(dismissed)")}`)
				.join("\n\n");
			return text(summary, {
				answered: answers.some((a) => a.answer !== null),
				timedOut: answers.some((a) => a.timedOut),
				answers,
			});
		},
	});
}

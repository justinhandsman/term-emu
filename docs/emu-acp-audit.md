# EMU ACP design audit

11 December 2026

The most disruptive failures occurred when several things happened at once. A running agent could cover a second job, and a queue of approvals could cover the entire conversation. The changes prioritize the conversation, the next decision and the controls for steering or stopping work.

## Split panes

At 320 × 400 the model and cost overlapped. The dock left only a few lines of conversation visible. Short panes now start with a collapsed summary. The model label can shrink and secondary telemetry gives way to attachment and turn controls. A draft exposes a compact steering button during a run.

| Before | After |
| --- | --- |
| ![Overlapping model and cost, tall dock](emu-acp-images/before-small.png) | ![Compact worker summary and unobstructed model selector](emu-acp-images/small.png) |

At 380 × 620 a vertical list shows two workers, including the job progress and the agent's current target. More workers scroll inside the list. Wide panes retain the cards. Select a worker to inspect it, use **Main** to return, or **All** to see earlier work.

![Light split pane with two workers](emu-acp-images/light-split.png)

![Wide conversation with failed shell command and live workers](emu-acp-images/live.png)

## Approvals and errors

Three requests at 440 × 580 displaced both the transcript and the composer. The oldest pending request now appears with a count. The complete detail is scrollable. Each decision still targets the specific request by ID. No additional requests are approved by the queue.

| Before | After |
| --- | --- |
| ![Approvals occupy the entire pane](emu-acp-images/before-permission.png) | ![One approval with three pending and the composer visible](emu-acp-images/permission.png) |

Startup notices wrap within a scrollable area. Copy preserves the full error, including recovery instructions.

![Wrapped error with copy and dismiss controls](emu-acp-images/error.png)

## Transcript and inspector

- Empty-state suggestions put editable text in the composer and preserve existing drafts.
- Intermediate responses reserve space for a small copy action alongside the text. Shell results show duration once. Active reads stay outside completed groups.
- The dock replaces duplicate transcript cards. Completed siblings remain visible while their batch runs. Failed workers are counted separately.
- Each worker's call IDs distinguish simultaneous reads of the same path. Cumulative output replaces the previous snapshot. The inspector follows new output within one line of the end and leaves scrollback alone.
- History and configuration widths are subtracted before choosing a layout. An anchored model picker needs room for its card and the composer. Smaller panes use the existing modal picker.

![Subagent inspector in a narrow pane](emu-acp-images/worker.png)

![Background job with elapsed time, progress and output](emu-acp-images/job.png)

## Verification scope

These are GPUI renders of synthetic data in the local working tree, including its in-progress inspector. The before images were captured after consolidating the worker dock and before the responsive layout changes. Dark and light captures covered widths from 320 to 920 logical pixels. Native picker and settings controls could not be rendered through the offscreen capture path. The captures demonstrate layout only. They do not establish frame pacing or end-to-end behavior with a live model.

For regression checks, start two reads of the same file, finish the first with an error, and replay the second snapshot. Verify distinct outcomes with no duplicate text. Resize while a job streams, scroll up, then return to the bottom. Queue three approvals with long command details and check that each decision advances exactly one request. Repeat with a side drawer open.

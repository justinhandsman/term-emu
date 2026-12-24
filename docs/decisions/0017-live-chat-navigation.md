# ADR-017: Keep live chats in their owning panes

## Status
Accepted

## Context
New Chat and History previously replaced the current transcript and stopped its runner. The last saved turn could be older than the conversation on screen. Changing the model also updated shared provider preferences.

## Decision
Keep each chat's runner, pending launch, composer, model selection and rendering state in its existing `AgentView`. Navigate by focusing the owning pane, including primary agent surfaces in other workspaces. Create another tab only for a new conversation or a saved session without an owner. Keep the local history key separate from a backend resume ID.

Store the provider and model alongside the transcript. Override only the launch configuration, not the shared settings. Save during activity and synchronously on close when necessary. Recovery shows partial output and unconfirmed input, but never resubmits messages or restarts tasks.

Show History over the pane so opening it does not change the transcript width. Filter summaries when the query or the list changes and render only visible rows. For saved chats, load the transcript and prepare tool metadata on a background thread. Keep the pane's session ID reserved during loading and enable the composer only after restoration succeeds or fails. A failed restore starts with a fresh local key and does not resume the missing session.

## Consequences
Switching views does not kill work or spawn a second process for a live chat. Open chats retain their resources until closed. Closing a pane or quitting still ends its processes. History listings skip transcript bodies, and streaming wakeups coalesce before the view copies the next snapshot.

use crate::components::{SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{
    ControlSize, Selection, Sizing as _, TextStyle, Theme as BezelTheme, Typeset as _,
};
use bezel::ui::context_menu::{ContextMenu, Place, SecondaryPress as _};
use bezel::ui::menu::Item;
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::table::{self, Column as TableColumn, Width as TableWidth};
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Layout as _, Scaffolding as _,
    SplitStyle, Status as _, status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, Context, DragMoveEvent, Empty, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, canvas, div, };
use crate::theme::px;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use term_core::automations::{find_installed_template_id, template_already_installed};
use term_core::{
    AgentBackend, AutomationRule, AutomationRun, AutomationSchedule, PaneId, TaskId,
    default_automation_templates, default_installed_backend, detect_available_backends,
    now_unix_ms, save_automations, try_load_automations,
};

const MAX_RECORDED_RUNS: usize = 25;
const SCHEDULER_TICK_INTERVAL: Duration = Duration::from_secs(15);
const NARROW_LAYOUT_BREAKPOINT: f32 = 860.0;
const DEFAULT_LIST_WIDTH_PX: f32 = 336.0;
const MIN_LIST_WIDTH_PX: f32 = 240.0;
const MAX_LIST_WIDTH_PX: f32 = 520.0;

#[derive(Debug, Clone)]
pub enum AutomationsViewEvent {
    Focused(PaneId),
    OpenSettings,
    RunAutomation { rule_id: TaskId, scheduled: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RuleFilter {
    #[default]
    All,
    Active,
    Scheduled,
    Paused,
}

impl RuleFilter {
    const LABELS: [&'static str; 4] = ["All", "Active", "Scheduled", "Paused"];

    fn to_index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Active => 1,
            Self::Scheduled => 2,
            Self::Paused => 3,
        }
    }

    fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::All),
            1 => Some(Self::Active),
            2 => Some(Self::Scheduled),
            3 => Some(Self::Paused),
            _ => None,
        }
    }

    fn matches(self, rule: &AutomationRule) -> bool {
        match self {
            Self::All => true,
            Self::Active => rule.enabled,
            Self::Scheduled => rule.schedule.interval_ms().is_some(),
            Self::Paused => !rule.enabled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeTone {
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone)]
struct AutomationsNotice {
    tone: NoticeTone,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorTarget {
    New,
    Edit(TaskId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EditorDraft {
    target: EditorTarget,
    schedule: AutomationSchedule,
    backend: AgentBackend,
    enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightPanelMode {
    Detail,
    Editor(EditorDraft),
    Templates,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutomationsMenuKey {
    Row(TaskId),
    DetailSchedule(TaskId),
    EditorSchedule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackendPickerTarget {
    Detail(TaskId),
    Editor,
}

#[derive(Debug, Clone, Copy)]
enum RowContextAction {
    RunNow(TaskId),
    Edit(TaskId),
    Duplicate(TaskId),
    ToggleEnabled(TaskId),
    Delete(TaskId),
}

#[derive(Clone, Copy)]
struct AutomationsSplitDrag(u64);

/// Workspace Coding Agent Automations pane: manage recurring or on-demand agent rules,
/// edit prompts and schedules, inspect run history, browse deduplicated starter templates,
/// and automatically dispatch due schedules in the background.
pub struct AutomationsView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    pub focus_handle: FocusHandle,
    rules: Vec<AutomationRule>,
    selected_rule_id: Option<TaskId>,
    filter: RuleFilter,
    right_mode: RightPanelMode,
    history_expanded: bool,
    confirm_delete_id: Option<TaskId>,
    load_failed: bool,
    save_in_flight: bool,
    save_pending: bool,
    notice: Option<AutomationsNotice>,
    installed_backends: HashSet<AgentBackend>,
    list_width: f32,
    dragging_split: bool,
    pane_width_px: Rc<Cell<f32>>,
    list_scroll_handle: ScrollHandle,
    detail_scroll_handle: ScrollHandle,
    editor_scroll_handle: ScrollHandle,
    templates_scroll_handle: ScrollHandle,
    context_menu: ContextMenu<Self, AutomationsMenuKey>,
    backend_popup: Popup<BackendPickerTarget>,
    search_input: Entity<TextInput>,
    editor_name_input: Entity<TextInput>,
    editor_desc_input: Entity<TextInput>,
    editor_prompt_input: Entity<TextArea>,
    _scheduler_task: Task<()>,
    _save_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AutomationsViewEvent> for AutomationsView {}

impl Focusable for AutomationsView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AutomationsView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let (rules, load_failed, notice) = match try_load_automations(&root_dir) {
            Ok(rules) => (rules, false, None),
            Err(err) => (
                Vec::new(),
                true,
                Some(AutomationsNotice {
                    tone: NoticeTone::Danger,
                    message: format!(
                        "Could not parse .term-emu/automations.json ({err}). Saves are paused to avoid overwriting your file."
                    ),
                }),
            ),
        };
        let selected_rule_id = rules.first().map(|rule| rule.id);
        let installed_backends: HashSet<AgentBackend> = detect_available_backends()
            .into_iter()
            .filter(|agent| agent.is_installed())
            .map(|agent| agent.backend)
            .collect();

        let search_input = cx.new(|cx| {
            TextInput::new("Search rules, prompts, schedules…", cx).with_font_size(px(12.0))
        });
        let editor_name_input = cx.new(|cx| {
            TextInput::new("Rule name (e.g. Daily PR Triage)", cx).with_font_size(px(12.5))
        });
        let editor_desc_input = cx.new(|cx| {
            TextInput::new("Short summary of what this automation checks or produces", cx)
                .with_font_size(px(12.0))
        });
        let editor_prompt_input = cx.new(|cx| {
            TextArea::new(
                "Write the instructions sent to the coding agent when this rule runs...",
                cx,
            )
            .with_font_size(px(12.5))
            .submit_mode(SubmitMode::CmdEnter)
            .min_height(px(136.0))
            .max_height(px(280.0))
        });

        let theme_sub = cx.observe_global::<AppThemeState>(|_, cx| cx.notify());
        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(AutomationsViewEvent::Focused(this.pane_id));
            cx.notify();
        });
        let search_sub = cx.subscribe_in(&search_input, window, |this, _, event, window, cx| {
            match event {
                TextInputEvent::Changed => {
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    if !this.search_input.read(cx).value().is_empty() {
                        this.search_input.update(cx, |input, cx| input.clear(cx));
                    }
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                _ => {}
            }
        });
        let name_sub = cx.subscribe_in(&editor_name_input, window, |this, _, event, window, cx| {
            match event {
                TextInputEvent::Submit => {
                    this.editor_desc_input
                        .update(cx, |input, cx| input.focus(window, cx));
                }
                TextInputEvent::Cancel => {
                    this.handle_editor_cancel(window, cx);
                }
                _ => {}
            }
        });
        let desc_sub = cx.subscribe_in(&editor_desc_input, window, |this, _, event, window, cx| {
            match event {
                TextInputEvent::Submit => {
                    this.editor_prompt_input
                        .update(cx, |area, cx| area.focus(window, cx));
                }
                TextInputEvent::Cancel => {
                    this.handle_editor_cancel(window, cx);
                }
                _ => {}
            }
        });
        let prompt_sub =
            cx.subscribe_in(&editor_prompt_input, window, |this, _, event, window, cx| {
                match event {
                    TextAreaEvent::Submit => {
                        this.save_editor(window, cx);
                    }
                    TextAreaEvent::Cancel => {
                        this.handle_editor_cancel(window, cx);
                    }
                    TextAreaEvent::Changed => {}
                    _ => {}
                }
            });

        let scheduler_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(SCHEDULER_TICK_INTERVAL)
                    .await;
                let updated = this.update(cx, |view, cx| {
                    view.tick_scheduler(cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        });

        Self {
            pane_id,
            root_dir,
            focus_handle,
            rules,
            selected_rule_id,
            filter: RuleFilter::All,
            right_mode: RightPanelMode::Detail,
            history_expanded: true,
            confirm_delete_id: None,
            load_failed,
            save_in_flight: false,
            save_pending: false,
            notice,
            installed_backends,
            list_width: DEFAULT_LIST_WIDTH_PX,
            dragging_split: false,
            pane_width_px: Rc::new(Cell::new(0.0)),
            list_scroll_handle: ScrollHandle::new(),
            detail_scroll_handle: ScrollHandle::new(),
            editor_scroll_handle: ScrollHandle::new(),
            templates_scroll_handle: ScrollHandle::new(),
            context_menu: ContextMenu::default(),
            backend_popup: Popup::default(),
            search_input,
            editor_name_input,
            editor_desc_input,
            editor_prompt_input,
            _scheduler_task: scheduler_task,
            _save_task: None,
            _subscriptions: vec![
                theme_sub,
                focus_in_sub,
                search_sub,
                name_sub,
                desc_sub,
                prompt_sub,
            ],
        }
    }

    pub fn display_title(&self) -> SharedString {
        SharedString::from("automations")
    }

    fn selected_rule(&self) -> Option<&AutomationRule> {
        self.selected_rule_id
            .and_then(|id| self.rules.iter().find(|r| r.id == id))
            .or_else(|| self.rules.first())
    }

    fn search_query(&self, cx: &gpui::App) -> String {
        self.search_input.read(cx).value().trim().to_string()
    }

    fn backend_installed(&self, backend: AgentBackend) -> bool {
        self.installed_backends.contains(&backend)
    }

    fn close_menus(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.context_menu, cx);
        }
        if self.backend_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.backend_popup);
        }
    }

    fn schedule_persist(&mut self, success_notice: Option<String>, cx: &mut Context<Self>) {
        if self.load_failed {
            self.notice = Some(AutomationsNotice {
                tone: NoticeTone::Danger,
                message: "Fix or remove corrupt .term-emu/automations.json before saving changes."
                    .to_string(),
            });
            return;
        }
        if let Some(msg) = success_notice {
            self.notice = Some(AutomationsNotice {
                tone: NoticeTone::Success,
                message: msg,
            });
        }
        if self.save_in_flight {
            self.save_pending = true;
            return;
        }

        self.save_in_flight = true;
        let root_dir = self.root_dir.clone();
        let rules_snapshot = self.rules.clone();

        self._save_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { save_automations(&root_dir, &rules_snapshot) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.save_in_flight = false;
                if let Err(err) = result {
                    view.notice = Some(AutomationsNotice {
                        tone: NoticeTone::Danger,
                        message: format!("Failed to save automations: {err}"),
                    });
                    cx.notify();
                }
                if view.save_pending {
                    view.save_pending = false;
                    view.schedule_persist(None, cx);
                }
            });
        }));
    }

    fn tick_scheduler(&mut self, cx: &mut Context<Self>) {
        let now_ms = now_unix_ms();
        for rule in &self.rules {
            if rule.is_due(now_ms) {
                cx.emit(AutomationsViewEvent::RunAutomation {
                    rule_id: rule.id,
                    scheduled: true,
                });
            }
        }

        let has_live_timers = self.rules.iter().any(|rule| {
            (rule.enabled && rule.schedule.interval_ms().is_some()) || rule.last_run_ms.is_some()
        });
        if has_live_timers {
            cx.notify();
        }
    }

    fn select_rule(&mut self, rule_id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        let was_editor = matches!(self.right_mode, RightPanelMode::Editor(_));
        self.close_menus(cx);
        self.selected_rule_id = Some(rule_id);
        self.confirm_delete_id = None;
        self.right_mode = RightPanelMode::Detail;
        if was_editor {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn open_new_rule_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus(cx);
        self.confirm_delete_id = None;
        self.editor_name_input.update(cx, |input, cx| input.clear(cx));
        self.editor_desc_input.update(cx, |input, cx| input.clear(cx));
        self.editor_prompt_input
            .update(cx, |area, cx| area.set_value_clean("", cx));
        self.right_mode = RightPanelMode::Editor(EditorDraft {
            target: EditorTarget::New,
            schedule: AutomationSchedule::Manual,
            backend: default_installed_backend(),
            enabled: true,
        });
        self.editor_name_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn open_edit_rule_editor(
        &mut self,
        rule_id: TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rule) = self.rules.iter().find(|r| r.id == rule_id).cloned() else {
            return;
        };
        self.close_menus(cx);
        self.selected_rule_id = Some(rule_id);
        self.confirm_delete_id = None;
        self.editor_name_input
            .update(cx, |input, cx| input.set_value(rule.name, cx));
        self.editor_desc_input
            .update(cx, |input, cx| input.set_value(rule.description, cx));
        self.editor_prompt_input
            .update(cx, |area, cx| area.set_value_clean(rule.prompt, cx));
        self.right_mode = RightPanelMode::Editor(EditorDraft {
            target: EditorTarget::Edit(rule_id),
            schedule: rule.schedule,
            backend: rule.backend,
            enabled: rule.enabled,
        });
        self.editor_name_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn duplicate_rule(&mut self, rule_id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pos) = self.rules.iter().position(|r| r.id == rule_id) else {
            return;
        };
        let copy = duplicate_automation_rule(&self.rules[pos], &self.rules);
        let new_id = copy.id;
        let copy_name = copy.name.clone();
        self.rules.insert(pos + 1, copy);
        self.selected_rule_id = Some(new_id);
        self.filter = RuleFilter::All;
        self.confirm_delete_id = None;
        self.right_mode = RightPanelMode::Detail;
        window.focus(&self.focus_handle, cx);
        self.schedule_persist(
            Some(format!(
                "Duplicated rule as \"{copy_name}\" (paused until enabled)."
            )),
            cx,
        );
        cx.notify();
    }

    fn clear_rule_history(&mut self, rule_id: TaskId, cx: &mut Context<Self>) {
        let cleared_name = if let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) {
            if rule.runs.is_empty() {
                None
            } else {
                rule.runs.clear();
                Some(rule.name.clone())
            }
        } else {
            None
        };
        if let Some(name) = cleared_name {
            self.schedule_persist(Some(format!("Cleared run history for \"{name}\".")), cx);
            cx.notify();
        }
    }

    fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let RightPanelMode::Editor(draft) = self.right_mode else {
            return;
        };

        let name = self.editor_name_input.read(cx).value().trim().to_string();
        let description = self.editor_desc_input.read(cx).value().trim().to_string();
        let prompt = self.editor_prompt_input.read(cx).value().trim().to_string();

        if name.is_empty() {
            self.notice = Some(AutomationsNotice {
                tone: NoticeTone::Warning,
                message: "Give this automation rule a name before saving.".to_string(),
            });
            self.editor_name_input
                .update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        if prompt.is_empty() {
            self.notice = Some(AutomationsNotice {
                tone: NoticeTone::Warning,
                message: "Enter an agent prompt describing what this automation should do."
                    .to_string(),
            });
            self.editor_prompt_input
                .update(cx, |area, cx| area.focus(window, cx));
            cx.notify();
            return;
        }

        self.close_menus(cx);
        let now_ms = now_unix_ms();
        match draft.target {
            EditorTarget::New => {
                let new_id = PaneId::new().0;
                let rule = AutomationRule {
                    id: new_id,
                    name: name.clone(),
                    description,
                    schedule: draft.schedule,
                    prompt,
                    backend: draft.backend,
                    enabled: draft.enabled,
                    last_run_ms: seed_initial_schedule_timestamp(
                        None,
                        draft.enabled,
                        draft.schedule,
                        now_ms,
                    ),
                    runs: Vec::new(),
                };
                self.rules.insert(0, rule);
                self.selected_rule_id = Some(new_id);
                self.filter = RuleFilter::All;
                self.right_mode = RightPanelMode::Detail;
                window.focus(&self.focus_handle, cx);
                self.schedule_persist(Some(format!("Created automation rule \"{name}\".")), cx);
            }
            EditorTarget::Edit(rule_id) => {
                if let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) {
                    rule.name = name.clone();
                    rule.description = description;
                    rule.prompt = prompt;
                    rule.schedule = draft.schedule;
                    rule.backend = draft.backend;
                    rule.enabled = draft.enabled;
                    rule.last_run_ms = seed_initial_schedule_timestamp(
                        rule.last_run_ms,
                        rule.enabled,
                        rule.schedule,
                        now_ms,
                    );
                    self.selected_rule_id = Some(rule_id);
                    self.right_mode = RightPanelMode::Detail;
                    window.focus(&self.focus_handle, cx);
                    self.schedule_persist(Some(format!("Saved changes to \"{name}\".")), cx);
                } else {
                    self.right_mode = RightPanelMode::Detail;
                    window.focus(&self.focus_handle, cx);
                }
            }
        }
        cx.notify();
    }

    fn handle_editor_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.backend_popup);
            return;
        }
        if self.context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.context_menu, cx);
            return;
        }
        self.cancel_editor(window, cx);
    }

    fn cancel_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus(cx);
        self.right_mode = RightPanelMode::Detail;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn toggle_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus(cx);
        self.confirm_delete_id = None;
        let was_editor = matches!(self.right_mode, RightPanelMode::Editor(_));
        self.right_mode = match self.right_mode {
            RightPanelMode::Templates => RightPanelMode::Detail,
            _ => RightPanelMode::Templates,
        };
        if was_editor {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if ks.modifiers.platform
            && !ks.modifiers.alt
            && !ks.modifiers.control
            && !ks.modifiers.shift
            && ks.key.eq_ignore_ascii_case("s")
            && matches!(self.right_mode, RightPanelMode::Editor(_))
        {
            self.save_editor(window, cx);
            cx.stop_propagation();
            return;
        }

        if ks.key == "escape"
            && !ks.modifiers.platform
            && !ks.modifiers.alt
            && !ks.modifiers.control
        {
            if self.backend_popup.is_open() {
                popover::close_popup(self, cx, |v| &mut v.backend_popup);
                cx.stop_propagation();
            } else if self.context_menu.is_open() {
                ContextMenu::close(self, |v| &mut v.context_menu, cx);
                cx.stop_propagation();
            } else if self.confirm_delete_id.is_some() {
                self.cancel_delete_rule(cx);
                cx.stop_propagation();
            } else if matches!(self.right_mode, RightPanelMode::Editor(_)) {
                self.cancel_editor(window, cx);
                cx.stop_propagation();
            } else if matches!(self.right_mode, RightPanelMode::Templates) {
                self.right_mode = RightPanelMode::Detail;
                window.focus(&self.focus_handle, cx);
                cx.stop_propagation();
                cx.notify();
            }
        }
    }

    fn install_template(
        &mut self,
        mut template: AutomationRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if template_already_installed(&self.rules, &template) {
            if let Some(existing_id) = find_installed_template_id(&self.rules, &template) {
                self.select_rule(existing_id, window, cx);
            }
            return;
        }

        let name = template.name.clone();
        let new_id = PaneId::new().0;
        template.id = new_id;
        template.backend = default_installed_backend();
        template.enabled = false;
        template.last_run_ms = None;
        template.runs.clear();
        self.rules.insert(0, template);
        self.selected_rule_id = Some(new_id);
        self.filter = RuleFilter::All;
        self.schedule_persist(
            Some(format!(
                "Added template \"{name}\" (paused — enable or click Run Now when ready)."
            )),
            cx,
        );
        cx.notify();
    }

    fn toggle_rule_enabled(&mut self, rule_id: TaskId, cx: &mut Context<Self>) {
        let now_ms = now_unix_ms();
        if let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) {
            rule.enabled = !rule.enabled;
            rule.last_run_ms = seed_initial_schedule_timestamp(
                rule.last_run_ms,
                rule.enabled,
                rule.schedule,
                now_ms,
            );
            self.schedule_persist(None, cx);
            cx.notify();
        }
    }

    fn set_rule_schedule(
        &mut self,
        rule_id: TaskId,
        schedule: AutomationSchedule,
        cx: &mut Context<Self>,
    ) {
        let now_ms = now_unix_ms();
        if let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) {
            rule.schedule = schedule;
            rule.last_run_ms =
                seed_initial_schedule_timestamp(rule.last_run_ms, rule.enabled, schedule, now_ms);
            self.schedule_persist(None, cx);
            cx.notify();
        }
    }

    fn set_rule_backend(
        &mut self,
        rule_id: TaskId,
        backend: AgentBackend,
        cx: &mut Context<Self>,
    ) {
        if let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) {
            rule.backend = backend;
            self.schedule_persist(None, cx);
            cx.notify();
        }
    }

    fn toggle_detail_schedule_menu(
        &mut self,
        rule_id: TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.backend_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.backend_popup);
        }
        ContextMenu::toggle(
            self,
            |v| &mut v.context_menu,
            AutomationsMenuKey::DetailSchedule(rule_id),
            Place::Below,
            |view, _, _| {
                let current = view
                    .rules
                    .iter()
                    .find(|r| r.id == rule_id)
                    .map(|r| r.schedule)
                    .unwrap_or_default();
                let items: Vec<Item> = AutomationSchedule::ALL
                    .iter()
                    .map(|&schedule| {
                        Item::action(schedule.label())
                            .with_icon(glyph::Clock)
                            .with_description(schedule.description())
                            .checked(schedule == current)
                    })
                    .collect();
                (
                    items,
                    move |view: &mut AutomationsView, path: &[usize], _, cx| {
                        if let Some(&idx) = path.first()
                            && let Some(&schedule) = AutomationSchedule::ALL.get(idx)
                        {
                            view.set_rule_schedule(rule_id, schedule, cx);
                        }
                    },
                )
            },
            window,
            cx,
        );
    }

    fn toggle_editor_schedule_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.backend_popup);
        }
        ContextMenu::toggle(
            self,
            |v| &mut v.context_menu,
            AutomationsMenuKey::EditorSchedule,
            Place::Below,
            |view, _, _| {
                let current = match view.right_mode {
                    RightPanelMode::Editor(draft) => draft.schedule,
                    _ => AutomationSchedule::Manual,
                };
                let items: Vec<Item> = AutomationSchedule::ALL
                    .iter()
                    .map(|&schedule| {
                        Item::action(schedule.label())
                            .with_icon(glyph::Clock)
                            .with_description(schedule.description())
                            .checked(schedule == current)
                    })
                    .collect();
                (
                    items,
                    move |view: &mut AutomationsView, path: &[usize], _, cx| {
                        if let Some(&idx) = path.first()
                            && let Some(&schedule) = AutomationSchedule::ALL.get(idx)
                            && let RightPanelMode::Editor(ref mut draft) = view.right_mode
                        {
                            draft.schedule = schedule;
                            cx.notify();
                        }
                    },
                )
            },
            window,
            cx,
        );
    }

    fn open_row_context_menu(
        &mut self,
        rule_id: TaskId,
        enabled: bool,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.backend_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.backend_popup);
        }
        let toggle_label = if enabled { "Pause" } else { "Enable" };
        let toggle_glyph = if enabled { glyph::Pause } else { glyph::Play };

        let items = vec![
            Item::action("Run Now").with_icon(glyph::Play),
            Item::action("Edit").with_icon(glyph::SlidersHorizontal),
            Item::action("Duplicate").with_icon(glyph::CopyPlus),
            Item::action(toggle_label).with_icon(toggle_glyph),
            Item::Separator,
            Item::action("Delete").with_icon(glyph::Trash),
        ];

        let actions = [
            Some(RowContextAction::RunNow(rule_id)),
            Some(RowContextAction::Edit(rule_id)),
            Some(RowContextAction::Duplicate(rule_id)),
            Some(RowContextAction::ToggleEnabled(rule_id)),
            None,
            Some(RowContextAction::Delete(rule_id)),
        ];

        self.context_menu.open(
            AutomationsMenuKey::Row(rule_id),
            Place::At(position),
            items,
            move |view: &mut AutomationsView, path: &[usize], window, cx| {
                let Some(&idx) = path.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).copied() else {
                    return;
                };
                match action {
                    RowContextAction::RunNow(id) => view.run_rule_now(id, cx),
                    RowContextAction::Edit(id) => view.open_edit_rule_editor(id, window, cx),
                    RowContextAction::Duplicate(id) => view.duplicate_rule(id, window, cx),
                    RowContextAction::ToggleEnabled(id) => view.toggle_rule_enabled(id, cx),
                    RowContextAction::Delete(id) => {
                        view.selected_rule_id = Some(id);
                        view.right_mode = RightPanelMode::Detail;
                        view.request_delete_rule(id, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    fn render_backend_picker_menu(
        &self,
        target: BackendPickerTarget,
        selected_backend: AgentBackend,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let active_target = self.backend_popup.get().copied()?;
        if active_target != target {
            return None;
        }
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .w(px(230.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(AgentBackend::ENABLED.iter().enumerate().map(|(idx, &backend)| {
                    let is_selected = backend == selected_backend;
                    let installed = self.backend_installed(backend);
                    let dot_color = if installed { bt.success } else { bt.text_faint };
                    popover::menu_row(bt, is_selected, None)
                        .id(SharedString::from(format!(
                            "auto-backend-opt-{pane_key}-{idx}"
                        )))
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .justify_between()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match target {
                                BackendPickerTarget::Detail(rule_id) => {
                                    this.set_rule_backend(rule_id, backend, cx);
                                }
                                BackendPickerTarget::Editor => {
                                    if let RightPanelMode::Editor(ref mut draft) = this.right_mode {
                                        draft.backend = backend;
                                    }
                                }
                            }
                            popover::close_popup(this, cx, |v| &mut v.backend_popup);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(status_dot(dot_color))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_style(TextStyle::Body)
                                        .text_color(if installed || is_selected {
                                            bt.text
                                        } else {
                                            bt.text_muted
                                        })
                                        .child(backend.display_name()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(if installed {
                                            bt.success_muted
                                        } else {
                                            bt.text_faint
                                        })
                                        .child(if installed { "Installed" } else { "Unavailable" }),
                                )
                                .when(is_selected, |el| {
                                    el.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.5))
                                            .text_color(bt.text),
                                    )
                                }),
                        )
                })),
            |v| &mut v.backend_popup,
            cx,
        );

        Some(popover::anchored_menu_below(
            SharedString::from(format!("auto-backend-menu-{pane_key}")),
            card.into_any_element(),
            self.backend_popup.closing_since(),
        ))
    }

    fn run_rule_now(&mut self, rule_id: TaskId, cx: &mut Context<Self>) {
        cx.emit(AutomationsViewEvent::RunAutomation {
            rule_id,
            scheduled: false,
        });
    }

    pub fn rule(&self, rule_id: TaskId) -> Option<&AutomationRule> {
        self.rules.iter().find(|rule| rule.id == rule_id)
    }

    pub fn finish_launch(
        &mut self,
        rule_id: TaskId,
        scheduled: bool,
        launched: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) else {
            return;
        };
        record_launch(rule, scheduled, launched, now_unix_ms());
        self.notice = Some(if launched {
            AutomationsNotice {
                tone: NoticeTone::Success,
                message: format!("Dispatched “{}” to {}.", rule.name, rule.backend.display_name()),
            }
        } else {
            AutomationsNotice {
                tone: NoticeTone::Danger,
                message: format!("Could not open an agent for “{}”. Use Run Now to retry.", rule.name),
            }
        });
        self.schedule_persist(None, cx);
        cx.notify();
    }

    fn request_delete_rule(&mut self, rule_id: TaskId, cx: &mut Context<Self>) {
        self.confirm_delete_id = Some(rule_id);
        cx.notify();
    }

    fn cancel_delete_rule(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete_id = None;
        cx.notify();
    }

    fn confirm_delete_rule(
        &mut self,
        rule_id: TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self.rules.iter().position(|r| r.id == rule_id) else {
            self.confirm_delete_id = None;
            cx.notify();
            return;
        };

        let removed = self.rules.remove(pos);
        self.confirm_delete_id = None;

        if self.selected_rule_id == Some(rule_id) {
            let next_selection = self
                .rules
                .get(pos)
                .or_else(|| pos.checked_sub(1).and_then(|prev| self.rules.get(prev)))
                .map(|r| r.id);
            self.selected_rule_id = next_selection;
        }
        if matches!(
            self.right_mode,
            RightPanelMode::Editor(EditorDraft {
                target: EditorTarget::Edit(id),
                ..
            }) if id == rule_id
        ) {
            self.right_mode = RightPanelMode::Detail;
            window.focus(&self.focus_handle, cx);
        }

        self.schedule_persist(
            Some(format!("Deleted automation rule \"{}\".", removed.name)),
            cx,
        );
        cx.notify();
    }

    fn render_notice_strip(
        &self,
        notice: &AutomationsNotice,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let dismiss = div()
            .id(("auto-banner-dismiss", pane_key))
            .ml_auto()
            .flex_none()
            .size(px(20.0))
            .rounded(px(BezelTheme::control_radius()))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip(|window, cx| Tooltip::text("Dismiss", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.notice = None;
                cx.notify();
            }))
            .child(
                bicons::icon(glyph::X)
                    .size(px(12.0))
                    .text_color(bt.text_muted),
            );

        let strip = match notice.tone {
            NoticeTone::Danger => bt
                .error_strip(notice.message.clone())
                .mt(px(0.0))
                .items_center()
                .child(dismiss),
            NoticeTone::Warning => bt
                .warning_strip(notice.message.clone())
                .mt(px(0.0))
                .items_center()
                .child(dismiss),
            NoticeTone::Success => div()
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(BezelTheme::surface_radius()))
                .border_1()
                .border_color(bt.success.opacity(0.24))
                .bg(bt.success.opacity(0.08))
                .text_style(TextStyle::Callout)
                .text_color(bt.success_muted)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    bicons::icon(glyph::CircleCheck)
                        .size(px(14.0))
                        .text_color(bt.success),
                )
                .child(div().flex_1().min_w_0().child(notice.message.clone()))
                .child(dismiss),
        };

        div()
            .px(px(12.0))
            .pt(px(8.0))
            .flex_none()
            .child(strip)
            .into_any_element()
    }

    fn render_rule_list_row(
        &self,
        rule: &AutomationRule,
        selected: bool,
        now_ms: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let rule_id = rule.id;
        let rule_key = rule_id.as_u64_pair().0;
        let enabled = rule.enabled;
        let next_label = rule.next_run_label(now_ms);
        let hover_bg = bt.element_hover;
        let row_group = SharedString::from(format!("auto-row-grp-{pane_key}-{rule_key}"));

        let subtitle = format!(
            "{} · {} · {}",
            rule.schedule.label(),
            rule.backend.display_name(),
            next_label
        );
        let runs_label = match rule.runs.len() {
            0 => "0 runs".to_string(),
            1 => "1 run".to_string(),
            n => format!("{n} runs"),
        };

        div()
            .id(SharedString::from(format!("auto-row-{pane_key}-{rule_key}")))
            .group(row_group.clone())
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .when(selected, |el| el.bg(bt.element_active))
            .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_rule(rule_id, window, cx);
            }))
            .on_secondary_press(cx.listener(move |this, position, window, cx| {
                this.selected_rule_id = Some(rule_id);
                this.open_row_context_menu(rule_id, enabled, *position, window, cx);
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .gap(px(4.0))
            // Line 1: status dot + rule name | hover Play + Bezel toggle
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(status_dot(if rule.enabled {
                                bt.success
                            } else {
                                bt.text_faint
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_style(TextStyle::Body)
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if rule.enabled {
                                        bt.text
                                    } else {
                                        bt.text_muted
                                    })
                                    .truncate()
                                    .child(rule.name.clone()),
                            ),
                    )
                    .child({
                        let row_tint = if selected {
                            bt.element_active
                        } else {
                            hover_bg
                        };
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(
                                // Zero-width anchor so unhovered rule names reclaim the full
                                // 28px gutter while hover Play floats cleanly beside the toggle.
                                div()
                                    .relative()
                                    .w(px(0.0))
                                    .h(px(22.0))
                                    .flex_none()
                                    .child(
                                        div()
                                            .absolute()
                                            .top(px(0.0))
                                            .right(px(6.0))
                                            .rounded(px(BezelTheme::control_radius()))
                                            .bg(bt.surface.blend(row_tint))
                                            .opacity(0.0)
                                            .group_hover(row_group, |s| s.opacity(1.0))
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "auto-row-run-{pane_key}-{rule_key}"
                                                    )))
                                                    .size(px(22.0))
                                                    .rounded(px(BezelTheme::control_radius()))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .hover(move |s| s.bg(hover_bg))
                                                    .tooltip(|window, cx| {
                                                        Tooltip::text("Run Now", window, cx)
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| {
                                                            cx.stop_propagation();
                                                        },
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.run_rule_now(rule_id, cx);
                                                    }))
                                                    .child(
                                                        bicons::icon(glyph::Play)
                                                            .size(px(11.5))
                                                            .text_color(bt.accent),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(
                                bt.toggle(rule.enabled)
                                    .id(SharedString::from(format!(
                                        "auto-row-sw-{pane_key}-{rule_key}"
                                    )))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_rule_enabled(rule_id, cx);
                                    })),
                            )
                    }),
            )
            // Line 2: compact schedule/backend/countdown subtitle | mono run count
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .pl(px(13.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_faint)
                            .truncate()
                            .child(subtitle),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(ui_font_mono(bt))
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(runs_label),
                    ),
            )
            .into_any_element()
    }

    fn render_rule_list_pane(
        &self,
        is_narrow: bool,
        now_ms: u64,
        bt: &BezelTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let active_selected_id = self.selected_rule().map(|r| r.id);
        let search_query = self.search_query(cx);
        let search_focused = self.search_input.read(cx).focus_handle(cx).is_focused(window);
        let filtered_rules = filter_automation_rules(&self.rules, self.filter, &search_query);

        let filter_bar = bt.segmented(
            SharedString::from(format!("auto-filter-seg-{pane_key}")),
            RuleFilter::LABELS,
            self.filter.to_index(),
            cx.listener(|this, ix: &usize, _, cx| {
                if let Some(filter) = RuleFilter::from_index(*ix) {
                    this.filter = filter;
                    cx.notify();
                }
            }),
        );

        let search_bar = div()
            .w_full()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.input_bg)
            .border_1()
            .border_color(if search_focused {
                bt.border_strong
            } else {
                bt.border
            })
            .flex()
            .items_center()
            .gap(px(6.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.search_input
                        .update(cx, |input, cx| input.focus(window, cx));
                    cx.stop_propagation();
                }),
            )
            .child(
                bicons::icon(glyph::Search)
                    .size(px(12.5))
                    .text_color(if search_focused {
                        bt.accent
                    } else {
                        bt.text_faint
                    }),
            )
            .child(div().flex_1().min_w_0().child(self.search_input.clone()))
            .when(!search_query.is_empty(), |el| {
                el.child(
                    div()
                        .id(("auto-search-clear", pane_key))
                        .size(px(18.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(|window, cx| Tooltip::text("Clear search", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search_input.update(cx, |input, cx| input.clear(cx));
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(glyph::X)
                                .size(px(11.0))
                                .text_color(bt.text_muted),
                        ),
                )
            });

        let has_filters = self.filter != RuleFilter::All || !search_query.is_empty();

        let list_scroll_inner = div()
            .id(("auto-list-scroll", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(filtered_rules.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .px(px(14.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            bt.empty_state(
                                glyph::Zap,
                                if self.rules.is_empty() {
                                    "No automation rules yet"
                                } else {
                                    "No matching rules"
                                },
                                if self.rules.is_empty() {
                                    "Create a rule or install a starter template."
                                } else {
                                    "Adjust your filter or search query."
                                },
                            )
                            .py(px(24.0)),
                        )
                        .when(has_filters, |inner| {
                            inner.child(
                                bt.button("Reset Filters", ButtonStyle::Ghost, None)
                                    .control_size(ControlSize::Small)
                                    .id(("auto-filter-reset", pane_key))
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.filter = RuleFilter::All;
                                        this.search_input.update(cx, |i, cx| i.clear(cx));
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
            .children(filtered_rules.into_iter().map(|rule| {
                let is_selected = active_selected_id == Some(rule.id)
                    && matches!(self.right_mode, RightPanelMode::Detail);
                self.render_rule_list_row(rule, is_selected, now_ms, bt, cx)
            }));

        div()
            .when(!is_narrow, |el| el.w(px(self.list_width)).h_full().flex_shrink_0())
            .when(is_narrow, |el| {
                el.w_full()
                    .max_h(px(248.0))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(bt.border_faint)
            })
            .bg(bt.surface)
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(filter_bar)
                    .child(search_bar),
            )
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("auto-list-vp-{pane_key}")),
                    list_scroll_inner,
                    Axis::Vertical,
                )
                .fill()
                .track_scroll(&self.list_scroll_handle),
            )
            .into_any_element()
    }

    fn render_run_history_table(
        &self,
        rule: &AutomationRule,
        bt: &BezelTheme,
    ) -> AnyElement {
        let columns = [
            TableColumn::new("#", TableWidth::Fixed(px(36.0))),
            TableColumn::new("Status", TableWidth::Fixed(px(88.0))),
            TableColumn::new("Backend", TableWidth::Fixed(px(96.0))),
            TableColumn::new("Summary", TableWidth::Flex(1.0)),
            TableColumn::new("When", TableWidth::Fixed(px(72.0))).align_end(),
        ];

        table::table(bt)
            .child(
                table::header(bt).children(
                    columns
                        .iter()
                        .map(|col| table::header_cell(bt, col, None).cursor_default()),
                ),
            )
            .children(
                rule.runs
                    .iter()
                    .enumerate()
                    .rev()
                    .enumerate()
                    .map(|(row_idx, (orig_idx, run))| {
                        let dot_color = run_status_color(&run.status, bt);
                        let backend_label = infer_run_backend_label(run, rule.backend);
                        let cells = vec![
                            div()
                                .font_family(ui_font_mono(bt))
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(format!("#{}", orig_idx + 1))
                                .into_any_element(),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(status_dot(dot_color))
                                .child(
                                    div()
                                        .text_style(TextStyle::Callout)
                                        .text_color(bt.text)
                                        .truncate()
                                        .child(run.status.clone()),
                                )
                                .into_any_element(),
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(backend_label)
                                .into_any_element(),
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(run.summary.clone())
                                .into_any_element(),
                            div()
                                .font_family(ui_font_mono(bt))
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(format_relative_age(run.started_ms))
                                .into_any_element(),
                        ];
                        table::row(bt, &columns, row_idx == 0, Selection::None, cells)
                    }),
            )
            .into_any_element()
    }

    fn render_detail_panel(
        &self,
        now_ms: u64,
        bt: &BezelTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;

        let Some(rule) = self.selected_rule() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .px(px(24.0))
                .child(bt.empty_state(
                    glyph::Zap,
                    "No automations configured",
                    "Create a custom coding-agent rule with a recurring schedule or install curated templates to automate repetitive repo workflows.",
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            bt.button("New Rule", ButtonStyle::Prominent, None)
                                .control_size(ControlSize::Small)
                                .id(("auto-empty-new", pane_key))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_rule_editor(window, cx);
                                })),
                        )
                        .child(
                            bt.button("Browse Templates", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id(("auto-empty-templates", pane_key))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.right_mode = RightPanelMode::Templates;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element();
        };

        let rule_id = rule.id;
        let rule_key = rule_id.as_u64_pair().0;
        let next_label = rule.next_run_label(now_ms);
        let next_color = countdown_color(rule, &next_label, bt);
        let is_confirming_delete = self.confirm_delete_id == Some(rule_id);
        let run_count = rule.runs.len();
        let backend_installed = self.backend_installed(rule.backend);

        // Schedule dropdown trigger & anchored menu
        let detail_sched_menu = self.context_menu.render_for(
            &AutomationsMenuKey::DetailSchedule(rule_id),
            format!("auto-detail-sched-menu-{pane_key}-{rule_key}"),
            |v| &mut v.context_menu,
            window,
            cx,
        );
        let schedule_trigger = ContextMenu::trigger(
            bt.select_trigger(rule.schedule.label())
                .id(SharedString::from(format!(
                    "auto-detail-sched-{pane_key}-{rule_key}"
                )))
                .w(px(180.0))
                .py(px(5.0))
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_detail_schedule_menu(rule_id, window, cx);
                })),
            |v| &mut v.context_menu,
            AutomationsMenuKey::DetailSchedule(rule_id),
            cx,
        );

        // Agent Backend dropdown trigger & anchored popover with installed status dots
        let backend_target = BackendPickerTarget::Detail(rule_id);
        let detail_backend_menu =
            self.render_backend_picker_menu(backend_target, rule.backend, bt, cx);
        let backend_trigger = popover::menu_trigger_matching(
            bt.select_trigger_with(
                Some(status_dot(if backend_installed {
                    bt.success
                } else {
                    bt.text_faint
                })),
                rule.backend.display_name(),
            )
            .id(SharedString::from(format!(
                "auto-detail-backend-{pane_key}-{rule_key}"
            )))
            .w(px(196.0))
            .py(px(5.0))
            .hover(move |s| s.bg(hover_bg)),
            |v| &mut v.backend_popup,
            move |open| *open == backend_target,
            move |_| backend_target,
            cx,
        );

        let header_box = bt
            .group_box()
            .w_full()
            .child(
                bt.card_row(true)
                    .items_start()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .child(status_dot(if rule.enabled {
                                        bt.success
                                    } else {
                                        bt.text_faint
                                    }))
                                    .child(
                                        div()
                                            .text_style(TextStyle::Title3)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(bt.text)
                                            .child(rule.name.clone()),
                                    )
                                    .child(if rule.enabled {
                                        bt.badge_active("Active")
                                    } else {
                                        bt.badge("Paused")
                                    }),
                            )
                            .when(!rule.description.trim().is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_style(TextStyle::Callout)
                                        .text_color(bt.text_muted)
                                        .child(rule.description.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(7.0))
                            .child(
                                bt.toggle(rule.enabled)
                                    .id(SharedString::from(format!(
                                        "auto-detail-sw-{pane_key}-{rule_key}"
                                    )))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_rule_enabled(rule_id, cx);
                                    })),
                            )
                            .child(
                                bt.button("Run Now", ButtonStyle::Prominent, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!(
                                        "auto-detail-run-{pane_key}-{rule_key}"
                                    )))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.run_rule_now(rule_id, cx);
                                    })),
                            )
                            .child(
                                bt.button("Edit", ButtonStyle::Secondary, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!(
                                        "auto-detail-edit-{pane_key}-{rule_key}"
                                    )))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_edit_rule_editor(rule_id, window, cx);
                                    })),
                            )
                            .child(
                                bt.button("Duplicate", ButtonStyle::Secondary, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!(
                                        "auto-detail-dup-{pane_key}-{rule_key}"
                                    )))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Duplicate automation rule", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.duplicate_rule(rule_id, window, cx);
                                    })),
                            )
                            .when(!is_confirming_delete, |el| {
                                el.child(
                                    bt.ghost(SharedString::from(format!(
                                        "auto-detail-del-{pane_key}-{rule_key}"
                                    )))
                                    .size(px(26.0))
                                    .justify_center()
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Delete rule", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.request_delete_rule(rule_id, cx);
                                    }))
                                    .child(
                                        bicons::icon(glyph::Trash)
                                            .size(px(13.0))
                                            .text_color(bt.danger_muted),
                                    ),
                                )
                            }),
                    ),
            )
            .when(is_confirming_delete, |el| {
                el.child(
                    div().px(px(16.0)).pb(px(12.0)).child(
                        bt.error_strip(format!(
                            "Delete \"{}\" and its {} recorded {}?",
                            rule.name,
                            run_count,
                            if run_count == 1 { "run" } else { "runs" }
                        ))
                        .mt(px(0.0))
                        .items_center()
                        .child(
                            div()
                                .ml_auto()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bt.button("Cancel", ButtonStyle::Ghost, None)
                                        .control_size(ControlSize::Small)
                                        .id(SharedString::from(format!(
                                            "auto-del-cancel-{pane_key}-{rule_key}"
                                        )))
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_delete_rule(cx);
                                        })),
                                )
                                .child(
                                    bt.button("Confirm Delete", ButtonStyle::Destructive, None)
                                        .control_size(ControlSize::Small)
                                        .id(SharedString::from(format!(
                                            "auto-del-confirm-{pane_key}-{rule_key}"
                                        )))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_delete_rule(rule_id, window, cx);
                                        })),
                                ),
                        ),
                    ),
                )
            });

        // Configuration group box with real Bezel dropdown triggers
        let config_box = bt
            .group_box()
            .w_full()
            .child(
                bt.card_row(true)
                    .justify_between()
                    .flex_wrap()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(bt.field_label("Schedule"))
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .child(rule.schedule.description()),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(schedule_trigger)
                            .children(detail_sched_menu),
                    ),
            )
            .child(
                bt.card_row(false)
                    .justify_between()
                    .flex_wrap()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(bt.field_label("Agent Backend"))
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(if backend_installed {
                                        bt.text_muted
                                    } else {
                                        bt.warning_muted
                                    })
                                    .child(if backend_installed {
                                        "CLI detected on this machine"
                                    } else {
                                        "CLI not found in PATH — switch backend or install"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(backend_trigger)
                            .children(detail_backend_menu),
                    ),
            )
            .child(
                bt.card_row(false)
                    .justify_between()
                    .flex_wrap()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(bt.field_label("Next Run"))
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .child(match rule.last_run_ms {
                                        Some(ms) if !rule.runs.is_empty() => {
                                            format!("Last run {}", format_relative_age(ms))
                                        }
                                        _ => "Has not run yet".to_string(),
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(10.0))
                            .py(px(3.0))
                            .rounded_full()
                            .border_1()
                            .border_color(bt.border)
                            .text_style(TextStyle::Caption)
                            .text_color(next_color)
                            .child(status_dot(next_color))
                            .child(next_label),
                    ),
            );

        // Agent Prompt section
        let prompt_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(bt.field_label("Agent Prompt"))
                    .child(
                        bt.button("Edit Prompt", ButtonStyle::Ghost, None)
                            .control_size(ControlSize::Small)
                            .id(SharedString::from(format!(
                                "auto-prompt-edit-{pane_key}-{rule_key}"
                            )))
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_edit_rule_editor(rule_id, window, cx);
                            })),
                    ),
            )
            .child(
                bt.group_box().w_full().child(
                    div()
                        .w_full()
                        .p(px(14.0))
                        .font_family(ui_font_mono(bt))
                        .text_size(px(12.0))
                        .line_height(px(19.0))
                        .text_color(bt.text)
                        .child(rule.prompt.clone()),
                ),
            );

        // Structured Tabular Run History section
        let history_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                bt.collapsible_header("Run History", self.history_expanded)
                                    .id(SharedString::from(format!(
                                        "auto-history-toggle-{pane_key}-{rule_key}"
                                    )))
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.history_expanded = !this.history_expanded;
                                        cx.notify();
                                    })),
                            )
                            .child(if run_count > 0 {
                                bt.badge_active(match run_count {
                                    1 => "1 run".to_string(),
                                    n => format!("{n} runs"),
                                })
                            } else {
                                bt.badge("0 runs")
                            }),
                    )
                    .when(!rule.runs.is_empty(), |el| {
                        el.child(
                            bt.button("Clear History", ButtonStyle::Ghost, None)
                                .control_size(ControlSize::Small)
                                .id(SharedString::from(format!(
                                    "auto-clear-history-{pane_key}-{rule_key}"
                                )))
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Clear recorded run history for this rule", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.clear_rule_history(rule_id, cx);
                                })),
                        )
                    }),
            )
            .when(self.history_expanded, |el| {
                if rule.runs.is_empty() {
                    el.child(
                        bt.group_box().w_full().child(
                            bt.empty_state(
                                glyph::Clock,
                                "No runs recorded yet",
                                "Click Run Now to dispatch immediately or enable a recurring schedule.",
                            )
                            .py(px(24.0)),
                        ),
                    )
                } else {
                    el.child(self.render_run_history_table(rule, bt))
                }
            });

        let detail_scroll_inner = div()
            .id(("auto-detail-scroll", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(18.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(860.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(header_box)
                    .child(config_box)
                    .child(prompt_section)
                    .child(history_section),
            );

        scroll::Viewport::new(
            SharedString::from(format!("auto-detail-vp-{pane_key}")),
            detail_scroll_inner,
            Axis::Vertical,
        )
        .fill()
        .track_scroll(&self.detail_scroll_handle)
        .into_any_element()
    }

    fn render_editor_panel(
        &self,
        draft: EditorDraft,
        is_narrow: bool,
        bt: &BezelTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let is_new = matches!(draft.target, EditorTarget::New);
        let title = if is_new {
            "New Automation Rule"
        } else {
            "Edit Automation Rule"
        };
        let save_label = if is_new { "Create Rule" } else { "Save Changes" };
        let backend_installed = self.backend_installed(draft.backend);

        let editor_sched_menu = self.context_menu.render_for(
            &AutomationsMenuKey::EditorSchedule,
            format!("auto-ed-sched-menu-{pane_key}"),
            |v| &mut v.context_menu,
            window,
            cx,
        );
        let schedule_trigger = ContextMenu::trigger(
            bt.select_trigger(draft.schedule.label())
                .id(SharedString::from(format!("auto-ed-sched-{pane_key}")))
                .w(px(210.0))
                .py(px(5.5))
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_editor_schedule_menu(window, cx);
                })),
            |v| &mut v.context_menu,
            AutomationsMenuKey::EditorSchedule,
            cx,
        );

        let editor_backend_menu =
            self.render_backend_picker_menu(BackendPickerTarget::Editor, draft.backend, bt, cx);
        let backend_trigger = popover::menu_trigger_matching(
            bt.select_trigger_with(
                Some(status_dot(if backend_installed {
                    bt.success
                } else {
                    bt.text_faint
                })),
                draft.backend.display_name(),
            )
            .id(SharedString::from(format!("auto-ed-backend-{pane_key}")))
            .w(px(210.0))
            .py(px(5.5))
            .hover(move |s| s.bg(hover_bg)),
            |v| &mut v.backend_popup,
            |open| *open == BackendPickerTarget::Editor,
            |_| BackendPickerTarget::Editor,
            cx,
        );

        let editor_scroll_inner = div()
            .id(("auto-editor-scroll", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(18.0))
            .child(
                bt.group_box()
                    .w_full()
                    .max_w(px(820.0))
                    // Editor title bar
                    .child(
                        bt.card_row(true)
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .when(is_narrow, |el| {
                                        el.child(
                                            bt.ghost(("auto-ed-back", pane_key))
                                                .size(px(26.0))
                                                .justify_center()
                                                .tooltip(|window, cx| {
                                                    Tooltip::text("Back to rules", window, cx)
                                                })
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.cancel_editor(window, cx);
                                                }))
                                                .child(
                                                    bicons::icon(glyph::ChevronLeft)
                                                        .size(px(14.0))
                                                        .text_color(bt.text_muted),
                                                ),
                                        )
                                    })
                                    .child(
                                        bicons::icon(glyph::Zap)
                                            .size(px(15.0))
                                            .text_color(bt.accent),
                                    )
                                    .child(
                                        div()
                                            .text_style(TextStyle::Headline)
                                            .text_color(bt.text)
                                            .child(title),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_muted)
                                            .child(if draft.enabled {
                                                "Enabled"
                                            } else {
                                                "Paused"
                                            }),
                                    )
                                    .child(
                                        bt.toggle(draft.enabled)
                                            .id(("auto-ed-enabled", pane_key))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let RightPanelMode::Editor(ref mut current) =
                                                    this.right_mode
                                                {
                                                    current.enabled = !current.enabled;
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            ),
                    )
                    // Name & Description inputs
                    .child(
                        bt.card_row(false)
                            .flex_col()
                            .items_stretch()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(bt.field_label("Rule Name"))
                                            .child(
                                                div()
                                                    .text_style(TextStyle::Caption)
                                                    .text_color(bt.text_faint)
                                                    .child("Required"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(34.0))
                                            .px(px(10.0))
                                            .rounded(px(BezelTheme::button_radius()))
                                            .bg(bt.input_bg)
                                            .border_1()
                                            .border_color(bt.border)
                                            .flex()
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(self.editor_name_input.clone()),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(bt.field_label("Description"))
                                            .child(
                                                div()
                                                    .text_style(TextStyle::Caption)
                                                    .text_color(bt.text_faint)
                                                    .child("Optional"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(34.0))
                                            .px(px(10.0))
                                            .rounded(px(BezelTheme::button_radius()))
                                            .bg(bt.input_bg)
                                            .border_1()
                                            .border_color(bt.border)
                                            .flex()
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(self.editor_desc_input.clone()),
                                            ),
                                    ),
                            ),
                    )
                    // Schedule & Agent Backend dropdowns
                    .child(
                        bt.card_row(false)
                            .flex_wrap()
                            .items_start()
                            .gap(px(16.0))
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(bt.field_label("Schedule"))
                                    .child(schedule_trigger)
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_faint)
                                            .child(draft.schedule.description()),
                                    )
                                    .children(editor_sched_menu),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(bt.field_label("Agent Backend"))
                                    .child(backend_trigger)
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(if backend_installed {
                                                bt.text_faint
                                            } else {
                                                bt.warning_muted
                                            })
                                            .child(if backend_installed {
                                                "Installed on PATH"
                                            } else {
                                                "Not detected on PATH"
                                            }),
                                    )
                                    .children(editor_backend_menu),
                            ),
                    )
                    // Prompt editor
                    .child(
                        bt.card_row(false)
                            .flex_col()
                            .items_stretch()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(bt.field_label("Agent Prompt"))
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_faint)
                                            .child("⌘↵ to save · Enter for new line"),
                                    ),
                            )
                            .child(div().w_full().min_w_0().child(self.editor_prompt_input.clone())),
                    )
                    // Footer actions
                    .child(
                        bt.card_row(false)
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                bt.button("Cancel", ButtonStyle::Ghost, None)
                                    .control_size(ControlSize::Small)
                                    .id(("auto-ed-cancel", pane_key))
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_editor(window, cx);
                                    })),
                            )
                            .child(
                                bt.button(save_label, ButtonStyle::Prominent, None)
                                    .control_size(ControlSize::Small)
                                    .id(("auto-ed-save", pane_key))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_editor(window, cx);
                                    })),
                            ),
                    ),
            );

        scroll::Viewport::new(
            SharedString::from(format!("auto-editor-vp-{pane_key}")),
            editor_scroll_inner,
            Axis::Vertical,
        )
        .fill()
        .track_scroll(&self.editor_scroll_handle)
        .into_any_element()
    }

    fn render_template_row(
        &self,
        template: &AutomationRule,
        idx: usize,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let existing_id = find_installed_template_id(&self.rules, template);
        let is_added = existing_id.is_some();
        let install_template = template.clone();

        bt.card_row(idx == 0)
            .items_start()
            .justify_between()
            .gap(px(14.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_style(TextStyle::Body)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child(template.name.clone()),
                            )
                            .child(bt.badge(template.schedule.label()))
                            .when(is_added, |el| el.child(bt.badge_active("Added"))),
                    )
                    .when(!template.description.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .child(template.description.clone()),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface)
                            .border_1()
                            .border_color(bt.border_faint)
                            .font_family(ui_font_mono(bt))
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(template.prompt.clone()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(6.0))
                    .when(!is_added, |el| {
                        el.child(
                            bt.button("Add Rule", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id(SharedString::from(format!(
                                    "auto-tpl-install-{pane_key}-{idx}"
                                )))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.install_template(install_template.clone(), window, cx);
                                })),
                        )
                    })
                    .when_some(existing_id, |el, rule_id| {
                        el.child(
                            bt.button("Open Rule", ButtonStyle::Ghost, None)
                                .control_size(ControlSize::Small)
                                .id(SharedString::from(format!("auto-tpl-open-{pane_key}-{idx}")))
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_rule(rule_id, window, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_templates_panel(
        &self,
        is_narrow: bool,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let templates = default_automation_templates();
        let added_count = templates
            .iter()
            .filter(|tpl| template_already_installed(&self.rules, tpl))
            .count();

        let templates_scroll_inner = div()
            .id(("auto-templates-scroll", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(18.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(860.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .when(is_narrow, |el| {
                                        el.child(
                                            bt.ghost(("auto-tpl-back", pane_key))
                                                .size(px(26.0))
                                                .justify_center()
                                                .tooltip(|window, cx| {
                                                    Tooltip::text("Back to rules", window, cx)
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.right_mode = RightPanelMode::Detail;
                                                    cx.notify();
                                                }))
                                                .child(
                                                    bicons::icon(glyph::ChevronLeft)
                                                        .size(px(14.0))
                                                        .text_color(bt.text_muted),
                                                ),
                                        )
                                    })
                                    .child(
                                        bicons::icon(glyph::Sparkles)
                                            .size(px(15.0))
                                            .text_color(bt.accent),
                                    )
                                    .child(
                                        div()
                                            .text_style(TextStyle::Headline)
                                            .text_color(bt.text)
                                            .child("Template Gallery"),
                                    )
                                    .child(bt.badge(format!(
                                        "{added_count}/{} added",
                                        templates.len()
                                    ))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bt.button("New Custom Rule", ButtonStyle::Secondary, None)
                                            .control_size(ControlSize::Small)
                                            .id(("auto-tpl-custom", pane_key))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_new_rule_editor(window, cx);
                                            })),
                                    )
                                    .child(
                                        bt.button("Done", ButtonStyle::Ghost, None)
                                            .control_size(ControlSize::Small)
                                            .id(("auto-tpl-done", pane_key))
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.right_mode = RightPanelMode::Detail;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_style(TextStyle::Callout)
                            .text_color(bt.text_muted)
                            .child(
                                "Curated starter workflows for this repository. Already-added templates are marked to prevent accidental duplicates.",
                            ),
                    )
                    .child(bt.group_box().w_full().children(
                        templates.iter().enumerate().map(|(idx, tpl)| {
                            self.render_template_row(tpl, idx, bt, cx)
                        }),
                    )),
            );

        scroll::Viewport::new(
            SharedString::from(format!("auto-templates-vp-{pane_key}")),
            templates_scroll_inner,
            Axis::Vertical,
        )
        .fill()
        .track_scroll(&self.templates_scroll_handle)
        .into_any_element()
    }
}

impl Render for AutomationsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let now_ms = now_unix_ms();
        let measured_width = self.pane_width_px.get();
        let effective_width = if measured_width > 1.0 {
            measured_width
        } else {
            f32::from(window.viewport_size().width)
        };
        let is_narrow = effective_width < NARROW_LAYOUT_BREAKPOINT;

        let active_count = self.rules.iter().filter(|r| r.enabled).count();
        let total_count = self.rules.len();
        let in_templates = matches!(self.right_mode, RightPanelMode::Templates);

        // Single calm 38px Bezel header with ONE prominent primary CTA ("New Rule")
        let header = div()
            .w_full()
            .h(px(38.0))
            .flex_none()
            .overflow_hidden()
            .px(px(12.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        bicons::icon(glyph::Zap)
                            .size(px(14.5))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_style(TextStyle::Body)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child("Automations"),
                    )
                    .child(if active_count > 0 {
                        bt.badge_active(format!("{active_count}/{total_count} active"))
                    } else {
                        bt.badge(format!("0/{total_count} active"))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bt.ghost(("auto-settings", pane_key))
                            .size(px(26.0))
                            .justify_center()
                            .tooltip(|window, cx| Tooltip::text("Automation settings", window, cx))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(AutomationsViewEvent::OpenSettings);
                            }))
                            .child(bicons::icon(glyph::Settings).size(px(14.0)).text_color(bt.text_muted)),
                    )
                    .child(
                        bt.button(
                            if in_templates {
                                "Close Templates"
                            } else {
                                "Templates"
                            },
                            ButtonStyle::Secondary,
                            None,
                        )
                        .control_size(ControlSize::Small)
                        .id(("auto-templates-toggle", pane_key))
                        .when(in_templates, |b| b.bg(bt.element_active))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_templates(window, cx);
                        })),
                    )
                    .child(
                        bt.button("New Rule", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("auto-new-rule", pane_key))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_rule_editor(window, cx);
                            })),
                    ),
            );

        let show_list_pane = !is_narrow || matches!(self.right_mode, RightPanelMode::Detail);
        let list_pane = if show_list_pane {
            Some(self.render_rule_list_pane(is_narrow, now_ms, &bt, window, cx))
        } else {
            None
        };
        let right_content = match self.right_mode {
            RightPanelMode::Detail => self.render_detail_panel(now_ms, &bt, window, cx),
            RightPanelMode::Editor(draft) => {
                self.render_editor_panel(draft, is_narrow, &bt, window, cx)
            }
            RightPanelMode::Templates => self.render_templates_panel(is_narrow, &bt, cx),
        };

        // Row context menu renders on the root so it floats cleanly above all panes
        let row_context_menu = match self.context_menu.key() {
            Some(AutomationsMenuKey::Row(_)) => self.context_menu.render(
                format!("auto-row-ctx-{pane_key}"),
                |v| &mut v.context_menu,
                window,
                cx,
            ),
            _ => None,
        };

        let workspace_body = div()
            .id(("auto-split-container", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .when(!is_narrow, |el| el.flex_row())
            .when(is_narrow, |el| el.flex_col())
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<AutomationsSplitDrag>, _, cx| {
                    if event.drag(cx).0 != pane_key {
                        return;
                    }
                    let zoom = crate::theme::app_zoom().max(0.1);
                    let rel_x = (f32::from(event.event.position.x)
                        - f32::from(event.bounds.origin.x))
                        / zoom;
                    let max_w = ((f32::from(event.bounds.size.width) / zoom) * 0.55)
                        .clamp(MIN_LIST_WIDTH_PX, MAX_LIST_WIDTH_PX);
                    this.list_width = rel_x.clamp(MIN_LIST_WIDTH_PX, max_w);
                    this.dragging_split = true;
                    cx.notify();
                },
            ))
            .when_some(list_pane, |el, pane| el.child(pane))
            .when(!is_narrow && show_list_pane, |el| {
                el.child(
                    bt.split_handle(
                        Axis::Horizontal,
                        SplitStyle::Line {
                            dragging: self.dragging_split,
                        },
                    )
                    .id(("auto-split-handle", pane_key))
                    .on_drag(AutomationsSplitDrag(pane_key), |_, _, _, cx| {
                        cx.new(|_| Empty)
                    }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(right_content),
            );

        let width_cell = Rc::clone(&self.pane_width_px);
        let weak_self = cx.entity().downgrade();
        let current_narrow = is_narrow;
        let width_observer = canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                let width = f32::from(bounds.size.width);
                if width > 1.0 {
                    width_cell.set(width);
                    let next_narrow = width < NARROW_LAYOUT_BREAKPOINT;
                    if next_narrow != current_narrow {
                        let weak = weak_self.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
            },
        )
        .w_full()
        .h(px(0.0));

        div()
            .id(("automations-view", pane_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(ui_font_sans(&bt))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    let input_focused = this
                        .search_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                        || this
                            .editor_name_input
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window)
                        || this
                            .editor_desc_input
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window)
                        || this
                            .editor_prompt_input
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window);
                    if !input_focused {
                        window.focus(&this.focus_handle, cx);
                    }
                    cx.emit(AutomationsViewEvent::Focused(pane_id));
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging_split {
                        this.dragging_split = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging_split {
                        this.dragging_split = false;
                        cx.notify();
                    }
                }),
            )
            .child(width_observer)
            .child(header)
            .when_some(self.notice.clone(), |el, notice| {
                el.child(self.render_notice_strip(&notice, pane_key, &bt, cx))
            })
            .child(workspace_body)
            .children(row_context_menu)
    }
}

fn seed_initial_schedule_timestamp(
    last_run_ms: Option<u64>,
    enabled: bool,
    schedule: AutomationSchedule,
    now_ms: u64,
) -> Option<u64> {
    if last_run_ms.is_none() && enabled && schedule.interval_ms().is_some() {
        Some(now_ms)
    } else {
        last_run_ms
    }
}

fn matches_rule_search(rule: &AutomationRule, query: &str) -> bool {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    rule.name.to_ascii_lowercase().contains(&needle)
        || rule.description.to_ascii_lowercase().contains(&needle)
        || rule.prompt.to_ascii_lowercase().contains(&needle)
        || rule.schedule.label().to_ascii_lowercase().contains(&needle)
        || rule
            .backend
            .display_name()
            .to_ascii_lowercase()
            .contains(&needle)
}

fn filter_automation_rules<'a>(
    rules: &'a [AutomationRule],
    filter: RuleFilter,
    query: &str,
) -> Vec<&'a AutomationRule> {
    rules
        .iter()
        .filter(|rule| filter.matches(rule))
        .filter(|rule| matches_rule_search(rule, query))
        .collect()
}

fn duplicate_automation_rule(
    source: &AutomationRule,
    existing: &[AutomationRule],
) -> AutomationRule {
    let base = source.name.trim();
    let base_name = if base.is_empty() { "Automation Rule" } else { base };
    let mut candidate = format!("{base_name} (Copy)");
    let mut suffix = 2usize;
    while existing
        .iter()
        .any(|rule| rule.name.trim().eq_ignore_ascii_case(&candidate))
    {
        candidate = format!("{base_name} (Copy {suffix})");
        suffix += 1;
    }

    AutomationRule {
        id: PaneId::new().0,
        name: candidate,
        description: source.description.clone(),
        schedule: source.schedule,
        prompt: source.prompt.clone(),
        backend: source.backend,
        enabled: false,
        last_run_ms: None,
        runs: Vec::new(),
    }
}

// Failed attempts also advance the schedule so the next tick doesn't retry endlessly.
fn record_launch(rule: &mut AutomationRule, scheduled: bool, launched: bool, now_ms: u64) {
    let trigger = if scheduled { "Scheduled" } else { "Manual" };
    let (status, summary) = if launched {
        ("dispatched", format!("{trigger} run dispatched via {}", rule.backend.display_name()))
    } else {
        ("failed", format!("{trigger} launch failed: could not open agent pane"))
    };
    rule.record_run(now_ms, status, summary, MAX_RECORDED_RUNS);
}

fn infer_run_backend_label(run: &AutomationRun, fallback: AgentBackend) -> &'static str {
    let lower = run.summary.to_ascii_lowercase();
    for &backend in AgentBackend::ALL {
        let name = backend.display_name().to_ascii_lowercase();
        if lower.contains(&format!("via {name}")) || lower.contains(&format!("with {name}")) {
            return backend.display_name();
        }
    }
    fallback.display_name()
}

fn countdown_color(rule: &AutomationRule, label: &str, bt: &BezelTheme) -> Hsla {
    if !rule.enabled || rule.schedule.interval_ms().is_none() {
        bt.text_muted
    } else if label == "Due now" {
        bt.warning
    } else {
        bt.accent
    }
}

fn run_status_color(status: &str, bt: &BezelTheme) -> Hsla {
    match status.to_ascii_lowercase().as_str() {
        "dispatched" | "scheduled" | "completed" | "succeeded" | "ok" => bt.success,
        "running" | "queued" => bt.accent,
        "failed" | "error" => bt.danger,
        _ => bt.text_faint,
    }
}

fn format_relative_age(started_ms: u64) -> String {
    let elapsed_secs = now_unix_ms().saturating_sub(started_ms) / 1000;
    if elapsed_secs < 60 {
        "just now".to_string()
    } else if elapsed_secs < 3600 {
        format!("{}m ago", elapsed_secs / 60)
    } else if elapsed_secs < 86_400 {
        format!("{}h ago", elapsed_secs / 3600)
    } else {
        format!("{}d ago", elapsed_secs / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rule(
        name: &str,
        desc: &str,
        schedule: AutomationSchedule,
        backend: AgentBackend,
        enabled: bool,
    ) -> AutomationRule {
        AutomationRule {
            id: PaneId::new().0,
            name: name.to_string(),
            description: desc.to_string(),
            schedule,
            prompt: "Run checks and summarize findings.".to_string(),
            backend,
            enabled,
            last_run_ms: Some(1_700_000_000_000),
            runs: vec![AutomationRun {
                id: PaneId::new().0,
                started_ms: 1_700_000_000_000,
                status: "dispatched".to_string(),
                summary: format!("Manual run dispatched via {}", backend.display_name()),
            }],
        }
    }

    #[test]
    fn launch_history_distinguishes_failed_attempts_from_dispatch() {
        let mut rule = mk_rule("Checks", "", AutomationSchedule::Daily, AgentBackend::Emu, true);
        rule.runs.clear();
        record_launch(&mut rule, true, false, 1000);
        assert_eq!(rule.runs.len(), 1);
        assert_eq!(rule.runs[0].status, "failed");
        assert!(!rule.is_due(16_000));
        record_launch(&mut rule, false, true, 2000);
        assert_eq!(rule.runs.len(), 2);
        assert_eq!(rule.runs[1].status, "dispatched");
        assert!(rule.runs[1].summary.contains("Manual"));
    }

    #[test]
    fn seeds_new_enabled_recurring_rule_to_avoid_immediate_fire() {
        let now = 1_700_000_000_000;
        assert_eq!(
            seed_initial_schedule_timestamp(None, true, AutomationSchedule::Hourly, now),
            Some(now)
        );
        assert_eq!(
            seed_initial_schedule_timestamp(None, true, AutomationSchedule::Daily, now),
            Some(now)
        );
    }

    #[test]
    fn leaves_manual_paused_or_previously_run_timestamps_untouched() {
        let now = 1_700_000_000_000;
        let prev = 1_699_000_000_000;
        assert_eq!(
            seed_initial_schedule_timestamp(None, true, AutomationSchedule::Manual, now),
            None
        );
        assert_eq!(
            seed_initial_schedule_timestamp(None, false, AutomationSchedule::Hourly, now),
            None
        );
        assert_eq!(
            seed_initial_schedule_timestamp(Some(prev), true, AutomationSchedule::Hourly, now),
            Some(prev)
        );
    }

    #[test]
    fn rule_filter_and_search_match_paused_scheduled_and_metadata() {
        let rules = vec![
            mk_rule(
                "Daily PR Triage",
                "Inspect open PRs",
                AutomationSchedule::Daily,
                AgentBackend::Emu,
                true,
            ),
            mk_rule(
                "Release Notes",
                "Draft changelog",
                AutomationSchedule::Manual,
                AgentBackend::Emu,
                false,
            ),
            mk_rule(
                "Weekly Audit",
                "Security scan",
                AutomationSchedule::Weekly,
                AgentBackend::Emu,
                false,
            ),
        ];

        assert_eq!(filter_automation_rules(&rules, RuleFilter::All, "").len(), 3);
        assert_eq!(
            filter_automation_rules(&rules, RuleFilter::Active, "").len(),
            1
        );
        assert_eq!(
            filter_automation_rules(&rules, RuleFilter::Scheduled, "").len(),
            2
        );
        assert_eq!(
            filter_automation_rules(&rules, RuleFilter::Paused, "").len(),
            2
        );

        let by_backend = filter_automation_rules(&rules, RuleFilter::All, "emu");
        assert_eq!(by_backend.len(), 3);

        let by_prompt = filter_automation_rules(&rules, RuleFilter::All, "changelog");
        assert_eq!(by_prompt.len(), 1);
        assert_eq!(by_prompt[0].name, "Release Notes");

        let by_schedule = filter_automation_rules(&rules, RuleFilter::Paused, "weekly");
        assert_eq!(by_schedule.len(), 1);
        assert_eq!(by_schedule[0].name, "Weekly Audit");
    }

    #[test]
    fn duplicate_rule_generates_unique_copy_name_and_resets_runtime_state() {
        let original = mk_rule(
            "Daily PR Triage",
            "Inspect PRs",
            AutomationSchedule::Daily,
            AgentBackend::Emu,
            true,
        );
        let mut existing = vec![original.clone()];

        let copy1 = duplicate_automation_rule(&original, &existing);
        assert_ne!(copy1.id, original.id);
        assert_eq!(copy1.name, "Daily PR Triage (Copy)");
        assert!(!copy1.enabled);
        assert!(copy1.last_run_ms.is_none());
        assert!(copy1.runs.is_empty());
        assert_eq!(copy1.prompt, original.prompt);
        assert_eq!(copy1.schedule, original.schedule);
        assert_eq!(copy1.backend, original.backend);

        existing.push(copy1);
        let copy2 = duplicate_automation_rule(&original, &existing);
        assert_eq!(copy2.name, "Daily PR Triage (Copy 2)");
    }

    #[test]
    fn infer_run_backend_detects_logged_backend_or_falls_back() {
        let run = AutomationRun {
            id: PaneId::new().0,
            started_ms: 1_700_000_000_000,
            status: "scheduled".to_string(),
            summary: format!(
                "Scheduled daily run dispatched via {}",
                AgentBackend::Emu.display_name()
            ),
        };
        assert_eq!(
            infer_run_backend_label(&run, AgentBackend::Emu),
            AgentBackend::Emu.display_name()
        );

        let generic = AutomationRun {
            id: PaneId::new().0,
            started_ms: 1_700_000_000_000,
            status: "ok".to_string(),
            summary: "Completed run".to_string(),
        };
        assert_eq!(
            infer_run_backend_label(&generic, AgentBackend::Emu),
            AgentBackend::Emu.display_name()
        );
    }
}

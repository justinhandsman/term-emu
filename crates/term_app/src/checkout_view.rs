use crate::components::{TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_sans};
use crate::worktree_view::WorktreeViewEvent;
use bezel::icons::glyph;
use bezel::theme::{ControlSize, Sizing as _, TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::widgets::{ButtonStyle, Buttons as _, Status as _};
use bezel::ui::{scroll, tooltip::Tooltip};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};
use std::path::{Path, PathBuf};
use term_core::PaneId;
use term_core::checkout::{Checkout, create_checkout, list_checkouts, remove_checkout};

const TOOLBAR_HEIGHT: f32 = 36.0;
// The list's status area and source row precede the checkout rows.
const FIRST_CHECKOUT_SCROLL_ITEM: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activity {
    Refresh,
    Create,
    Remove,
}

impl Activity {
    fn status(self) -> &'static str {
        match self {
            Self::Refresh => "Refreshing checkouts…",
            Self::Create => "Creating checkout…",
            Self::Remove => "Removing checkout…",
        }
    }
}

enum Operation {
    Refresh,
    Create(String),
    Remove(Checkout),
}

enum Outcome {
    Refreshed(Vec<Checkout>),
    Created(Checkout),
    Removed(PathBuf),
}

impl Operation {
    fn activity(&self) -> Activity {
        match self {
            Self::Refresh => Activity::Refresh,
            Self::Create(_) => Activity::Create,
            Self::Remove(_) => Activity::Remove,
        }
    }

    fn run(self, source: &Path) -> Result<Outcome, String> {
        match self {
            Self::Refresh => list_checkouts(source)
                .map(Outcome::Refreshed)
                .map_err(|err| format!("Could not list checkouts: {err:#}")),
            Self::Create(name) => create_checkout(source, &name)
                .map(Outcome::Created)
                .map_err(|err| format!("Could not create checkout “{name}”: {err:#}")),
            Self::Remove(checkout) => {
                remove_checkout(&checkout).map_err(|err| {
                    format!("Could not remove checkout “{}”: {err:#}", checkout.name)
                })?;
                Ok(Outcome::Removed(checkout.path))
            }
        }
    }
}

pub struct CheckoutView {
    pane_id: PaneId,
    source: PathBuf,
    body_max_height: f32,
    checkouts: Vec<Checkout>,
    selected: Option<PathBuf>,
    confirm_remove: Option<Checkout>,
    name_input: Entity<TextInput>,
    confirm_input: Entity<TextInput>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    pending: Option<(Activity, Task<()>)>,
    refresh_queued: bool,
    load_error: Option<String>,
    action_error: Option<String>,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<WorktreeViewEvent> for CheckoutView {}

impl Focusable for CheckoutView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CheckoutView {
    pub fn new(
        pane_id: PaneId,
        source: PathBuf,
        body_max_height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let name_input = cx.new(|cx| TextInput::new("Checkout name", cx));
        let confirm_input = cx.new(|cx| TextInput::new("Type the checkout name", cx));
        let theme_sub = cx.observe_global::<AppThemeState>(|_, cx| cx.notify());
        let focus_sub = cx.on_focus_in(&focus, window, |this, _, cx| {
            cx.emit(WorktreeViewEvent::Focused(this.pane_id));
        });
        let name_sub = cx.subscribe_in(
            &name_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Submit => this.create(cx),
                TextInputEvent::Cancel => {
                    window.focus(&this.focus, cx);
                }
                TextInputEvent::Changed => cx.notify(),
                _ => {}
            },
        );
        let confirm_sub =
            cx.subscribe_in(
                &confirm_input,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.remove(window, cx),
                    TextInputEvent::Cancel => this.cancel_removal(window, cx),
                    TextInputEvent::Changed => cx.notify(),
                    _ => {}
                },
            );
        Self {
            pane_id,
            source,
            body_max_height,
            checkouts: Vec::new(),
            selected: None,
            confirm_remove: None,
            name_input,
            confirm_input,
            focus,
            scroll: ScrollHandle::new(),
            pending: None,
            refresh_queued: false,
            load_error: None,
            action_error: None,
            _subscriptions: [theme_sub, focus_sub, name_sub, confirm_sub],
        }
    }

    pub(super) fn set_body_max_height(&mut self, height: f32, cx: &mut Context<Self>) {
        self.body_max_height = height;
        cx.notify();
    }

    pub fn activate(&mut self, cx: &mut Context<Self>) {
        self.confirm_remove = None;
        self.inspect(cx);
        self.refresh(cx);
        cx.notify();
    }

    fn inspect(&self, cx: &mut Context<Self>) {
        cx.emit(WorktreeViewEvent::Inspect(
            self.selected.as_ref().unwrap_or(&self.source).clone(),
        ));
    }

    fn select(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.selected != path {
            self.selected = path;
            self.inspect(cx);
            cx.notify();
        }
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        self.checkouts.iter().position(|row| row.path == selected)
    }

    fn selected_checkout(&self) -> Option<&Checkout> {
        self.selected_index().map(|index| &self.checkouts[index])
    }

    fn open_selected(&self, cx: &mut Context<Self>) {
        if self.activity() != Some(Activity::Remove)
            && let Some(checkout) = self.selected_checkout()
        {
            cx.emit(WorktreeViewEvent::OpenSpace {
                path: checkout.path.clone(),
                name: checkout.name.clone(),
            });
        }
    }

    fn activity(&self) -> Option<Activity> {
        self.pending.as_ref().map(|(activity, _)| *activity)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.activity() {
            None => self.run(Operation::Refresh, cx),
            Some(Activity::Create | Activity::Remove) => self.refresh_queued = true,
            Some(Activity::Refresh) => {}
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().trim();
        if self.pending.is_none() && !name.is_empty() {
            let name = name.to_owned();
            self.action_error = None;
            self.run(Operation::Create(name), cx);
        }
    }

    fn begin_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(checkout) = self.selected_checkout().cloned() else {
            return;
        };
        self.confirm_remove = Some(checkout);
        self.confirm_input.update(cx, |input, cx| {
            input.clear(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn cancel_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_remove = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn can_remove(&self, checkout: &Checkout, cx: &App) -> bool {
        self.pending.is_none() && self.confirm_input.read(cx).value() == checkout.name
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .confirm_remove
            .as_ref()
            .is_some_and(|checkout| self.can_remove(checkout, cx))
        {
            return;
        }
        let checkout = self.confirm_remove.take().unwrap();
        window.focus(&self.focus, cx);
        self.action_error = None;
        self.run(Operation::Remove(checkout), cx);
    }

    fn run(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let activity = operation.activity();
        let source = self.source.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { operation.run(&source) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.pending = None;
                match result {
                    Ok(Outcome::Refreshed(mut rows)) => {
                        rows.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                        view.checkouts = rows;
                        view.load_error = None;
                        if view.selected_index().is_none() {
                            view.select(None, cx);
                        }
                    }
                    Ok(Outcome::Created(checkout)) => {
                        if view.name_input.read(cx).value().trim() == checkout.name {
                            view.name_input.update(cx, |input, cx| input.clear(cx));
                        }
                        let path = checkout.path.clone();
                        let index = match view
                            .checkouts
                            .binary_search_by(|row| row.name.cmp(&checkout.name))
                        {
                            Ok(index) => {
                                view.checkouts[index] = checkout;
                                index
                            }
                            Err(index) => {
                                view.checkouts.insert(index, checkout);
                                index
                            }
                        };
                        // A recreated checkout can have the same path but a new baseline.
                        view.selected = Some(path);
                        view.inspect(cx);
                        view.scroll
                            .scroll_to_item(index + FIRST_CHECKOUT_SCROLL_ITEM);
                    }
                    Ok(Outcome::Removed(path)) => {
                        view.checkouts.retain(|row| row.path != path);
                        if view.selected.as_ref() == Some(&path) {
                            view.select(None, cx);
                        }
                    }
                    Err(error) => {
                        if activity == Activity::Refresh {
                            view.load_error = Some(error);
                        } else {
                            view.action_error = Some(error);
                        }
                        view.scroll.scroll_to_item(0);
                    }
                }
                if std::mem::take(&mut view.refresh_queued) {
                    view.refresh(cx);
                }
                cx.notify();
            });
        });
        self.pending = Some((activity, task));
        cx.notify();
    }

    fn handle_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &event.keystroke.modifiers;
        if !self.focus.is_focused(window)
            || modifiers.platform
            || modifiers.control
            || modifiers.alt
            || modifiers.shift
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        if self.confirm_remove.is_some() {
            if key == "escape" {
                self.cancel_removal(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let current = self.selected_index().map_or(0, |index| index + 1);
        let target = match key {
            "up" => current.saturating_sub(1),
            "down" => (current + 1).min(self.checkouts.len()),
            "enter" => {
                self.open_selected(cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        let path = target
            .checked_sub(1)
            .map(|index| self.checkouts[index].path.clone());
        self.select(path, cx);
        self.scroll
            .scroll_to_item(target + FIRST_CHECKOUT_SCROLL_ITEM - 1);
        cx.stop_propagation();
    }

    fn render_actions(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.pending.is_some();
        let removing = self.activity() == Some(Activity::Remove);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                bt.button("Review", ButtonStyle::Secondary, None)
                    .id("checkout-review")
                    .control_size(ControlSize::Small)
                    .when(removing, |button| button.opacity(0.45).cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.activity() != Some(Activity::Remove)
                            && let Some(checkout) = this.selected_checkout()
                        {
                            cx.emit(WorktreeViewEvent::ReviewCheckout(checkout.clone()));
                        }
                    })),
            )
            .child(
                bt.icon_button(glyph::Terminal, ButtonStyle::Ghost, None)
                    .id("checkout-terminal")
                    .control_size(ControlSize::Small)
                    .when(removing, |button| button.opacity(0.45).cursor_default())
                    .tooltip(|window, cx| Tooltip::text("Open checkout in terminal", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.open_selected(cx))),
            )
            .child(
                bt.icon_button(glyph::Bot, ButtonStyle::Ghost, None)
                    .id("checkout-agent")
                    .control_size(ControlSize::Small)
                    .when(removing, |button| button.opacity(0.45).cursor_default())
                    .tooltip(|window, cx| {
                        Tooltip::text("Launch coding agent in checkout", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.activity() != Some(Activity::Remove)
                            && let Some(checkout) = this.selected_checkout()
                        {
                            cx.emit(WorktreeViewEvent::LaunchAgentInDir(checkout.path.clone()));
                        }
                    })),
            )
            .child(
                bt.icon_button(glyph::Trash, ButtonStyle::Ghost, None)
                    .id("checkout-remove")
                    .control_size(ControlSize::Small)
                    .when(busy, |button| button.opacity(0.45).cursor_default())
                    .tooltip(|window, cx| Tooltip::text("Remove checkout…", window, cx))
                    .on_click(cx.listener(|this, _, window, cx| this.begin_removal(window, cx))),
            )
    }

    fn render_row(
        &self,
        index: usize,
        checkout: Option<&Checkout>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let path = checkout.map(|row| row.path.clone());
        let selected = self.selected == path;
        let show_actions = selected && checkout.is_some();
        let label: SharedString =
            checkout.map_or_else(|| "Source repository".into(), |row| row.name.clone().into());
        let tooltip = label.clone();
        let hover = bt.element_hover;
        div()
            .id(("checkout-row", index))
            .flex_none()
            .w_full()
            .min_w_0()
            .min_h(px(28.0))
            .rounded(px(BezelTheme::control_radius()))
            .flex()
            .flex_wrap()
            .items_center()
            .pr(px(2.0))
            .gap(px(3.0))
            .when(selected, |row| row.bg(bt.selection.opacity(0.35)))
            .when(!selected, |row| row.hover(move |style| style.bg(hover)))
            .child(
                div()
                    .id("checkout-select")
                    .flex_1()
                    .min_w_0()
                    .when(show_actions, |row| row.min_w(px(90.0)))
                    .h(px(28.0))
                    .pl(px(6.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::text(tooltip.clone(), window, cx))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.select(path.clone(), cx);
                        if matches!(event, ClickEvent::Mouse(mouse)
                            if mouse.down.click_count == 2 || mouse.up.click_count == 2)
                        {
                            this.open_selected(cx);
                        }
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_style(TextStyle::Caption)
                            .child(label),
                    ),
            )
            .when(show_actions, |row| row.child(self.render_actions(bt, cx)))
    }

    fn render_list(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let busy = self.pending.is_some();
        let can_create = !busy && !self.name_input.read(cx).value().trim().is_empty();
        let toolbar = div()
            .min_h(px(TOOLBAR_HEIGHT))
            .flex_wrap()
            .w_full()
            .min_w_0()
            .flex_none()
            .px(px(7.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(input_field(bt, &self.name_input).flex_basis(px(120.0)))
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        bt.button("Create", ButtonStyle::Prominent, None)
                            .id("checkout-create")
                            .control_size(ControlSize::Small)
                            .when(!can_create, |button| button.opacity(0.45).cursor_default())
                            .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    )
                    .child(
                        bt.icon_button(glyph::RefreshCw, ButtonStyle::Ghost, None)
                            .id("checkout-refresh")
                            .control_size(ControlSize::Small)
                            .when(busy, |button| button.opacity(0.45).cursor_default())
                            .tooltip(|window, cx| Tooltip::text("Refresh checkouts", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.pending.is_none() {
                                    this.refresh(cx);
                                }
                            })),
                    ),
            );
        let status = div()
            .flex_none()
            .when_some(self.activity(), |el, activity| {
                el.child(
                    div()
                        .px(px(6.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child(activity.status()),
                )
            })
            .when_some(self.action_error.clone(), |el, error| {
                el.child(bt.error_strip(error))
            })
            .when_some(self.load_error.clone(), |el, error| {
                el.child(bt.error_strip(error))
            });
        let rows = div()
            .id("checkout-scroll-content")
            .w_full()
            .min_w_0()
            .max_h(px(self.body_max_height - TOOLBAR_HEIGHT))
            .px(px(7.0))
            .pb(px(4.0))
            .flex()
            .flex_col()
            .child(status)
            .child(self.render_row(0, None, bt, cx))
            .children(
                self.checkouts
                    .iter()
                    .enumerate()
                    .map(|(index, row)| self.render_row(index + 1, Some(row), bt, cx)),
            )
            .when(
                self.checkouts.is_empty() && !busy && self.load_error.is_none(),
                |el| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(4.0))
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_muted)
                            .child("No local checkouts yet"),
                    )
                },
            );
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(
                scroll::Viewport::new(format!("checkout-list-{pane_key}"), rows, Axis::Vertical)
                    .track_scroll(&self.scroll),
            )
    }

    fn render_confirmation(
        &self,
        checkout: &Checkout,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let can_remove = self.can_remove(checkout, cx);
        let prompt = format!(
            "Permanently remove “{}”? All files and commits in this checkout will be lost.",
            checkout.name,
        );
        let confirmation = div()
            .id("checkout-confirm-content")
            .w_full()
            .min_w_0()
            .max_h(px(self.body_max_height))
            .p(px(7.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(bt.error_strip(prompt).mt(px(0.0)).flex_none())
            .child(input_field(bt, &self.confirm_input).flex_none())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        bt.button("Cancel", ButtonStyle::Ghost, None)
                            .id("checkout-remove-cancel")
                            .control_size(ControlSize::Small)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_removal(window, cx);
                            })),
                    )
                    .child(
                        bt.button("Remove", ButtonStyle::Destructive, None)
                            .id("checkout-remove-confirm")
                            .control_size(ControlSize::Small)
                            .when(!can_remove, |button| button.opacity(0.45).cursor_default())
                            .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))),
                    ),
            );
        scroll::Viewport::new(
            format!("checkout-confirm-{pane_key}"),
            confirmation,
            Axis::Vertical,
        )
    }
}

impl Render for CheckoutView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let body: AnyElement = if let Some(checkout) = &self.confirm_remove {
            self.render_confirmation(checkout, &bt, cx)
                .into_any_element()
        } else {
            self.render_list(&bt, cx).into_any_element()
        };
        div()
            .id(("checkout-view", pane_key))
            .w_full()
            .min_w_0()
            .flex_none()
            .font_family(ui_font_sans(&bt))
            .text_color(bt.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key))
            .child(body)
    }
}

fn input_field(bt: &BezelTheme, input: &Entity<TextInput>) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(BezelTheme::control_radius()))
        .bg(bt.input_bg)
        .border_1()
        .border_color(bt.border)
        .child(input.clone())
}

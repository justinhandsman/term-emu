use crate::components::badge::Tone;
use crate::components::button::IconButton;
use crate::components::icon::{IconName, icon};
use crate::theme::{bezel_theme, ui_font_sans};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::popover::tracked_upper;
use bezel::ui::widgets::Status as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, Window, div, };
use crate::theme::px;

type DismissHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Tracked uppercase muted Bezel section heading with optional trailing accessory slot.
#[derive(IntoElement)]
pub struct SectionHeader {
    title: SharedString,
    trailing: Option<AnyElement>,
}

impl SectionHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            trailing: None,
        }
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }
}

impl RenderOnce for SectionHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);

        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .font_family(ui_font_sans(&bt))
            .child(
                div()
                    .text_style(TextStyle::Caption2)
                    .text_color(bt.text_muted.opacity(0.75))
                    .child(tracked_upper(&self.title)),
            )
            .when_some(self.trailing, |el, trailing| el.child(trailing))
    }
}

/// Restrained Bezel inline notice / alert strip (subtle 0.06 tint + 0.20 border + crisp icon).
#[derive(IntoElement)]
pub struct Banner {
    message: SharedString,
    tone: Tone,
    leading_icon: Option<IconName>,
    on_dismiss: Option<(ElementId, DismissHandler)>,
}

impl Banner {
    pub fn new(message: impl Into<SharedString>, tone: Tone) -> Self {
        Self {
            message: message.into(),
            tone,
            leading_icon: None,
            on_dismiss: None,
        }
    }

    pub fn icon(mut self, icon_name: IconName) -> Self {
        self.leading_icon = Some(icon_name);
        self
    }

    pub fn on_dismiss(
        mut self,
        id: impl Into<ElementId>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some((id.into(), Box::new(handler)));
        self
    }
}

impl RenderOnce for Banner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);

        // Delegate default Danger & Warning banners directly to Bezel's native Status strips.
        if self.leading_icon.is_none() && matches!(self.tone, Tone::Danger | Tone::Warning) {
            let fg = match self.tone {
                Tone::Danger => bt.danger_muted.opacity(0.9),
                _ => bt.warning_muted.opacity(0.9),
            };
            let strip = match self.tone {
                Tone::Danger => bt.error_strip(self.message),
                _ => bt.warning_strip(self.message),
            };
            return strip
                .mt(px(0.0))
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(BezelTheme::panel_radius()))
                .font_family(font_sans)
                .when_some(self.on_dismiss, |el, (id, handler)| {
                    el.child(
                        div().ml_auto().flex_shrink_0().child(
                            IconButton::new(id, IconName::Close)
                                .icon_size(px(12.0))
                                .button_size(px(20.0))
                                .tint(fg)
                                .tooltip("Dismiss")
                                .on_click(move |event, window, cx| handler(event, window, cx)),
                        ),
                    )
                });
        }

        let info_color =
            bezel::theme::oklch(if bt.appearance.is_dark() { 0.74 } else { 0.52 }, 0.145, 240.0);

        let (bg, border, fg) = match self.tone {
            Tone::Danger => (
                bt.danger.opacity(0.06),
                bt.danger.opacity(0.20),
                bt.danger_muted.opacity(0.9),
            ),
            Tone::Warning => (
                bt.warning.opacity(0.06),
                bt.warning.opacity(0.20),
                bt.warning_muted.opacity(0.9),
            ),
            Tone::Success => (
                bt.success.opacity(0.06),
                bt.success.opacity(0.20),
                bt.success_muted.opacity(0.9),
            ),
            Tone::Info => (
                info_color.opacity(0.06),
                info_color.opacity(0.20),
                info_color,
            ),
            Tone::Accent => (
                bt.accent.opacity(0.06),
                bt.accent.opacity(0.20),
                bt.text,
            ),
            Tone::Neutral => (bt.ink(0.04), bt.border, bt.text_muted),
        };

        div()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(BezelTheme::panel_radius()))
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .flex_row()
            .items_start()
            .gap(px(BezelTheme::SPACE))
            .font_family(font_sans)
            .when_some(self.leading_icon, |el, name| {
                el.child(div().mt(px(1.0)).flex_shrink_0().child(icon(name, px(14.0), fg)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_style(TextStyle::Callout)
                    .text_color(fg)
                    .child(self.message),
            )
            .when_some(self.on_dismiss, |el, (id, handler)| {
                el.child(
                    div().flex_shrink_0().child(
                        IconButton::new(id, IconName::Close)
                            .icon_size(px(12.0))
                            .button_size(px(20.0))
                            .tint(fg)
                            .tooltip("Dismiss")
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    ),
                )
            })
    }
}

/// Clean centered Bezel empty/welcome state (`TextStyle::Headline` + `TextStyle::Callout`).
#[derive(IntoElement)]
pub struct EmptyState {
    icon_name: IconName,
    accent_icon: bool,
    title: SharedString,
    description: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl EmptyState {
    pub fn new(icon_name: IconName, title: impl Into<SharedString>) -> Self {
        Self {
            icon_name,
            accent_icon: false,
            title: title.into(),
            description: None,
            children: Vec::new(),
        }
    }

    pub fn accent(mut self) -> Self {
        self.accent_icon = true;
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl ParentElement for EmptyState {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let is_chromatic = bt.accent.s > 0.01;
        let use_accent = self.accent_icon && is_chromatic;

        div()
            .size_full()
            .px(px(24.0))
            .py(px(36.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .font_family(ui_font_sans(&bt))
            .child(
                div()
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(if use_accent {
                        bt.accent.opacity(0.10)
                    } else {
                        bt.ink(0.04)
                    })
                    .border_1()
                    .border_color(if use_accent {
                        bt.accent.opacity(0.24)
                    } else {
                        bt.border
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        self.icon_name,
                        px(18.0),
                        if use_accent {
                            bt.accent
                        } else {
                            bt.text_muted
                        },
                    )),
            )
            .child(
                div()
                    .text_style(TextStyle::Headline)
                    .text_color(bt.text)
                    .child(self.title),
            )
            .when_some(self.description, |el, desc| {
                el.child(
                    div()
                        .max_w(px(360.0))
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text_muted)
                        .text_center()
                        .child(desc),
                )
            })
            .when(!self.children.is_empty(), |el| {
                el.child(
                    div()
                        .mt(px(4.0))
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .children(self.children),
                )
            })
    }
}

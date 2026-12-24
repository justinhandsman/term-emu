use crate::components::icon::{IconName, icon};
use crate::theme::{bezel_theme, ui_font_mono, ui_font_sans};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::widgets::Layout as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, };
use crate::theme::px;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Reusable collapsible/expandable Bezel disclosure card for reasoning traces, tool calls,
/// MCP schemas, collapsible log blocks, and expandable inspector panels.
#[derive(IntoElement)]
pub struct DisclosureCard {
    id: ElementId,
    leading_icon: IconName,
    icon_color: Option<Hsla>,
    title: SharedString,
    subtitle: Option<SharedString>,
    subtitle_mono: bool,
    collapsed: bool,
    trailing: Vec<AnyElement>,
    body_children: Vec<AnyElement>,
    on_toggle: Option<ClickHandler>,
}

impl DisclosureCard {
    pub fn new(
        id: impl Into<ElementId>,
        leading_icon: IconName,
        title: impl Into<SharedString>,
        collapsed: bool,
    ) -> Self {
        Self {
            id: id.into(),
            leading_icon,
            icon_color: None,
            title: title.into(),
            subtitle: None,
            subtitle_mono: false,
            collapsed,
            trailing: Vec::new(),
            body_children: Vec::new(),
            on_toggle: None,
        }
    }

    pub fn icon_color(mut self, color: Hsla) -> Self {
        self.icon_color = Some(color);
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn subtitle_mono(mut self) -> Self {
        self.subtitle_mono = true;
        self
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    pub fn on_toggle(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl ParentElement for DisclosureCard {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body_children.extend(elements);
    }
}

impl RenderOnce for DisclosureCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let icon_tint = self.icon_color.unwrap_or(bt.text_muted);
        let hover_bg = bt.element_hover;
        let card_bg = if bt.appearance.is_dark() {
            bt.ink(0.03)
        } else {
            bt.surface_card
        };

        let mut header = div()
            .id(self.id)
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(BezelTheme::SPACE))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .min_w_0()
                    .overflow_hidden()
                    .child(icon(self.leading_icon, px(13.5), icon_tint))
                    .child(
                        div()
                            .text_style(TextStyle::Callout)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .whitespace_nowrap()
                            .child(self.title),
                    )
                    .when_some(self.subtitle, |el, sub| {
                        el.child(
                            div()
                                .when(self.subtitle_mono, |s| s.font_family(ui_font_mono(&bt)))
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(sub),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .children(self.trailing)
                    .child(bt.disclosure(!self.collapsed)),
            );

        if let Some(handler) = self.on_toggle {
            header = header.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        div()
            .w_full()
            .rounded(px(BezelTheme::panel_radius()))
            .bg(card_bg)
            .border_1()
            .border_color(bt.border)
            .overflow_hidden()
            .font_family(ui_font_sans(&bt))
            .child(header)
            .when(!self.collapsed && !self.body_children.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .border_t_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .flex_col()
                        .gap(px(BezelTheme::SPACE))
                        .children(self.body_children),
                )
            })
    }
}

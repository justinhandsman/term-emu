use crate::theme::{bezel_theme, ui_font_sans};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, };
use crate::theme::px;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Reusable selectable Bezel list row for file rails, command palettes, sidebars, and pickers.
#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    label: SharedString,
    detail: Option<SharedString>,
    selected: bool,
    accent_selected: bool,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
    on_click: Option<ClickHandler>,
}

impl ListRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            selected: false,
            accent_selected: false,
            leading: None,
            trailing: None,
            on_click: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Uses subtle brand accent wash when selected if a chromatic accent is active.
    pub fn accent_selected(mut self) -> Self {
        self.accent_selected = true;
        self
    }

    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for ListRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let is_dark = bt.appearance.is_dark();
        let is_chromatic = bt.accent.s > 0.01;
        let hover_bg = bt.element_hover;
        let hover_text = bt.text;

        let use_accent = self.accent_selected && is_chromatic;
        let sel_bg = if use_accent {
            bt.accent.opacity(if is_dark { 0.16 } else { 0.11 })
        } else {
            bt.element_active
        };
        let sel_border = if use_accent {
            bt.accent.opacity(0.28)
        } else {
            gpui::transparent_black()
        };

        let mut row = div()
            .id(self.id)
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(BezelTheme::control_radius()))
            .border_1()
            .when(self.selected, |el| {
                el.bg(sel_bg)
                    .border_color(sel_border)
                    .when(!use_accent, |el| {
                        el.shadow(bezel::theme::card_selected_shadows())
                    })
            })
            .when(!self.selected, |el| {
                el.border_color(gpui::transparent_black())
                    .hover(move |s| s.bg(hover_bg).text_color(hover_text))
            })
            .flex()
            .items_center()
            .justify_between()
            .gap(px(BezelTheme::SPACE))
            .cursor_pointer()
            .font_family(ui_font_sans(&bt))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(self.leading, |el, leading| el.child(leading))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .line_height(px(16.0))
                                    .font_weight(if self.selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if self.selected {
                                        bt.text
                                    } else {
                                        bt.text.opacity(0.84)
                                    })
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(self.label),
                            )
                            .when_some(self.detail, |el, detail| {
                                el.child(
                                    div()
                                        .text_style(TextStyle::Callout)
                                        .text_color(bt.text_muted)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(detail),
                                )
                            }),
                    ),
            )
            .when_some(self.trailing, |el, trailing| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(trailing),
                )
            });

        if let Some(handler) = self.on_click {
            row = row.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        row
    }
}

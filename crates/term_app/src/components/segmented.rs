use crate::components::icon::{IconName, icon};
use crate::theme::{bezel_theme, ui_font_sans};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::widgets::status_dot;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, };
use crate::theme::px;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Single option inside a [`SegmentedControl`].
pub struct SegmentOption {
    id: ElementId,
    label: SharedString,
    active: bool,
    dimmed: bool,
    dot_color: Option<Hsla>,
    icon_name: Option<IconName>,
    on_click: Option<ClickHandler>,
}

impl SegmentOption {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            active,
            dimmed: false,
            dot_color: None,
            icon_name: None,
            on_click: None,
        }
    }

    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    pub fn dot(mut self, color: Hsla) -> Self {
        self.dot_color = Some(color);
        self
    }

    pub fn icon(mut self, icon_name: IconName) -> Self {
        self.icon_name = Some(icon_name);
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

/// Reusable horizontal Bezel control-group segmented selector (settings, mode switchers, view modes).
#[derive(IntoElement)]
pub struct SegmentedControl {
    options: Vec<SegmentOption>,
    accent_active: bool,
    framed: bool,
}

impl SegmentedControl {
    pub fn new() -> Self {
        Self {
            options: Vec::new(),
            accent_active: false,
            framed: true,
        }
    }

    /// Uses accent highlight for the active option when a chromatic brand accent is active.
    pub fn accent_active(mut self) -> Self {
        self.accent_active = true;
        self
    }

    /// Omits the outer track border/background (useful inside compact pane toolbars).
    pub fn borderless(mut self) -> Self {
        self.framed = false;
        self
    }

    pub fn option(mut self, option: SegmentOption) -> Self {
        self.options.push(option);
        self
    }

    pub fn options(mut self, options: impl IntoIterator<Item = SegmentOption>) -> Self {
        self.options.extend(options);
        self
    }
}

impl Default for SegmentedControl {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let is_dark = bt.appearance.is_dark();
        let accent_active = self.accent_active;
        let is_chromatic = bt.accent.s > 0.01;
        let font_sans = ui_font_sans(&bt);
        let item_radius = BezelTheme::button_radius();
        let group_pad = 2.0;

        let container = div()
            .when(self.framed, |el| {
                el.p(px(group_pad))
                    .rounded(px(item_radius + group_pad))
                    .bg(bt.ink(0.05))
                    .border_1()
                    .border_color(bt.border)
            })
            .flex()
            .items_center()
            .gap(px(group_pad))
            .flex_shrink_0()
            .font_family(font_sans);

        container.children(self.options.into_iter().map(move |opt| {
            let hover_bg = bt.element_hover;
            let hover_text = bt.text;
            let (active_bg, active_border) = if accent_active && is_chromatic {
                (
                    bt.accent.opacity(if is_dark { 0.16 } else { 0.12 }),
                    bt.accent.opacity(0.32),
                )
            } else if is_dark {
                (bt.surface_raised, bt.border_strong)
            } else {
                (bt.bg, bt.border)
            };
            let active_shadows = if is_dark {
                bezel::theme::card_selected_shadows()
            } else {
                bezel::theme::content_shadows()
            };

            let fg = if opt.active {
                bt.text
            } else if opt.dimmed {
                bt.text_faint
            } else {
                bt.text_muted
            };

            let mut item = div()
                .id(opt.id)
                .px(px(8.5))
                .py(px(3.0))
                .rounded(px(item_radius))
                .border_1()
                .when(opt.active, |el| {
                    el.bg(active_bg)
                        .border_color(active_border)
                        .shadow(active_shadows)
                })
                .when(!opt.active, |el| {
                    el.border_color(gpui::transparent_black())
                        .hover(move |s| s.bg(hover_bg).text_color(hover_text))
                })
                .flex()
                .items_center()
                .gap(px(4.5))
                .cursor_pointer()
                .when_some(opt.dot_color, |el, color| {
                    el.child(status_dot(color).size(px(5.5)))
                })
                .when_some(opt.icon_name, |el, name| el.child(icon(name, px(12.0), fg)))
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .font_weight(if opt.active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(fg)
                        .whitespace_nowrap()
                        .child(opt.label),
                );

            if let Some(handler) = opt.on_click {
                item = item.on_click(move |event, window, cx| {
                    handler(event, window, cx);
                    cx.stop_propagation();
                });
            }

            item
        }))
    }
}

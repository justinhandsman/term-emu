use crate::components::icon::{IconName, icon};
use crate::theme::{bezel_theme, ui_font_sans};
use bezel::theme::{TextStyle, Typeset as _};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    Styled, Window, div, };
use crate::theme::px;

/// Standard 36px restrained Bezel pane toolbar shared across split-pane surfaces.
#[derive(IntoElement)]
pub struct PaneHeader {
    leading_icon: Option<IconName>,
    title: Option<SharedString>,
    subtitle: Option<SharedString>,
    height: Pixels,
    left_items: Vec<AnyElement>,
    right_items: Vec<AnyElement>,
}

impl PaneHeader {
    pub fn new() -> Self {
        Self {
            leading_icon: None,
            title: None,
            subtitle: None,
            height: px(36.0),
            left_items: Vec::new(),
            right_items: Vec::new(),
        }
    }

    pub fn icon(mut self, icon_name: IconName) -> Self {
        self.leading_icon = Some(icon_name);
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    pub fn left_child(mut self, child: impl IntoElement) -> Self {
        self.left_items.push(child.into_any_element());
        self
    }

    pub fn left_children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.left_items
            .extend(children.into_iter().map(IntoElement::into_any_element));
        self
    }

    pub fn right_child(mut self, child: impl IntoElement) -> Self {
        self.right_items.push(child.into_any_element());
        self
    }

    pub fn right_children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.right_items
            .extend(children.into_iter().map(IntoElement::into_any_element));
        self
    }
}

impl Default for PaneHeader {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for PaneHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);

        div()
            .h(self.height)
            .w_full()
            .px(px(12.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .flex_shrink_0()
            .overflow_hidden()
            .font_family(ui_font_sans(&bt))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(self.leading_icon, |el, name| {
                        el.child(icon(name, px(14.0), bt.text_muted))
                    })
                    .when_some(self.title, |el, title| {
                        el.child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .min_w_0()
                                .truncate()
                                .child(title),
                        )
                    })
                    .when_some(self.subtitle, |el, subtitle| {
                        el.child(
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .min_w_0()
                                .truncate()
                                .child(subtitle),
                        )
                    })
                    .children(self.left_items),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .children(self.right_items),
            )
    }
}

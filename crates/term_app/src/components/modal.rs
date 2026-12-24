use crate::components::button::kbd_badge;
use crate::components::icon::{IconName, icon};
use crate::theme::{bezel_theme, ui_font_sans};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window, div, };
use crate::theme::px;

type DismissHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// Reusable centered Bezel dialog shell with backdrop scrim, click-outside dismissal,
/// consistent header bar, body container, and recessed footer band.
#[derive(IntoElement)]
pub struct ModalDialog {
    id: ElementId,
    width: Pixels,
    height: Option<Pixels>,
    leading_icon: Option<IconName>,
    title: Option<SharedString>,
    header_badge: Option<AnyElement>,
    header_right: Vec<AnyElement>,
    show_esc_hint: bool,
    body_padding: Pixels,
    body_gap: Pixels,
    children: Vec<AnyElement>,
    footer: Option<AnyElement>,
    on_dismiss: Option<DismissHandler>,
}

impl ModalDialog {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            width: px(440.0),
            height: None,
            leading_icon: None,
            title: None,
            header_badge: None,
            header_right: Vec::new(),
            show_esc_hint: true,
            body_padding: px(18.0),
            body_gap: px(12.0),
            children: Vec::new(),
            footer: None,
            on_dismiss: None,
        }
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = Some(height);
        self
    }

    pub fn icon(mut self, icon_name: IconName) -> Self {
        self.leading_icon = Some(icon_name);
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn header_badge(mut self, badge: impl IntoElement) -> Self {
        self.header_badge = Some(badge.into_any_element());
        self
    }

    pub fn header_right(mut self, element: impl IntoElement) -> Self {
        self.header_right.push(element.into_any_element());
        self
    }

    pub fn show_esc_hint(mut self, show: bool) -> Self {
        self.show_esc_hint = show;
        self
    }

    pub fn body_padding(mut self, padding: Pixels) -> Self {
        self.body_padding = padding;
        self
    }

    pub fn body_gap(mut self, gap: Pixels) -> Self {
        self.body_gap = gap;
        self
    }

    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    pub fn on_dismiss(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Box::new(handler));
        self
    }
}

impl ParentElement for ModalDialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ModalDialog {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let has_header =
            self.title.is_some() || self.leading_icon.is_some() || !self.header_right.is_empty();

        let mut shadows = bezel::theme::frame_shadows();
        shadows.extend(bezel::theme::surface_shadows());

        let mut card = div()
            .id(self.id)
            .w(self.width)
            .max_w_full()
            .max_h_full()
            .when_some(self.height, |el, h| el.h(h))
            .rounded(px(BezelTheme::surface_radius()))
            .bg(bt.surface_dialog)
            .border_1()
            .border_color(bt.border_strong)
            .shadow(shadows)
            .overflow_hidden()
            .flex()
            .flex_col()
            .font_family(ui_font_sans(&bt))
            .text_color(bt.text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if has_header {
            card = card.child(
                div()
                    .h(px(BezelTheme::HEADER_HEIGHT))
                    .w_full()
                    .px(px(16.0))
                    .border_b_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(BezelTheme::SPACE))
                            .when_some(self.leading_icon, |el, name| {
                                el.child(icon(name, px(15.0), bt.text_muted))
                            })
                            .when_some(self.title, |el, title| {
                                el.child(
                                    div()
                                        .text_style(TextStyle::Headline)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child(title),
                                )
                            })
                            .when_some(self.header_badge, |el, badge| el.child(badge)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(BezelTheme::SPACE))
                            .children(self.header_right)
                            .when(self.show_esc_hint, |el| el.child(kbd_badge("Esc", cx))),
                    ),
            );
        }

        card = card.child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(self.body_padding)
                .flex()
                .flex_col()
                .gap(self.body_gap)
                .children(self.children),
        );

        if let Some(footer) = self.footer {
            card = card.child(
                div()
                    .w_full()
                    .px(px(16.0))
                    .py(px(11.0))
                    .bg(bt.band)
                    .border_t_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(BezelTheme::SPACE))
                    .flex_shrink_0()
                    .child(footer),
            );
        }

        let mut backdrop = div()
            .key_context("Overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(bt.scrim())
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(card);

        if let Some(handler) = self.on_dismiss {
            backdrop = backdrop.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        backdrop
    }
}

/// Labeled Bezel form field wrapper with crisp typography and bordered input slot.
#[derive(IntoElement)]
pub struct FieldRow {
    label: SharedString,
    hint: Option<SharedString>,
    highlighted: bool,
    input: AnyElement,
}

impl FieldRow {
    pub fn new(label: impl Into<SharedString>, input: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            hint: None,
            highlighted: false,
            input: input.into_any_element(),
        }
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn highlighted(mut self, highlighted: bool) -> Self {
        self.highlighted = highlighted;
        self
    }
}

impl RenderOnce for FieldRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .font_family(ui_font_sans(&bt))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_style(TextStyle::Callout)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(self.label),
                    )
                    .when_some(self.hint, |el, hint| {
                        el.child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .child(hint),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(BezelTheme::button_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(if self.highlighted {
                        bt.ring
                    } else {
                        bt.border
                    })
                    .child(self.input),
            )
    }
}

use crate::theme::{bezel_theme, ui_font_mono, ui_font_sans};
use bezel::theme::{TextStyle, Typeset as _};
use bezel::ui::popover;
use bezel::ui::tooltip::Tooltip;
use gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, };
use crate::theme::px;

pub struct TooltipView {
    label: SharedString,
    shortcut: Option<SharedString>,
}

impl TooltipView {
    pub fn build(
        label: impl Into<SharedString>,
        shortcut: Option<impl Into<SharedString>>,
        cx: &mut App,
    ) -> AnyView {
        let label = label.into();
        let shortcut = shortcut.map(Into::into);
        cx.new(|_| Self { label, shortcut }).into()
    }
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);

        if cx.try_global::<bezel::theme::Theme>().is_some() {
            return div()
                .font_family(font_sans)
                .child(Tooltip::card(
                    self.label.clone(),
                    self.shortcut.clone(),
                    cx,
                ))
                .into_any_element();
        }

        let mut pill = popover::popover_card(&bt)
            .px(px(8.0))
            .py(px(5.0))
            .bg(bt.surface_overlay)
            .border_1()
            .border_color(bt.border)
            .shadow(bezel::theme::surface_shadows())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(bezel::theme::Theme::SPACE))
            .font_family(font_sans)
            .text_style(TextStyle::Callout)
            .text_color(bt.text)
            .child(self.label.clone());

        if let Some(shortcut) = &self.shortcut {
            pill = pill.child(
                div()
                    .font_family(ui_font_mono(&bt))
                    .text_style(TextStyle::Subheadline)
                    .text_color(bt.text_faint)
                    .child(shortcut.clone()),
            );
        }

        pill.into_any_element()
    }
}

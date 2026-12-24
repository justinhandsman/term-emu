use crate::components::icon::{IconName, icon};
use crate::components::tooltip::TooltipView;
use crate::theme::{bezel_theme, ui_font_mono, ui_font_sans};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::widgets::{ButtonStyle, ICON_GLYPH, status_dot};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, BoxShadow, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window,
    div, point, svg,
};
use crate::theme::px;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon_name: IconName,
    icon_size: Pixels,
    button_size: Pixels,
    active: bool,
    danger_hover: bool,
    tint: Option<Hsla>,
    tooltip_label: Option<SharedString>,
    tooltip_shortcut: Option<SharedString>,
    badge_color: Option<Hsla>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon_name: IconName) -> Self {
        Self {
            id: id.into(),
            icon_name,
            icon_size: px(ICON_GLYPH),
            button_size: px(BezelTheme::BUTTON_HEIGHT),
            active: false,
            danger_hover: false,
            tint: None,
            tooltip_label: None,
            tooltip_shortcut: None,
            badge_color: None,
            on_click: None,
        }
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = size;
        self
    }

    pub fn button_size(mut self, size: Pixels) -> Self {
        self.button_size = size;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn danger_hover(mut self, danger: bool) -> Self {
        self.danger_hover = danger;
        self
    }

    pub fn tint(mut self, color: Hsla) -> Self {
        self.tint = Some(color);
        self
    }

    pub fn tooltip(mut self, label: impl Into<SharedString>) -> Self {
        self.tooltip_label = Some(label.into());
        self.tooltip_shortcut = None;
        self
    }

    pub fn tooltip_with_shortcut(
        mut self,
        label: impl Into<SharedString>,
        shortcut: Option<&'static str>,
    ) -> Self {
        self.tooltip_label = Some(label.into());
        self.tooltip_shortcut = shortcut.map(SharedString::from);
        self
    }

    pub fn badge(mut self, color: Hsla) -> Self {
        self.badge_color = Some(color);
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

impl RenderOnce for IconButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let rest_icon = self.tint.unwrap_or(if self.active {
            bt.text
        } else {
            bt.text_muted
        });
        let hover_bg = bt.element_hover;
        let active_bg = bt.element_active;
        let danger_hover_bg = bt.danger.opacity(0.14);
        let danger_active_bg = bt.danger.opacity(0.22);
        let danger_fg = bt.danger;
        let primary_fg = bt.text;
        let danger_hover = self.danger_hover;
        let is_active = self.active;
        let has_custom_tint = self.tint.is_some();

        let icon_el = svg()
            .path(SharedString::from(self.icon_name.path()))
            .size(self.icon_size)
            .text_color(rest_icon)
            .flex_shrink_0()
            .when(danger_hover, |el| {
                el.group_hover("bezel-icon-btn", move |style| style.text_color(danger_fg))
            })
            .when(!danger_hover && !has_custom_tint && !self.active, |el| {
                el.group_hover("bezel-icon-btn", move |style| style.text_color(primary_fg))
            });

        let mut base = div()
            .id(self.id)
            .group("bezel-icon-btn")
            .relative()
            .flex_none()
            .w(self.button_size)
            .h(self.button_size)
            .rounded(px(BezelTheme::control_radius()))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(is_active, |el| {
                el.bg(active_bg)
                    .shadow(bezel::theme::card_selected_shadows())
            })
            .hover(move |style| {
                if danger_hover {
                    style.bg(danger_hover_bg).text_color(danger_fg)
                } else if is_active {
                    style.bg(active_bg).text_color(primary_fg)
                } else {
                    style.bg(hover_bg).text_color(primary_fg)
                }
            })
            .active(move |style| {
                if danger_hover {
                    style.bg(danger_active_bg)
                } else {
                    style.bg(active_bg)
                }
            })
            .child(icon_el)
            .when_some(self.badge_color, |el, color| {
                el.child(
                    status_dot(color)
                        .absolute()
                        .top(px(3.0))
                        .right(px(3.0))
                        .border_1()
                        .border_color(bt.surface),
                )
            });

        if let Some(label) = self.tooltip_label {
            let shortcut = self.tooltip_shortcut;
            base = base.tooltip(move |_window, cx| {
                TooltipView::build(label.clone(), shortcut.clone(), cx)
            });
        }

        if let Some(handler) = self.on_click {
            base = base.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        base
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

impl ButtonVariant {
    fn bezel_style(self) -> ButtonStyle {
        match self {
            Self::Primary => ButtonStyle::Prominent,
            Self::Secondary => ButtonStyle::Secondary,
            Self::Ghost => ButtonStyle::Ghost,
            Self::Danger => ButtonStyle::Destructive,
        }
    }
}

#[derive(IntoElement)]
pub struct ActionButton {
    id: ElementId,
    label: SharedString,
    variant: ButtonVariant,
    leading_icon: Option<IconName>,
    compact: bool,
    disabled: bool,
    tooltip_label: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl ActionButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: ButtonVariant::Secondary,
            leading_icon: None,
            compact: false,
            disabled: false,
            tooltip_label: None,
            on_click: None,
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn icon(mut self, icon_name: IconName) -> Self {
        self.leading_icon = Some(icon_name);
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn tooltip(mut self, label: impl Into<SharedString>) -> Self {
        self.tooltip_label = Some(label.into());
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

impl RenderOnce for ActionButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let style = self.variant.bezel_style();
        let (height, pad_x, icon_size) = if self.compact {
            (px(BezelTheme::BUTTON_HEIGHT), px(8.5), px(12.5))
        } else {
            (px(28.0), px(11.0), px(13.5))
        };

        let (bg, border, text_color, weight) = match style {
            ButtonStyle::Prominent => (
                Some(bt.accent_strong),
                None,
                bt.on_accent,
                FontWeight::MEDIUM,
            ),
            ButtonStyle::Secondary => (
                Some(bt.surface_raised),
                Some(bt.border_strong),
                bt.text,
                FontWeight::MEDIUM,
            ),
            ButtonStyle::Ghost => (None, None, bt.text_muted, FontWeight::NORMAL),
            ButtonStyle::Destructive => (
                Some(bt.danger_strong),
                None,
                bt.on_accent,
                FontWeight::MEDIUM,
            ),
        };

        let hover_bg = match style {
            ButtonStyle::Secondary => bt.surface_raised_hover,
            ButtonStyle::Ghost => bt.element_hover,
            ButtonStyle::Prominent | ButtonStyle::Destructive => bt.element_hover,
        };
        let active_bg = bt.element_active;
        let hover_text = bt.text;

        let mut base = div()
            .id(self.id)
            .h(height)
            .px(pad_x)
            .rounded(px(BezelTheme::button_radius()))
            .when_some(bg, |el, fill| el.bg(fill))
            .when_some(border, |el, color| el.border_1().border_color(color))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.5))
            .flex_shrink_0()
            .font_family(ui_font_sans(&bt))
            .text_style(TextStyle::Callout)
            .font_weight(weight)
            .text_color(text_color)
            .when(self.disabled, |el| el.opacity(0.45))
            .when(!self.disabled, |el| {
                let el = el.cursor_pointer();
                match style {
                    ButtonStyle::Prominent | ButtonStyle::Destructive => el
                        .hover(|s| s.opacity(0.9))
                        .active(|s| s.opacity(0.82)),
                    ButtonStyle::Secondary => el
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(hover_bg)),
                    ButtonStyle::Ghost => el
                        .hover(move |s| s.bg(hover_bg).text_color(hover_text))
                        .active(move |s| s.bg(active_bg)),
                }
            })
            .when_some(self.leading_icon, |el, name| {
                el.child(icon(name, icon_size, text_color))
            })
            .child(self.label);

        if let Some(label) = self.tooltip_label {
            base = base.tooltip(move |_window, cx| {
                TooltipView::build(label.clone(), None::<SharedString>, cx)
            });
        }

        if !self.disabled
            && let Some(handler) = self.on_click
        {
            base = base.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        base
    }
}

/// Renders a crisp Bezel keycap (`font_mono`, `surface_raised`, 1px hairline + subtle bottom bevel).
pub fn kbd_badge(label: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let bt = bezel_theme(cx);
    let bevel = BoxShadow {
        color: bt.border_strong,
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: false,
    };

    div()
        .flex_none()
        .h(px(19.0))
        .min_w(px(19.0))
        .px(px(5.0))
        .rounded(px(5.0))
        .bg(bt.surface_raised)
        .border_1()
        .border_color(bt.border)
        .shadow(vec![bevel])
        .flex()
        .items_center()
        .justify_center()
        .font_family(ui_font_mono(&bt))
        .text_style(TextStyle::Caption)
        .font_weight(FontWeight::MEDIUM)
        .text_color(bt.text_muted)
        .child(label.into())
}

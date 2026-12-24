use crate::components::icon::{IconName, icon};
use crate::theme::{ThemeTokens, bezel_theme, ui_font_sans};
use bezel::theme::Theme as BezelTheme;
use bezel::ui::widgets::status_dot;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, };
use crate::theme::px;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Semantic color tone shared across badges, banners, status pills, and indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Neutral,
    Accent,
    Info,
    Success,
    Warning,
    Danger,
}

impl Tone {
    /// Returns `(background, border, foreground)` using restrained translucent Bezel tints.
    pub fn colors(self, theme: &ThemeTokens) -> (Hsla, Hsla, Hsla) {
        let fill_a = if theme.is_dark { 0.12 } else { 0.10 };
        let border_a = if theme.is_dark { 0.22 } else { 0.20 };
        match self {
            Self::Neutral => (
                theme.surface_container_highest.opacity(0.65),
                theme.outline_variant,
                theme.text_secondary,
            ),
            Self::Accent => (
                theme.accent.opacity(fill_a),
                theme.accent.opacity(border_a),
                theme.on_primary_container,
            ),
            Self::Info => (
                theme.info.opacity(fill_a),
                theme.info.opacity(border_a),
                theme.info,
            ),
            Self::Success => (
                theme.success.opacity(fill_a),
                theme.success.opacity(border_a),
                theme.success,
            ),
            Self::Warning => (
                theme.status_attention.opacity(fill_a),
                theme.status_attention.opacity(border_a),
                theme.status_attention,
            ),
            Self::Danger => (
                theme.status_exited.opacity(fill_a),
                theme.status_exited.opacity(border_a),
                theme.on_error_container,
            ),
        }
    }

    pub fn dot_color(self, theme: &ThemeTokens) -> Hsla {
        match self {
            Self::Neutral => theme.text_muted,
            Self::Accent => theme.accent,
            Self::Info => theme.info,
            Self::Success => theme.success,
            Self::Warning => theme.status_attention,
            Self::Danger => theme.status_exited,
        }
    }

    /// Resolves `(background, border, foreground)` directly against the active Bezel [`Theme`].
    pub(crate) fn bezel_colors(
        self,
        bt: &BezelTheme,
        info_color: Hsla,
    ) -> (Hsla, Hsla, Hsla) {
        let is_dark = bt.appearance.is_dark();
        let fill_a = if is_dark { 0.12 } else { 0.10 };
        let border_a = if is_dark { 0.22 } else { 0.20 };
        match self {
            Self::Neutral => (bt.ink(0.06), bt.border, bt.text_muted),
            Self::Accent => {
                let is_chromatic = bt.accent.s > 0.01;
                if is_chromatic {
                    (
                        bt.accent.opacity(fill_a + 0.02),
                        bt.accent.opacity(border_a),
                        bt.accent,
                    )
                } else {
                    (bt.ink(0.09), bt.border_strong, bt.text)
                }
            }
            Self::Info => (
                info_color.opacity(fill_a),
                info_color.opacity(border_a),
                info_color,
            ),
            Self::Success => (
                bt.success.opacity(fill_a),
                bt.success.opacity(border_a),
                bt.success_muted,
            ),
            Self::Warning => (
                bt.warning.opacity(fill_a),
                bt.warning.opacity(border_a),
                bt.warning_muted,
            ),
            Self::Danger => (
                bt.danger.opacity(fill_a),
                bt.danger.opacity(border_a),
                bt.danger_muted,
            ),
        }
    }

    pub(crate) fn bezel_dot_color(self, bt: &BezelTheme, info_color: Hsla) -> Hsla {
        match self {
            Self::Neutral => bt.text_muted,
            Self::Accent => {
                if bt.accent.s > 0.01 {
                    bt.accent
                } else {
                    bt.text
                }
            }
            Self::Info => info_color,
            Self::Success => bt.success,
            Self::Warning => bt.warning,
            Self::Danger => bt.danger,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeSize {
    Xs,
    #[default]
    Sm,
    Md,
}

/// Sleek, low-noise Bezel micro-tag badge with optional dot, icon, and click action.
#[derive(IntoElement)]
pub struct Badge {
    id: Option<ElementId>,
    label: SharedString,
    tone: Tone,
    size: BadgeSize,
    pill: bool,
    bordered: bool,
    leading_dot: Option<Hsla>,
    use_tone_dot: bool,
    leading_icon: Option<IconName>,
    on_click: Option<ClickHandler>,
}

impl Badge {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            id: None,
            label: label.into(),
            tone: Tone::Neutral,
            size: BadgeSize::Sm,
            pill: false,
            bordered: false,
            leading_dot: None,
            use_tone_dot: false,
            leading_icon: None,
            on_click: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn size(mut self, size: BadgeSize) -> Self {
        self.size = size;
        self
    }

    /// Renders with tight micro-tag rounding (`4px`).
    pub fn square(mut self) -> Self {
        self.pill = false;
        self
    }

    pub fn bordered(mut self) -> Self {
        self.bordered = true;
        self
    }

    pub fn dot(mut self) -> Self {
        self.use_tone_dot = true;
        self
    }

    pub fn dot_color(mut self, color: Hsla) -> Self {
        self.leading_dot = Some(color);
        self
    }

    pub fn icon(mut self, icon_name: IconName) -> Self {
        self.leading_icon = Some(icon_name);
        self
    }

    pub fn on_click(
        mut self,
        id: impl Into<ElementId>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.id = Some(id.into());
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let info_color =
            bezel::theme::oklch(if bt.appearance.is_dark() { 0.74 } else { 0.52 }, 0.145, 240.0);
        let (bg, border, fg) = self.tone.bezel_colors(&bt, info_color);
        let dot_color = self
            .leading_dot
            .or_else(|| self.use_tone_dot.then(|| self.tone.bezel_dot_color(&bt, info_color)));

        let (pad_x, pad_y, font_sz, line_h, icon_sz, dot_sz) = match self.size {
            BadgeSize::Xs => (px(5.0), px(1.5), px(10.0), px(13.0), px(10.0), px(5.0)),
            BadgeSize::Sm => (px(6.5), px(2.0), px(10.5), px(14.0), px(11.0), px(5.5)),
            BadgeSize::Md => (px(8.0), px(2.5), px(11.0), px(15.0), px(12.0), px(6.0)),
        };

        let has_click = self.on_click.is_some();

        let inner = div()
            .px(pad_x)
            .py(pad_y)
            .rounded(if self.pill { px(999.0) } else { px(5.0) })
            .bg(bg)
            .when(self.bordered, |el| el.border_1().border_color(border))
            .flex()
            .items_center()
            .gap(px(4.5))
            .flex_shrink_0()
            .font_family(ui_font_sans(&bt))
            .when_some(dot_color, |el, color| {
                el.child(status_dot(color).size(dot_sz))
            })
            .when_some(self.leading_icon, |el, name| {
                el.child(icon(name, icon_sz, fg))
            })
            .child(
                div()
                    .text_size(font_sz)
                    .line_height(line_h)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .whitespace_nowrap()
                    .child(self.label),
            );

        if let Some(id) = self.id {
            let mut stateful = inner.id(id);
            if has_click {
                stateful = stateful.cursor_pointer().hover(|s| s.opacity(0.85));
            }
            if let Some(handler) = self.on_click {
                stateful = stateful.on_click(move |event, window, cx| {
                    handler(event, window, cx);
                    cx.stop_propagation();
                });
            }
            stateful.into_any_element()
        } else {
            inner.into_any_element()
        }
    }
}

/// Tiny circular status indicator dot built on `bezel::ui::widgets::status_dot`.
#[derive(IntoElement)]
pub struct StatusDot {
    tone: Tone,
    custom_color: Option<Hsla>,
    size: Pixels,
}

impl StatusDot {
    pub fn new(tone: Tone) -> Self {
        Self {
            tone,
            custom_color: None,
            size: px(6.0),
        }
    }

    pub fn color(color: Hsla) -> Self {
        Self {
            tone: Tone::Neutral,
            custom_color: Some(color),
            size: px(6.0),
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for StatusDot {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let info_color =
            bezel::theme::oklch(if bt.appearance.is_dark() { 0.74 } else { 0.52 }, 0.145, 240.0);
        let fill = self
            .custom_color
            .unwrap_or_else(|| self.tone.bezel_dot_color(&bt, info_color));
        status_dot(fill).size(self.size)
    }
}

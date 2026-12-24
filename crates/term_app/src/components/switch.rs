use crate::theme::bezel_theme;
use bezel::ui::widgets::Controls as _;
use gpui::{
    App, BoxShadow, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, StatefulInteractiveElement, Styled, Window, div, hsla, point, };
use crate::theme::px;

type ToggleHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwitchSize {
    Sm,
    #[default]
    Md,
}

/// SwiftUI / Bezel-style pill toggle switch built on `bezel::ui::widgets::Controls::toggle`.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    checked: bool,
    size: SwitchSize,
    on_toggle: Option<ToggleHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            size: SwitchSize::Md,
            on_toggle: None,
        }
    }

    pub fn size(mut self, size: SwitchSize) -> Self {
        self.size = size;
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

impl RenderOnce for Switch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let is_chromatic = bt.accent.s > 0.01;

        let base = if self.size == SwitchSize::Sm && !is_chromatic {
            bt.toggle(self.checked)
        } else {
            let (width, height, knob, pad) = match self.size {
                SwitchSize::Sm => (32.0, 18.0, 14.0, 2.0),
                SwitchSize::Md => (36.0, 20.0, 16.0, 2.0),
            };
            let track_bg = if self.checked {
                if is_chromatic {
                    bt.accent_strong
                } else {
                    bt.text
                }
            } else {
                bt.ink(0.16)
            };
            let thumb_bg = if self.checked {
                bezel::theme::legible_on(track_bg, bt.solid, bt.on_solid)
            } else if bt.appearance.is_dark() {
                gpui::white().opacity(0.88)
            } else {
                gpui::white()
            };
            let thumb_left = if self.checked {
                width - knob - pad
            } else {
                pad
            };
            let thumb_shadow = BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.20),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
                inset: false,
            };

            div()
                .flex_none()
                .w(px(width))
                .h(px(height))
                .rounded_full()
                .bg(track_bg)
                .relative()
                .child(
                    div()
                        .absolute()
                        .top(px(pad))
                        .left(px(thumb_left))
                        .size(px(knob))
                        .rounded_full()
                        .bg(thumb_bg)
                        .shadow(vec![thumb_shadow]),
                )
        };

        let mut track = base.id(self.id).cursor_pointer();
        if let Some(handler) = self.on_toggle {
            track = track.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        track
    }
}

use gpui::{
    AnyElement, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Styled, canvas, div, point,
    px,
};
use term_core::PromptShape;

/// Renders crisp native GPUI vector Powerline caps (`Arrow`, `Slanted`, `Fade`) without relying
/// on Nerd Font private-use glyphs that render as missing-glyph boxes in standard monospace fonts.
pub fn render_prompt_cap(
    shape: PromptShape,
    is_right: bool,
    color: Hsla,
    height: Pixels,
) -> Option<AnyElement> {
    match shape {
        PromptShape::Arrow | PromptShape::Slanted => {
            let cap_w = px(6.0);
            Some(
                canvas(
                    |bounds, _window, _cx| bounds,
                    move |bounds, _, window, _cx| {
                        let x0 = bounds.origin.x;
                        let y0 = bounds.origin.y;
                        let x1 = bounds.origin.x + bounds.size.width;
                        let y1 = bounds.origin.y + bounds.size.height;
                        let ym = y0 + bounds.size.height * 0.5;
                        let mut pb = PathBuilder::fill();
                        match (shape, is_right) {
                            (PromptShape::Arrow, false) => {
                                pb.move_to(point(x0, y0));
                                pb.line_to(point(x1, ym));
                                pb.line_to(point(x0, y1));
                                pb.close();
                            }
                            (PromptShape::Arrow, true) => {
                                pb.move_to(point(x1, y0));
                                pb.line_to(point(x0, ym));
                                pb.line_to(point(x1, y1));
                                pb.close();
                            }
                            (PromptShape::Slanted, false) => {
                                pb.move_to(point(x0, y0));
                                pb.line_to(point(x1, y0));
                                pb.line_to(point(x0, y1));
                                pb.close();
                            }
                            (PromptShape::Slanted, true) => {
                                pb.move_to(point(x1, y0));
                                pb.line_to(point(x1, y1));
                                pb.line_to(point(x0, y1));
                                pb.close();
                            }
                            _ => return,
                        }
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, color);
                        }
                    },
                )
                .w(cap_w)
                .h(height)
                .flex_none()
                .into_any_element(),
            )
        }
        PromptShape::Fade => {
            let alphas: [f32; 3] = if is_right {
                [0.14, 0.30, 0.54]
            } else {
                [0.54, 0.30, 0.14]
            };
            Some(
                div()
                    .flex_none()
                    .h(height)
                    .flex()
                    .items_center()
                    .children(
                        alphas
                            .into_iter()
                            .map(|a| div().w(px(2.0)).h_full().bg(color.opacity(a))),
                    )
                    .into_any_element(),
            )
        }
        _ => None,
    }
}

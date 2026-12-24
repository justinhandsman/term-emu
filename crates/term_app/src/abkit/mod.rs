mod host;
mod surface;
mod view;

use crate::macos_webview::{NativeWebView, NativeWebViewState, ScreenshotResultCallback};
use gpui::{Bounds, Pixels, Window};
use std::path::PathBuf;
use view::AbView;

/// Browser tabs only. Design Studio always embeds the system web view.
pub(crate) enum BrowserWebView {
    System(NativeWebView),
    AbKit(Box<AbView>),
}

macro_rules! forward {
    ($receiver:ty => {$(fn $method:ident($($arg:ident: $ty:ty),*) $(-> $result:ty)?;)*}) => {
        $(pub(crate) fn $method(self: $receiver $(, $arg: $ty)*) $(-> $result)? {
            match self {
                Self::System(view) => view.$method($($arg),*),
                Self::AbKit(view) => view.$method($($arg),*),
            }
        })*
    };
}

impl BrowserWebView {
    pub(crate) fn attach(window: &Window) -> Option<Self> {
        if std::env::var_os("TERMEMU_BROWSER_ENGINE").as_deref() == Some("abkit".as_ref()) {
            if let Some(view) = AbView::attach(window) {
                return Some(Self::AbKit(Box::new(view)));
            }
            tracing::warn!("ABKit unavailable, opening browser tab in WKWebView");
        }
        NativeWebView::attach(window).map(Self::System)
    }

    pub(crate) fn is_closed(&self) -> bool {
        matches!(self, Self::AbKit(view) if view.is_closed())
    }

    pub(crate) fn pump(&mut self) -> Option<String> {
        match self {
            Self::System(_) => None,
            Self::AbKit(view) => view.pump(),
        }
    }

    forward! {
        &mut Self => {
            fn set_frame(bounds: Bounds<Pixels>, window: &Window);
            fn ensure_nonzero_frame();
            fn set_visible(visible: bool);
            fn load_url(url: &str) -> bool;
        }
    }

    forward! {
        &Self => {
            fn go_back();
            fn go_forward();
            fn reload();
            fn current_state() -> NativeWebViewState;
            fn eval_js(script: &str);
            fn eval_js_string(script: &str, callback: Box<dyn FnOnce(Option<String>)>);
            fn eval_js_result(script: &str, callback: Box<dyn FnOnce(Result<String, String>)>);
            fn take_screenshot_png(path: PathBuf, callback: ScreenshotResultCallback);
        }
    }
}

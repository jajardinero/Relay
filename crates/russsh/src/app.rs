//! GPUI owns the desktop event loop; SSH sessions run on their own tokio runtime.

use std::sync::Arc;

use gpui_kit::component::TitleBar;
use gpui_kit::{prelude::*, *};

use crate::store::secrets::DesktopKeyring;
use crate::ui::{LaunchRequest, RusSsh, Stores};

pub fn run(launch: Option<LaunchRequest>) {
    // Start the SSH runtime before the window so the first connection doesn't wait for it.
    let _ = crate::ssh::runtime();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.bind_keys(crate::terminal::view::key_bindings());
            cx.bind_keys(crate::ui::key_bindings());
            cx.bind_keys(crate::ui::session_key_bindings());
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(820.), px(560.))),
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some(crate::APP_ID.into()),
                titlebar: Some(TitlebarOptions {
                    title: Some(crate::APP_NAME.into()),
                    ..TitleBar::title_bar_options()
                }),
                ..TitleBar::window_options()
            };
            let secrets = Arc::new(DesktopKeyring::default());
            if let Err(error) = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| RusSsh::new(Stores::load(), launch, secrets, window, cx))
            }) {
                tracing::error!(%error, "couldn't open the window");
                cx.quit();
            }
            cx.activate(true);
        });
}

// For test/window/run.mjs only: talks to a stand-in model on this computer, and runs a script
// in the window that types and clicks. Both come from the environment, so this must never ship.
#[cfg(not(debug_assertions))]
compile_error!("window-test must not be in a release build");

use tauri::{webview::PageLoadEvent, Builder, Wry};

// No fallback to the real address: a test must not cost money.
pub fn model_url() -> String {
    std::env::var("DESKMATE_WINDOW_TEST_MODEL").expect("DESKMATE_WINDOW_TEST_MODEL is not set")
}

pub fn drive(builder: Builder<Wry>) -> Builder<Wry> {
    let script = std::env::var("DESKMATE_WINDOW_TEST_SCRIPT").expect("DESKMATE_WINDOW_TEST_SCRIPT is not set");
    builder.on_page_load(move |window, page| {
        if page.event() == PageLoadEvent::Finished {
            window.eval(&script).expect("could not run the test script");
        }
    })
}

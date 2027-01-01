//! A window with one empty page of the engine and nothing else, to compare with: what this shows too is not
//! ours. Its profile is in the folder that `MB_PROFILE_DIR` names.
//!
//!     cargo build --example bare

use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let events = EventLoop::new();
    let window = WindowBuilder::new().with_title("Bare").build(&events)?;
    let mut context = WebContext::new(std::env::var_os("MB_PROFILE_DIR").map(Into::into));
    let _view = WebViewBuilder::new_with_web_context(&mut context).with_url("about:blank").build(&window)?;
    events.run(move |event, _, next| {
        *next = ControlFlow::Wait;
        if matches!(event, Event::WindowEvent { event: WindowEvent::CloseRequested, .. }) {
            *next = ControlFlow::Exit;
        }
    })
}

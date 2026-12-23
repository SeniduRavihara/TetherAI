//! Walks the real window through its screens and saves a picture of each.
//! Needs a running daemon: `cargo run -p tether-ui --example tour -- <folder> <project>`
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, SharedString};
use std::time::Duration;
use tether_ui::AppWindow;

/// Clicks the message box, as a person would.
fn click_message_box(window: &AppWindow) {
    let size = window
        .window()
        .size()
        .to_logical(window.window().scale_factor());
    let position = LogicalPosition::new(size.width * 0.6, size.height - 95.0);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        window.window().dispatch_event(event);
    }
}

fn type_text(window: &AppWindow, text: &str) {
    for c in text.chars() {
        // Return sends the message; Shift+Return starts a new line.
        let shift = (c == '\n').then(|| SharedString::from(Key::Shift));
        let text = if c == '\n' {
            Key::Return.into()
        } else {
            SharedString::from(c)
        };
        if let Some(text) = shift.clone() {
            window
                .window()
                .dispatch_event(WindowEvent::KeyPressed { text });
        }
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        if let Some(text) = shift {
            window
                .window()
                .dispatch_event(WindowEvent::KeyReleased { text });
        }
    }
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("output folder");
    let project = args.next().expect("project name");
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let window = tether_ui::app::open()?;
    let weak = window.as_weak();
    let tour = async move {
        let step = async |name: &'static str, wait: u64, act: fn(&AppWindow)| {
            let _ = weak.upgrade_in_event_loop(move |w| act(&w));
            tokio::time::sleep(Duration::from_millis(wait)).await;
            let path = format!("{folder}/{name}.png");
            let _ = weak.upgrade_in_event_loop(move |w| match w.window().take_snapshot() {
                Ok(p) => {
                    image::save_buffer(
                        path,
                        p.as_bytes(),
                        p.width(),
                        p.height(),
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                    let turns: Vec<_> =
                        w.get_turns().iter().map(|t| t.status.to_string()).collect();
                    println!(
                        "{name}: {}x{} turns={turns:?} notice={:?}",
                        p.width(),
                        p.height(),
                        w.get_notice().as_str()
                    );
                }
                Err(e) => println!("{name}: {e}"),
            });
        };
        step("1-home", 2500, |_| {}).await;
        step("1a-typing", 800, |w| {
            click_message_box(w);
            type_text(w, "hi there")
        })
        .await;
        step("1b-two-lines", 800, |w| type_text(w, "\nsecond gyp line")).await;
        step("1c-long", 800, |w| {
            for n in 3..=14 {
                type_text(w, &format!("\nline {n}"));
            }
        })
        .await;
        step("1d-cleared", 800, |w| w.invoke_clear_prompt()).await;
        let _ = weak.upgrade_in_event_loop(move |w| w.set_project(project.into()));
        step("2-running", 2500, |w| {
            w.invoke_send("SLOW Add a contact form to the about page".into())
        })
        .await;
        step("3-approval", 7000, |_| {}).await;
        step("4-pushed", 3000, |w| {
            if let Some(turn) = w.get_turns().iter().last() {
                w.invoke_decide(turn.id, true);
            }
        })
        .await;
        step("5-follow-up", 9000, |w| {
            w.invoke_send("Now BREAK it".into())
        })
        .await;
        step("6-git", 2500, |w| {
            w.set_tab(1);
            w.invoke_refresh_git();
        })
        .await;
        step("7-system", 9000, |w| {
            w.set_tab(2);
            w.invoke_run_selftest();
        })
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let _ = slint::quit_event_loop();
    };
    // `AppWindow` handles are Send only as weak references, which is all the tour keeps.
    tokio::spawn(tour);
    window.run()?;
    Ok(())
}

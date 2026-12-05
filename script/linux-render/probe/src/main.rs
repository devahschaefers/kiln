//! Render-service probe: one window with text in hearth's font, solid swatches
//! and a gradient. Follows Markify's dev-hook contract: with MARKIFY_SHOT set it
//! tries `window.render_to_image()` and quits; without it, it stays up so
//! render.sh can grab the window from the X server.
use gpui_kit::*;

const FONT: &str = "Helvetica Neue";

struct Probe;

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let swatch = |c: u32| div().size(px(64.)).rounded(px(10.)).bg(rgb(c));
        div()
            .size_full()
            .bg(rgb(0x121212))
            .text_color(rgb(0xf2f2f2))
            .font_family(FONT)
            .p(px(40.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(div().text_size(px(34.)).font_weight(FontWeight::BOLD).child("Markify render probe"))
            .child(
                div()
                    .text_size(px(15.))
                    .text_color(rgb(0xa7a7a7))
                    .child("Helvetica Neue, 15 px: The quick brown fox jumps over the lazy dog 0123456789"),
            )
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(swatch(0x1db954))
                    .child(swatch(0xe91e63))
                    .child(swatch(0x2196f3))
                    .child(swatch(0xffc107))
                    .child(swatch(0xffffff)),
            )
            .child(
                div()
                    .w(px(420.))
                    .h(px(90.))
                    .rounded(px(12.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(rgb(0x1db954), 0.),
                        linear_color_stop(rgb(0x2196f3), 1.),
                    )),
            )
    }
}

fn main() {
    gpui_kit::application().run(|cx: &mut App| {
        gpui_kit::init(cx);
        let bounds = Bounds::centered(None, size(px(800.), px(500.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Markify render probe".into()), ..Default::default() }),
            ..Default::default()
        };
        let (window, _) = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Probe)).expect("open window");
        if let Ok(path) = std::env::var("MARKIFY_SHOT") {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                cx.update_window(window, |_, window, cx| {
                    window.refresh();
                    match window.render_to_image() {
                        Ok(img) => match img.save(&path) {
                            Ok(()) => eprintln!("screenshot saved to {path}"),
                            Err(err) => eprintln!("screenshot save failed: {err}"),
                        },
                        Err(err) => eprintln!("screenshot failed: {err:#}"),
                    }
                    cx.quit();
                })
                .ok();
            })
            .detach();
        }
        cx.activate(true);
    });
}

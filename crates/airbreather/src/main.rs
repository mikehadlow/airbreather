use gpui_kit::component::label::Label;
use gpui_kit::*;

actions!(airbreather, [Quit]);

struct Shell;

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(Label::new("Airbreather"))
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);

        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.set_menus(vec![Menu {
            name: "Airbreather".into(),
            items: vec![MenuItem::action("Quit Airbreather", Quit)],
            disabled: false,
        }]);

        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Airbreather".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        open_window(options, cx, |_, cx| cx.new(|_| Shell))
            .expect("failed to open the main window");
        cx.activate(true);
    });
}

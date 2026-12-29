use std::rc::Rc;

use glass_bench::core::input::Event;
use glass_bench::layer_run::WindowApp;
use glass_bench::render::{TextEngine, TextMeasurer};
use glass_shell::logging::Log;
use launcher::matching::Searchable;
use launcher::menu::{Menu, Row, Words, surface_size};

#[test]
fn text_on_screen_never_reaches_the_log_even_at_trace() {
    let dir = tempfile::tempdir().unwrap();
    let log = Log::start(dir.path(), "canary").unwrap();
    log.set_level("trace").unwrap();
    let look = glass_shell::theme::look("").unwrap();
    let rows: Rc<[Row]> = ["canary-lead\tcanary-title"]
        .iter()
        .map(|line| Row {
            lead: "canary-lead".into(),
            title: "canary-title".into(),
            detail: "canary-detail".into(),
            search: Searchable::line(line),
            pin: None,
            icon: None,
        })
        .collect();
    let words = Words {
        heading: String::new(),
        prompt: "canary-prompt".into(),
        empty: "canary-empty".into(),
        run: None,
    };
    let (width, height) = surface_size(&look, 560, 4, &words);
    let mut menu = Menu::new(look, rows, words, Box::new(|_| Err("canary-error".into())));
    menu.resized(width, height, 1.0);
    let mut engine = TextEngine::new(false);
    let mut draw = |menu: &mut Menu| {
        menu.step(&mut engine, 0.1);
        for item in menu.paint(width as f32, height as f32, false).items {
            if let glass_bench::render::Item::Text(t) = item {
                engine.measure_text(&t.text, &t.style);
            }
        }
    };
    draw(&mut menu);
    menu.input(Event::Text("canary".into()));
    draw(&mut menu);
    menu.input(Event::Text("-nothing".into()));
    draw(&mut menu);
    log::trace!("the log is at trace");
    log::logger().flush();
    let written: String = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    assert!(written.contains("the log is at trace"));
    let leaks: Vec<_> = written.lines().filter(|l| l.contains("canary-")).collect();
    assert!(
        leaks.is_empty(),
        "{} lines, first {:?}",
        leaks.len(),
        leaks.first()
    );
}

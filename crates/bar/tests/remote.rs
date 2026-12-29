mod common;

use std::time::{Duration, Instant};

use bar::panel::Kind;
use bar::remote;
use bar::state::{Hub, State};

fn wait_for(hub: &Hub, lit: Option<Kind>) {
    let started = Instant::now();
    while hub.snapshot().lit.map(|l| l.kind) != lit {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "never became {lit:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_item_lit_over_the_bus_goes_dark_when_its_time_is_up_or_when_told() {
    let (_bus, address) = common::private_bus();
    unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address) };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let hub = Hub::new(State::default());
    let _served = runtime.block_on(remote::serve(hub.clone())).unwrap();
    let light = |ms| glass_shell::bar::light("volume", Duration::from_millis(ms)).unwrap();
    light(60_000);
    wait_for(&hub, Some(Kind::Volume));
    light(0);
    wait_for(&hub, None);
    light(300);
    wait_for(&hub, Some(Kind::Volume));
    wait_for(&hub, None);
}

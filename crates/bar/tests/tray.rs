#[path = "../examples/tray_item.rs"]
mod item;

mod common;

use std::time::Duration;

use bar::tray;
use item::Probe;
use ksni::TrayMethods;
use tokio::sync::mpsc::UnboundedReceiver;

async fn heard(said: &mut UnboundedReceiver<String>) -> String {
    tokio::time::timeout(Duration::from_secs(5), said.recv())
        .await
        .expect("the tray item was not called")
        .unwrap()
}

#[test]
fn a_real_tray_item_is_listed_and_every_click_reaches_it() {
    let (_bus, address) = common::private_bus();
    unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address) };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let client = tray::connect().await.unwrap();
        let (send, mut said) = tokio::sync::mpsc::unbounded_channel();
        let _handle = Probe(send).spawn().await.unwrap();
        let mut found = Vec::new();
        for _ in 0..100 {
            found = tray::items(&client);
            if found.first().is_some_and(|i| !i.menu.is_empty()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let [probe] = found.as_slice() else {
            panic!("one item expected, got {found:?}");
        };
        assert_eq!(probe.title, "Probe");
        assert_eq!(probe.art.pixmaps[0].width, 22);
        let labels: Vec<_> = probe
            .menu
            .iter()
            .map(|e| (e.label.as_str(), e.enabled, e.separator))
            .collect();
        assert_eq!(
            labels,
            [
                ("Open probe", true, false),
                ("", true, true),
                ("Greyed out", false, false)
            ]
        );
        assert!(probe.menu.iter().all(|e| !e.checked), "{:?}", probe.menu);
        let at = probe.address.clone();
        tray::activate(&at).await.unwrap();
        assert_eq!(heard(&mut said).await, "activate");
        tray::secondary(&at).await.unwrap();
        assert_eq!(heard(&mut said).await, "secondary");
        tray::scroll(&at, -1).await.unwrap();
        assert_eq!(heard(&mut said).await, "scroll -1");
        tray::about_to_show(&client, &at).await.unwrap();
        tray::choose(&client, &at, probe.menu[0].id).await.unwrap();
        assert_eq!(heard(&mut said).await, "open");
    });
}

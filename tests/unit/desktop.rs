use super::*;
use cpui_desktop::Acquired;

#[test]
fn second_launch_restores_hidden_panel() {
    let id = format!("{APP_ID}.test-{}", std::process::id());
    let Acquired::Held(instance) = SingleInstance::acquire(&id).unwrap() else {
        panic!("test instance already running");
    };
    let (tx, rx) = std::sync::mpsc::channel();
    instance.wake_with(Waker::new(move || {
        let _ = tx.send(());
    }));
    let mut desktop = Desktop {
        instance,
        wake: Waker::new(|| {}),
        updater: crate::update::Updater::new(Waker::new(|| {})),
        tray: None,
        tray_retry: None,
        enabled: false,
        layout: Layout::default(),
    };
    assert!(matches!(
        SingleInstance::acquire(&id).unwrap(),
        Acquired::Forwarded
    ));
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    assert_eq!(desktop.poll(), Change::Panel);
    assert!(desktop.enabled);
    assert_eq!(desktop.poll(), Change::None);
}

#[test]
fn tray_icon_is_readable() {
    let icon = Bitmap::from_png(TRAY_ICON).unwrap();
    assert_eq!(icon.size(), (128, 128));
}

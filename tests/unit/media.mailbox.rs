use super::*;
#[test]
fn updates_keep_latest_per_session() {
    let q = Updates::default();
    assert!(q.push(Update::Session(Some(1))));
    for i in 0..1000 {
        assert!(!q.push(Update::Track(i.to_string(), String::new())));
        q.push(Update::Lyrics(None));
    }
    q.push(Update::Track("last".into(), String::new()));
    assert!(matches!(&q.drain()[..],[Update::Session(Some(1)),Update::Track(s,_)] if s=="last"));
    assert!(q.push(Update::NoArt));
    q.push(Update::Session(None));
    assert!(matches!(&q.drain()[..], [Update::Session(None)]));
}

#[test]
fn slider_keeps_latest_value_and_isolates_drags() {
    let slider = Slider::default();
    let Some(Event::Slider(3, first)) = slider.change(3, 20) else {
        panic!()
    };
    assert!(slider.change(3, 80).is_none());
    let next = Slider::default();
    let Some(Event::Slider(4, second)) = next.change(4, 10) else {
        panic!()
    };
    assert_eq!(first.take(), 80);
    assert_eq!(second.take(), 10);
    assert!(next.change(4, 25).is_some());
}

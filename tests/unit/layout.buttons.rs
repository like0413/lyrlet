use super::*;

#[test]
fn animation_publishes_only_the_settled_bounds() {
    for (sequence, expected) in [([264, 213, 208, 208], 208), ([41, 246, 401, 401], 401)] {
        let (tx, rx) = mpsc::channel();
        tx.send(1).unwrap();
        let mut samples = sequence.into_iter();
        let mut output = Vec::new();
        settled_buttons(
            &rx,
            Duration::ZERO,
            || {
                Some(vec![RECT {
                    left: samples.next().unwrap(),
                    ..Default::default()
                }])
            },
            |id, rects| {
                output.push((id, rects.unwrap()[0].left));
                false
            },
        );
        assert_eq!(output, [(1, expected)]);
    }
}

#[test]
fn new_request_discards_the_unfinished_animation() {
    let (tx, rx) = mpsc::channel();
    tx.send(1).unwrap();
    let mut samples = [41, 142, 142].into_iter();
    let mut output = Vec::new();
    settled_buttons(
        &rx,
        Duration::ZERO,
        || {
            let left = samples.next().unwrap();
            if left == 41 {
                tx.send(2).unwrap();
            }
            Some(vec![RECT {
                left,
                ..Default::default()
            }])
        },
        |id, rects| {
            output.push((id, rects.unwrap()[0].left));
            false
        },
    );
    assert_eq!(output, [(2, 142)]);
}

#[test]
fn refresh_waits_for_new_geometry_and_preserves_last_good_read_on_failure() {
    let (request, rx) = mpsc::channel();
    let (tx, results) = mpsc::channel();
    let mut buttons = Buttons {
        request,
        results,
        cached: None,
        generation: 0,
    };
    let rect = |left| RECT {
        left,
        right: left + 50,
        top: 0,
        bottom: 60,
    };
    tx.send((0, Some(vec![rect(41)]))).unwrap();
    assert_eq!(buttons.read(false).unwrap()[0].left, 41);
    assert!(buttons.read(true).is_none());
    let stale = rx.try_recv().unwrap();
    buttons.invalidate();
    tx.send((stale, Some(vec![rect(160)]))).unwrap();
    assert!(buttons.read(false).is_none());
    assert!(buttons.read(true).is_none());
    let current = rx.try_recv().unwrap();
    tx.send((current, None)).unwrap();
    assert_eq!(buttons.read(false).unwrap()[0].left, 41);
    tx.send((current, Some(vec![rect(401)]))).unwrap();
    assert_eq!(buttons.read(false).unwrap()[0].left, 401);
}

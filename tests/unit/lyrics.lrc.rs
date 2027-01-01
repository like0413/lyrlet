use super::*;

#[test]
fn lrc_bounds_and_simultaneous_lines() {
    assert!(parse("[offset:-9223372036854775808]\n[00:01]x", 30000).is_err());
    let s = parse(
        &("[00:01]".repeat(4000) + "x\n[00:01]译文\n[00:03]y"),
        30000,
    )
    .unwrap();
    assert_eq!(s.lines.len(), 3);
    assert_eq!(s.lines[1].text, "译文");
    assert_eq!(s.lines[0].end, 3000);
    assert_eq!(s.lines[1].end, 3000);
    assert!(parse(&("[00:01]".repeat(32769) + "x"), 30000).is_err());
}

#[test]
fn multiple_tags_share_text_but_not_the_next_lines_timestamps() {
    let sheet = parse("[00:02][00:04]A\n[00:03]B\n[offset:500]", 5000).unwrap();
    let lines: Vec<_> = sheet
        .lines
        .iter()
        .map(|line| (line.start, line.end, line.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        [(1500, 2500, "A"), (2500, 3500, "B"), (3500, 5000, "A")]
    );
}

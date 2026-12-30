use super::*;
#[test]
fn matches_only_soda_notification_names() {
    assert!(soda_icon(" 汽水音乐"));
    assert!(soda_icon("汽水音乐"));
    assert!(!soda_icon("汽水音乐助手"));
    assert!(!soda_icon("汽水音乐 - 浏览器"));
}

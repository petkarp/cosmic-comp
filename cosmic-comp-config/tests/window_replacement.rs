use cosmic_comp_config::{ReplacementRule, WindowReplacement};
use std::time::Duration;

#[test]
fn picker_delay_is_specific_to_the_app_and_title() {
    let rules = WindowReplacement::default();
    let delay = |id, title| rules.delay(id, title).as_millis();
    assert_eq!(delay("google-chrome", "Google Chrome"), 450);
    assert_eq!(delay("google-chrome", "Tab - Google Chrome"), 150);
    assert_eq!(delay("other", "Google Chrome"), 150);
}

#[test]
fn first_match_wins_and_delays_are_bounded() {
    let mut rules = WindowReplacement::default();
    rules.default_ms = u64::MAX;
    rules.rules.push(ReplacementRule {
        app_id: "Google-Chrome".into(),
        title: String::new(),
        delay_ms: 0,
    });
    assert_eq!(
        rules.delay("google-chrome", "Google Chrome").as_millis(),
        450
    );
    assert_eq!(rules.delay("google-chrome", "Tab"), Duration::ZERO);
    assert_eq!(rules.delay("", ""), Duration::from_secs(2));
    rules.rules[0].delay_ms = u64::MAX;
    assert_eq!(
        rules.delay("google-chrome", "Google Chrome"),
        Duration::from_secs(2)
    );
}

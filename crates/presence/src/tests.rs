use super::*;
use crate::standin::{Mode, Standin};
use std::sync::atomic::{AtomicU32, Ordering};

fn name(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let unique = format!("sb4-presence-{}-{tag}-{n}", std::process::id());
    if cfg!(windows) { unique } else { std::env::temp_dir().join(unique).to_string_lossy().into_owned() }
}

fn fast() -> Timing {
    Timing { gap: Duration::from_millis(300), retry: Duration::from_millis(100) }
}

fn activity(details: &str, state: &str) -> Activity {
    Activity { details: details.into(), state: state.into(), started: 1_700_000_000, ..Default::default() }
}

fn sets(s: &Standin) -> Vec<String> {
    s.commands().into_iter().filter(|j| j.contains("SET_ACTIVITY")).collect()
}

#[test]
fn the_handshake_and_the_activity_are_as_discord_documents_them() {
    let n = name("a");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("12345", Some(n), fast()).unwrap();
    presence.set(Some(activity("Starship Mario", "242 stars, 4 lives")));
    assert!(standin.wait(5.0, |_| !sets(&standin).is_empty()));
    let frames = standin.frames();
    assert_eq!(frames[0].opcode, frame::HANDSHAKE);
    assert_eq!(frames[0].json, "{\"v\":1,\"client_id\":\"12345\"}");
    let json = &sets(&standin)[0];
    assert!(json.contains(&format!("\"pid\":{}", std::process::id())), "{json}");
    assert!(json.contains("\"details\":\"Starship Mario\""), "{json}");
    assert!(json.contains("\"state\":\"242 stars, 4 lives\""), "{json}");
    assert!(json.contains("\"timestamps\":{\"start\":1700000000}"), "{json}");
    assert!(json.contains("\"large_image\":\"logo\""), "{json}");
    assert!(json.contains("\"type\":0"), "{json}");
}

#[test]
fn only_the_newest_of_quick_changes_is_sent_and_updates_keep_their_gap() {
    let n = name("b");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    presence.set(Some(activity("one", "")));
    assert!(standin.wait(5.0, |_| !sets(&standin).is_empty()));
    for k in 2..8 {
        presence.set(Some(activity(&format!("v{k}"), "")));
    }
    assert!(standin.wait(5.0, |_| sets(&standin).len() >= 2));
    std::thread::sleep(Duration::from_millis(700));
    let sent = sets(&standin);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[1].contains("\"details\":\"v7\""), "{:?}", sent[1]);
}

#[test]
fn the_same_activity_is_not_sent_twice() {
    let n = name("c");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    presence.set(Some(activity("same", "x")));
    assert!(standin.wait(5.0, |_| !sets(&standin).is_empty()));
    presence.set(Some(activity("other", "x")));
    presence.set(Some(activity("same", "x")));
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(sets(&standin).len(), 1);
}

#[test]
fn ending_clears_the_activity_and_says_goodbye() {
    let n = name("d");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    presence.set(Some(activity("level", "1 star, 1 life")));
    assert!(standin.wait(5.0, |_| !sets(&standin).is_empty()));
    let began = Instant::now();
    drop(presence);
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(standin.wait(2.0, |g| g.last().is_some_and(|f| f.opcode == frame::CLOSE)));
    let sent = sets(&standin);
    assert_eq!(sent.len(), 2);
    assert!(!sent[1].contains("activity\":"), "{}", sent[1]);
}

#[test]
fn a_ping_is_answered_with_the_same_payload() {
    let n = name("e");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    presence.set(Some(activity("a", "")));
    assert!(standin.wait(5.0, |g| !g.is_empty()));
    standin.ping();
    assert!(standin.wait(3.0, |g| g.iter().any(|f| f.opcode == frame::PONG && f.json.contains("ping"))));
    drop(presence);
}

#[test]
fn a_discord_that_restarts_is_found_again_and_given_the_latest() {
    let n = name("f");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    presence.set(Some(activity("first", "")));
    assert!(standin.wait(5.0, |_| !sets(&standin).is_empty()));
    standin.kick();
    presence.set(Some(activity("second", "")));
    assert!(standin.wait(8.0, |_| sets(&standin).iter().any(|s| s.contains("second"))));
    assert!(standin.connections() >= 2);
}

#[test]
fn a_discord_that_restarts_is_told_again_with_nothing_new_asked() {
    let n = name("k");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    presence.set(Some(activity("still", "")));
    assert!(standin.wait(5.0, |_| !sets(&standin).is_empty()));
    standin.kick();
    assert!(standin.wait(8.0, |_| standin.connections() >= 2 && sets(&standin).iter().filter(|s| s.contains("still")).count() >= 2));
}

#[test]
fn a_discord_that_starts_later_is_found_and_none_at_all_is_quiet() {
    let n = name("g");
    let presence = Presence::start_with("1", Some(n.clone()), fast()).unwrap();
    let began = Instant::now();
    presence.set(Some(activity("early", "")));
    presence.set(None);
    presence.set(Some(activity("later", "")));
    assert!(began.elapsed() < Duration::from_millis(100));
    std::thread::sleep(Duration::from_millis(400));
    let standin = Standin::start(&n, Mode::Normal);
    assert!(standin.wait(8.0, |_| sets(&standin).iter().any(|s| s.contains("later"))));
    assert!(!sets(&standin).iter().any(|s| s.contains("early")));
}

#[test]
fn a_discord_that_hangs_costs_the_game_nothing() {
    let n = name("h");
    let standin = Standin::start(&n, Mode::Hang);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    let began = Instant::now();
    for k in 0..1000 {
        presence.set(Some(activity(&format!("v{k}"), "")));
    }
    assert!(began.elapsed() < Duration::from_millis(200), "{:?}", began.elapsed());
    std::thread::sleep(Duration::from_millis(300));
    let began = Instant::now();
    drop(presence);
    assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
    drop(standin);
}

#[test]
fn nothing_starts_without_an_application_id() {
    assert!(Presence::start("", None).is_none());
}

#[test]
fn texts_are_made_to_fit_what_discord_takes() {
    assert_eq!(fit("Cosmic Cove Galaxy").as_deref(), Some("Cosmic Cove Galaxy"));
    // Control characters, line breaks and runs of spaces: one space, the ends trimmed.
    assert_eq!(fit("  a\u{1}b\r\n\tc   d\u{7f}\u{85}e ").as_deref(), Some("a b c d e"));
    // Under two characters is nothing: Discord would refuse the whole activity.
    assert_eq!(fit("x"), None);
    assert_eq!(fit(" \u{0}\n"), None);
    assert_eq!(fit("\u{e9}").as_deref(), None);
    // Too long: at most 128 characters, with an ellipsis.
    let long = "\u{e9}toil\u{e9}e ".repeat(40);
    let cut = fit(&long).unwrap();
    assert!(cut.chars().count() == 128 && cut.ends_with('\u{2026}') && !cut.contains("  "), "{cut}");
    let exact = "a".repeat(128);
    assert_eq!(fit(&exact).as_deref(), Some(exact.as_str()));
    assert_eq!(fit(&"a".repeat(129)).unwrap().chars().count(), 128);
}

#[test]
fn the_activity_json_is_what_discord_documents_and_stays_valid_for_hard_names() {
    let json = activity("Boo \"Moon\" \\ Galaxy\nline", "9999 stars, 99 lives").json();
    assert!(json.starts_with("{\"type\":0,\"details\":\"Boo \\\"Moon\\\" \\\\ Galaxy line\""), "{json}");
    assert!(!json.contains("\"name\""), "{json}");
    assert!(!json.contains('\n') && json.ends_with("\"large_text\":\"Cosmic Co-op\"}}"), "{json}");
    // No second line when there is nothing to say; a details text that is nothing falls back to the game's name.
    let bare = activity("", "").json();
    assert!(bare.contains("\"details\":\"Cosmic Co-op\"") && !bare.contains("\"state\""), "{bare}");
}

#[test]
fn switching_the_status_off_clears_it_and_on_again_shows_the_newest() {
    let n = name("i");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    presence.set(Some(activity("level", "1 star, 4 lives")));
    assert!(standin.wait(5.0, |_| sets(&standin).len() == 1));
    // Off (the game's `set(None)`), then on again with something else, as the menu's switch does within a second or two.
    presence.set(None);
    assert!(standin.wait(5.0, |_| sets(&standin).len() == 2));
    assert!(!sets(&standin)[1].contains("\"activity\""), "{}", sets(&standin)[1]);
    presence.set(Some(activity("hub", "2 stars, 4 lives")));
    assert!(standin.wait(5.0, |_| sets(&standin).len() == 3));
    assert!(sets(&standin)[2].contains("\"details\":\"hub\""), "{}", sets(&standin)[2]);
    // Nothing is sent again for an unchanged "off".
    presence.set(None);
    presence.set(None);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(sets(&standin).len(), 4);
}

#[test]
fn with_nothing_to_show_discord_is_not_even_greeted() {
    let n = name("j");
    let standin = Standin::start(&n, Mode::Normal);
    let presence = Presence::start_with("1", Some(n), fast()).unwrap();
    // The status is off from the start: asked for nothing, or for nothing again.
    presence.set(None);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(standin.connections(), 0);
    assert!(standin.frames().is_empty());
    // Switched on: it connects then.
    presence.set(Some(activity("level", "")));
    assert!(standin.wait(5.0, |_| !sets(&standin).is_empty()));
    // Ending while idle is quick too, and says nothing.
    let n = name("k");
    let standin = Standin::start(&n, Mode::Normal);
    let idle = Presence::start_with("1", Some(n), fast()).unwrap();
    let began = Instant::now();
    drop(idle);
    assert!(began.elapsed() < Duration::from_millis(300));
    assert!(standin.frames().is_empty());
}

#[test]
fn a_room_is_shown_with_its_seats_and_its_code_only_as_the_secret() {
    let room = |players, code: Option<&str>| Activity { party: Some(Party { players, most: 4, code: code.map(Into::into), open: false }), ..activity("level", "In co-op") }.json();
    let json = room(2, Some("ABCDEF"));
    assert!(json.contains("\"size\":[2,4]") && json.contains("\"secrets\":{\"join\":\"ABCDEF\"}"), "{json}");
    assert_eq!(json.matches("ABCDEF").count(), 1, "{json}");
    assert!(!room(4, Some("ABCDEF")).contains("ABCDEF"), "a full room");
    assert!(!room(2, None).contains("secrets"));
}

#[test]
fn a_join_is_handed_over_once_and_only_an_open_room_lets_everyone_in() {
    const ASKS: &str = r#"{"cmd":"DISPATCH","evt":"ACTIVITY_JOIN_REQUEST","data":{"user":{"username":"a","id":"42"}}}"#;
    let presence = Presence::start_with("1", Some(name("l")), fast()).unwrap();
    let worker = Worker { inner: presence.inner.clone(), application: String::new(), endpoints: Vec::new(), timing: fast() };
    let join = r#"{"cmd":"DISPATCH","evt":"ACTIVITY_JOIN","data":{"secret":"ABCDEF"}}"#;
    worker.event(join, 1);
    assert_eq!(presence.take_join(), None, "the status is off");
    let mut shown = activity("level", "");
    for open in [false, true] {
        shown.party = Some(Party { players: 1, most: 4, code: Some("GHJKMN".into()), open });
        presence.set(Some(shown.clone()));
        let answer = worker.event(ASKS, 1);
        assert_eq!(answer.is_some_and(|a| a.contains("\"user_id\":\"42\"")), open);
    }
    worker.event(join, 1);
    assert_eq!((presence.take_join().as_deref(), presence.take_join()), (Some("ABCDEF"), None));
}

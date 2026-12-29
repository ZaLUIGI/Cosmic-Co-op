use crate::joining::Identity;
use crate::net::Command;
use crate::{CHAT_MAX, Event, HostOptions, Info, Joint, Part, PlayerState, Rules, SAVE_SIZE, Session, WHOLE, WORLD_MAX};
use sb4_settings::Gameplay;
use sb4_settings::product::{NET_MAGIC, NET_PROTOCOL};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

fn plain_host() -> Session {
    Session::host(0, "Host", 16, Rules::default(), None).unwrap()
}

fn addr_of(host: &Session) -> SocketAddr {
    ([127, 0, 0, 1], host.local_port()).into()
}

/// Polls until `done` accepts the events gathered so far, or fails after a few seconds.
fn gather(session: &Session, mut done: impl FnMut(&[Event]) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        seen.extend(session.poll());
        if done(&seen) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("timed out; saw {seen:?}");
}

fn joined(events: &[Event], id: u8, name: &str) -> bool {
    events.contains(&Event::Joined { id, name: name.into() })
}

fn state(tick: u32) -> PlayerState {
    let joint = Joint { q: [0, 0, 0, 32767], t: [0; 3], s: [4096; 3] };
    PlayerState {
        player: 9,
        tick,
        stage: "Test".into(),
        scenario: 1,
        base: Joint::default().to_matrix(),
        parts: vec![Part { archive: "Mario".into(), pose: WHOLE, hidden: 0, joints: vec![joint; 80] }],
        sounds: vec![],
        actions: 0,
        mode: 0,
    }
}

fn state_with_tick(events: &[Event], tick: u32) -> Option<PlayerState> {
    events.iter().find_map(|e| match e {
        Event::State(s) if s.tick == tick => Some(s.clone()),
        _ => None,
    })
}

/// A host with two clients, both already welcomed.
fn trio() -> (Session, Session, Session) {
    let host = plain_host();
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    gather(&host, |e| joined(e, 1, "Ann"));
    let b = Session::join(addr_of(&host), "Bob").unwrap();
    gather(&host, |e| joined(e, 2, "Bob"));
    gather(&a, |e| joined(e, 2, "Bob"));
    gather(&b, |e| joined(e, 0, "Host") && joined(e, 1, "Ann"));
    (host, a, b)
}

#[test]
fn clients_get_ids_and_see_each_other() {
    let host = plain_host();
    assert_eq!(host.my_id(), Some(0));
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    let seen = gather(&a, |e| joined(e, 0, "Host"));
    assert_eq!(a.my_id(), Some(1));
    assert!(!joined(&seen, 1, "Ann"));
    let b = Session::join(addr_of(&host), "Bob").unwrap();
    gather(&b, |e| joined(e, 0, "Host") && joined(e, 1, "Ann"));
    assert_eq!(b.my_id(), Some(2));
    gather(&a, |e| joined(e, 2, "Bob"));
    gather(&host, |e| joined(e, 1, "Ann") && joined(e, 2, "Bob"));
}

#[test]
fn client_state_reaches_host_and_other_client_with_real_id() {
    let (host, a, b) = trio();
    a.send_state(&state(77));
    let on_host = state_with_tick(&gather(&host, |e| state_with_tick(e, 77).is_some()), 77).unwrap();
    let on_b = state_with_tick(&gather(&b, |e| state_with_tick(e, 77).is_some()), 77).unwrap();
    assert_eq!(on_host.player, 1);
    assert_eq!(on_b.player, 1);
    assert_eq!(on_b.parts, state(77).parts);
}

#[test]
fn host_state_reaches_clients_as_player_zero() {
    let (host, a, b) = trio();
    host.send_state(&state(5));
    for client in [&a, &b] {
        let seen = gather(client, |e| state_with_tick(e, 5).is_some());
        assert_eq!(state_with_tick(&seen, 5).unwrap().player, 0);
    }
}

#[test]
fn leaving_client_is_reported() {
    let (host, a, b) = trio();
    drop(a);
    gather(&host, |e| e.contains(&Event::Left { id: 1 }));
    gather(&b, |e| e.contains(&Event::Left { id: 1 }));
}

#[test]
fn freed_ids_are_reused() {
    let (host, a, b) = trio();
    drop(a);
    gather(&host, |e| e.contains(&Event::Left { id: 1 }));
    let c = Session::join(addr_of(&host), "Cy").unwrap();
    gather(&c, |e| joined(e, 0, "Host"));
    assert_eq!(c.my_id(), Some(1));
    drop(b);
}

fn assert_refused(identity: Identity, text: &str) {
    let host = plain_host();
    let stranger = Session::join_as(addr_of(&host), "Eve", identity).unwrap();
    let seen = gather(&stranger, |e| e.iter().any(|e| matches!(e, Event::Refused(_))));
    assert!(seen.contains(&Event::Refused(text.into())));
    assert_eq!(stranger.my_id(), None);
    std::thread::sleep(Duration::from_millis(100));
    assert!(host.poll().is_empty());
}

#[test]
fn wrong_protocol_is_refused() {
    let text = "Version mismatch: your friend has an older version. Ask them to update.";
    assert_refused(Identity { magic: NET_MAGIC, protocol: NET_PROTOCOL + 1 }, text);
}

#[test]
fn older_client_is_told_to_update() {
    let text = "Version mismatch: your friend has a newer version. Update from the main menu.";
    assert_refused(Identity { magic: NET_MAGIC, protocol: NET_PROTOCOL - 1 }, text);
}

#[test]
fn wrong_magic_is_refused() {
    assert_refused(Identity { magic: *b"XXXX", protocol: NET_PROTOCOL }, "Version mismatch");
}

#[test]
fn seventeenth_player_is_refused() {
    let host = plain_host();
    let clients: Vec<Session> = (0..15).map(|i| Session::join(addr_of(&host), &format!("P{i}")).unwrap()).collect();
    gather(&host, |e| e.iter().filter(|e| matches!(e, Event::Joined { .. })).count() == 15);
    let extra = Session::join(addr_of(&host), "Late").unwrap();
    gather(&extra, |e| e.contains(&Event::Refused("The host refused: the session is full".into())));
    drop(clients);
}

#[test]
fn unreachable_host_closes() {
    let unused = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = unused.local_addr().unwrap();
    let lonely = Session::join(addr, "Ann").unwrap();
    gather(&lonely, |e| e.iter().any(|e| matches!(e, Event::Closed(_))));
}

#[test]
fn host_going_away_closes_clients() {
    let (host, a, _b) = trio();
    drop(host);
    gather(&a, |e| e.iter().any(|e| matches!(e, Event::Closed(_))));
}

fn info(stage: &str) -> Info {
    Info { stage: stage.into(), scenario: 2, character: 1, toad_colour: 0, yoshi_colour: 0, mods: "mod".into(), stars: 5 }
}

fn info_of(events: &[Event], id: u8) -> Option<Info> {
    events.iter().find_map(|e| match e {
        Event::Info { id: from, info } if *from == id => Some(info.clone()),
        _ => None,
    })
}

fn chat_from(events: &[Event], from: u8, text: &str) -> bool {
    events.contains(&Event::Chat { from, text: text.into() })
}

#[test]
fn info_goes_to_everyone_and_to_a_newcomer() {
    let (host, a, b) = trio();
    host.send_info(&info("Home"));
    a.send_info(&info("Cave"));
    gather(&host, |e| info_of(e, 1) == Some(info("Cave")));
    gather(&b, |e| info_of(e, 0) == Some(info("Home")) && info_of(e, 1) == Some(info("Cave")));
    gather(&a, |e| info_of(e, 0) == Some(info("Home")));
    let c = Session::join(addr_of(&host), "Cy").unwrap();
    gather(&c, |e| info_of(e, 0) == Some(info("Home")) && info_of(e, 1) == Some(info("Cave")));
}

#[test]
fn info_given_before_welcome_is_sent_after() {
    let host = plain_host();
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    a.send_info(&info("Early"));
    gather(&host, |e| info_of(e, 1) == Some(info("Early")));
}

#[test]
fn chat_goes_both_ways_and_between_guests() {
    let (host, a, b) = trio();
    host.send_chat("from host");
    gather(&a, |e| chat_from(e, 0, "from host"));
    gather(&b, |e| chat_from(e, 0, "from host"));
    a.send_chat("hi all");
    gather(&host, |e| chat_from(e, 1, "hi all"));
    gather(&b, |e| chat_from(e, 1, "hi all"));
    let long = "x".repeat(CHAT_MAX + 50);
    b.send_chat(&long);
    let seen = gather(&a, |e| chat_from(e, 2, &long[..CHAT_MAX]));
    assert!(!seen.contains(&Event::Chat { from: 1, text: long }));
}

#[test]
fn pings_are_known_after_a_while() {
    let (host, a, b) = trio();
    let ids = |s: &Session| s.pings().iter().map(|p| p.0).collect::<Vec<_>>();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !(ids(&host) == [1, 2] && ids(&a) == [0, 2] && ids(&b) == [0, 1]) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ids(&host), [1, 2]);
    assert_eq!(ids(&a), [0, 2]);
    assert_eq!(ids(&b), [0, 1]);
}

#[test]
fn host_leaving_says_so() {
    let (host, a, _b) = trio();
    drop(host);
    gather(&a, |e| e.contains(&Event::Closed("The host closed the session".into())));
}

fn world_from(events: &[Event], from: u8) -> Vec<Vec<u8>> {
    events.iter().filter_map(|e| match e {
        Event::World { from: sender, bytes } if *sender == from => Some(bytes.clone()),
        _ => None,
    }).collect()
}

fn count_world(events: &[Event]) -> usize {
    events.iter().filter(|e| matches!(e, Event::World { .. })).count()
}

/// Everything that arrives in the next moment.
fn settle(session: &Session) -> Vec<Event> {
    std::thread::sleep(Duration::from_millis(300));
    session.poll()
}

fn numbered(n: u32) -> Vec<u8> {
    n.to_le_bytes().to_vec()
}

fn save_of(fill: u8) -> Vec<u8> {
    vec![fill; SAVE_SIZE]
}

#[test]
fn a_joiner_gets_the_rules_and_the_save_before_anything_else() {
    let rules = Rules { shared_stars: false, touching: 2 };
    let host = Session::host(0, "Host", 16, rules, Some(save_of(9))).unwrap();
    assert_eq!(host.rules(), Some(rules));
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    assert_eq!(a.rules(), None);
    let seen = gather(&a, |e| joined(e, 0, "Host"));
    assert_eq!(seen.first(), Some(&Event::Welcome { rules, save: Some(save_of(9)) }));
    assert_eq!(seen.iter().filter(|e| matches!(e, Event::Welcome { .. })).count(), 1);
    assert_eq!(a.rules(), Some(rules));
}

#[test]
fn a_host_without_a_save_welcomes_without_one() {
    let host = plain_host();
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    let seen = gather(&a, |e| joined(e, 0, "Host"));
    assert_eq!(seen.first(), Some(&Event::Welcome { rules: Rules::default(), save: None }));
}

#[test]
fn a_save_of_the_wrong_size_is_refused() {
    assert!(Session::host(0, "Host", 16, Rules::default(), Some(vec![0; SAVE_SIZE - 1])).is_err());
    assert!(Session::host(0, "Host", 16, Rules::default(), Some(Vec::new())).is_err());
    let host = Session::host(0, "Host", 16, Rules::default(), Some(save_of(1))).unwrap();
    host.set_save(vec![5; 10]);
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    let seen = gather(&a, |e| joined(e, 0, "Host"));
    assert!(matches!(seen.first(), Some(Event::Welcome { save: Some(save), .. }) if *save == save_of(1)));
}

#[test]
fn a_newer_save_goes_to_those_who_join_later() {
    let host = plain_host();
    host.set_save(save_of(3));
    std::thread::sleep(Duration::from_millis(100));
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    let seen = gather(&a, |e| joined(e, 0, "Host"));
    assert!(matches!(seen.first(), Some(Event::Welcome { save: Some(save), .. }) if *save == save_of(3)));
    host.set_save(save_of(4));
    std::thread::sleep(Duration::from_millis(100));
    let b = Session::join(addr_of(&host), "Bob").unwrap();
    let seen = gather(&b, |e| joined(e, 0, "Host"));
    assert!(matches!(seen.first(), Some(Event::Welcome { save: Some(save), .. }) if *save == save_of(4)));
}

#[test]
fn the_hosts_options_reach_those_who_join_and_those_already_in() {
    let host = plain_host();
    let first = HostOptions::from(&Gameplay { odyssey: true, ..Gameplay::AS_THE_GAME });
    host.set_options(first);
    std::thread::sleep(Duration::from_millis(100));
    let a = Session::join(addr_of(&host), "Ann").unwrap();
    gather(&a, |e| e.contains(&Event::Options(first)));
    let second = HostOptions::from(&Gameplay { skip_cutscenes: true, ..Gameplay::AS_THE_GAME });
    host.set_options(second);
    gather(&a, |e| e.contains(&Event::Options(second)));
    let b = Session::join(addr_of(&host), "Bob").unwrap();
    gather(&b, |e| e.contains(&Event::Options(second)));
}

#[test]
fn world_messages_reach_everyone_else_once_and_in_order() {
    let (host, a, b) = trio();
    const COUNT: u32 = 300;
    for n in 0..COUNT {
        a.send_world(None, &numbered(n));
    }
    let want: Vec<Vec<u8>> = (0..COUNT).map(numbered).collect();
    gather(&host, |e| world_from(e, 1).len() == COUNT as usize);
    let on_b = gather(&b, |e| world_from(e, 1).len() == COUNT as usize);
    assert_eq!(world_from(&on_b, 1), want);
    // Nothing more comes, and the sender hears nothing of its own.
    assert_eq!(count_world(&settle(&b)) + count_world(&settle(&host)) + count_world(&settle(&a)), 0);
    host.send_world(None, b"from host");
    for guest in [&a, &b] {
        let seen = gather(guest, |e| count_world(e) == 1);
        assert_eq!(world_from(&seen, 0), [b"from host".to_vec()]);
        assert_eq!(count_world(&settle(guest)), 0);
    }
}

#[test]
fn a_world_message_to_one_player_reaches_only_them() {
    let (host, a, b) = trio();
    b.send_world(Some(1), b"to ann");
    a.send_world(Some(0), b"to host");
    host.send_world(Some(2), b"to bob");
    host.send_world(Some(0), b"to myself");
    let on_a = gather(&a, |e| count_world(e) == 1);
    assert_eq!(world_from(&on_a, 2), [b"to ann".to_vec()]);
    let on_b = gather(&b, |e| count_world(e) == 1);
    assert_eq!(world_from(&on_b, 0), [b"to bob".to_vec()]);
    let on_host = gather(&host, |e| count_world(e) == 1);
    assert_eq!(world_from(&on_host, 1), [b"to host".to_vec()]);
    for session in [&a, &b, &host] {
        assert_eq!(count_world(&settle(session)), 0);
    }
}

#[test]
fn world_messages_keep_their_place_among_a_senders_other_news() {
    let (host, a, b) = trio();
    a.send_info(&info("One"));
    a.send_world(None, b"first");
    a.send_info(&info("Two"));
    a.send_world(None, b"second");
    for seen in [gather(&host, |e| count_world(e) == 2), gather(&b, |e| count_world(e) == 2)] {
        let order: Vec<&str> = seen
            .iter()
            .filter_map(|e| match e {
                Event::Info { id: 1, info } => Some(info.stage.as_str()),
                Event::World { bytes, .. } => Some(std::str::from_utf8(bytes).unwrap()),
                _ => None,
            })
            .collect();
        assert_eq!(order, ["One", "first", "Two", "second"]);
    }
}

#[test]
fn fast_world_messages_go_to_everyone_else_in_order() {
    let (host, a, b) = trio();
    const COUNT: u32 = 200;
    for n in 0..COUNT {
        a.send_world_fast(&numbered(n));
    }
    let seen = gather(&b, |e| count_world(e) >= 1);
    std::thread::sleep(Duration::from_millis(300));
    let all: Vec<Event> = seen.into_iter().chain(b.poll()).collect();
    let numbers: Vec<u32> = world_from(&all, 1).iter().map(|bytes| u32::from_le_bytes(bytes[..4].try_into().unwrap())).collect();
    assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]), "{numbers:?}");
    assert!(numbers.len() <= COUNT as usize);
    gather(&host, |e| count_world(e) >= 1);
    assert_eq!(count_world(&settle(&a)), 0);
    // A host's go to the guests the same way, each of those sent together.
    host.send_world_fast(b"enemies");
    host.send_world_fast(b"more enemies");
    for guest in [&a, &b] {
        let seen = gather(guest, |e| count_world(e) == 2);
        assert_eq!(world_from(&seen, 0), [b"enemies".to_vec(), b"more enemies".to_vec()]);
    }
}

#[test]
fn a_world_message_that_is_too_big_is_not_sent() {
    let (host, a, b) = trio();
    a.send_world(None, &vec![0; WORLD_MAX + 1]);
    a.send_world_fast(&vec![0; WORLD_MAX + 1]);
    host.send_world(Some(2), &vec![0; WORLD_MAX + 1]);
    a.send_world(None, &vec![7; WORLD_MAX]);
    let seen = gather(&b, |e| count_world(e) >= 1);
    assert_eq!(world_from(&seen, 1), [vec![7; WORLD_MAX]]);
    assert_eq!(count_world(&settle(&b)), 0);
}

/// An unreliable packet may be lost, so it is sent again until the host has had enough of the peer.
fn drops_a_peer_that_sends(command: impl Fn() -> Command) {
    let (host, a, b) = trio();
    let mut seen = Vec::new();
    for _ in 0..100 {
        a.commands.send(command()).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        seen.extend(host.poll());
        if seen.contains(&Event::Left { id: 1 }) {
            break;
        }
    }
    assert!(seen.contains(&Event::Left { id: 1 }), "{seen:?}");
    gather(&b, |e| e.contains(&Event::Left { id: 1 }));
    gather(&a, |e| e.iter().any(|e| matches!(e, Event::Closed(_) | Event::Refused(_))));
    assert_eq!(count_world(&settle(&b)), 0);
}

#[test]
fn a_peer_that_sends_a_too_big_world_message_is_dropped() {
    drops_a_peer_that_sends(|| Command::World { to: None, bytes: vec![0; WORLD_MAX + 1] });
}

#[test]
fn a_peer_that_sends_a_too_big_fast_world_message_is_dropped() {
    drops_a_peer_that_sends(|| Command::WorldFast(vec![0; WORLD_MAX + 1]));
}

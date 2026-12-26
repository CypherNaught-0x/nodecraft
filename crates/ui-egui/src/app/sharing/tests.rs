//! Live sharing from the app (#698), against a small relay on this machine: one room, run by
//! `nodecraft_sync::Room` as `nodecraft-cli relay` runs it.
use super::*;
use nodecraft_engine::commands::Services;
use nodecraft_engine::secrets::MemoryStore;
use nodecraft_nodes::NodeKind;
use nodecraft_sync::{Frame, Out, Peer, Room};
use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

type Peers = Arc<Mutex<(Room, HashMap<Peer, Sender<Vec<u8>>>)>>;

/// A relay holding one room, whatever the hello names; its address.
pub(super) fn relay() -> String {
    relay_peers().0
}

/// [`relay`], and who is in its room.
fn relay_peers() -> (String, Peers) {
    relay_refusing(0)
}

/// [`relay_peers`], turning the first `refusals` connections away for now.
fn relay_refusing(refusals: usize) -> (String, Peers) {
    relay_that(refusals, Arc::default())
}

/// [`relay_refusing`], that once `hush` is set drops every connection and answers no new one: who
/// says hello then is among the peers, but not in the room.
fn relay_that(refusals: usize, hush: Arc<AtomicBool>) -> (String, Peers) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("ws://{}/", listener.local_addr().unwrap());
    let peers: Peers = Arc::new(Mutex::new((Room::new(), HashMap::new())));
    let room = Arc::clone(&peers);
    std::thread::spawn(move || {
        for (peer, stream) in listener.incoming().enumerate() {
            let (peers, hush) = (Arc::clone(&peers), Arc::clone(&hush));
            std::thread::spawn(move || {
                let stream = stream.unwrap();
                if peer < refusals { refuse(stream) } else { serve(peer as Peer, stream, &peers, &hush) }
            });
        }
    });
    (address, room)
}

fn deliver(outs: Vec<Out>, to: &HashMap<Peer, Sender<Vec<u8>>>) {
    for out in outs.into_iter().flat_map(Out::apart) {
        let (Out::Send(peer, frame) | Out::Close(peer, frame)) = out else { continue };
        if let Some(sender) = to.get(&peer) {
            let _ = sender.send(frame.encode().unwrap());
        }
    }
}

fn refuse(stream: TcpStream) {
    let mut socket = tungstenite::accept(stream).unwrap();
    socket.read().unwrap();
    let refusal = Frame::RefusedForNow("the relay is full; try again in a moment".into());
    socket.send(tungstenite::Message::binary(refusal.encode().unwrap())).unwrap();
    let _ = socket.close(None);
    while socket.read().is_ok() {}
}

fn serve(peer: Peer, stream: TcpStream, peers: &Peers, hush: &AtomicBool) {
    let mut socket = tungstenite::accept(stream).unwrap();
    socket.get_ref().set_read_timeout(Some(Duration::from_millis(5))).unwrap();
    let (sender, inbox) = channel();
    let mut joined = false;
    loop {
        while let Ok(bytes) = inbox.try_recv() {
            if socket.send(tungstenite::Message::binary(bytes)).is_err() {
                return;
            }
        }
        let hushed = hush.load(Ordering::SeqCst);
        if joined && hushed {
            return;
        }
        match socket.read() {
            Ok(tungstenite::Message::Binary(_)) if hushed => {
                peers.lock().unwrap().1.entry(peer).or_insert_with(|| sender.clone());
            }
            Ok(tungstenite::Message::Binary(bytes)) => {
                let frame = Frame::decode(&bytes).unwrap();
                let mut peers = peers.lock().unwrap();
                let (room, to) = &mut *peers;
                let outs = if joined {
                    room.handle(peer, frame)
                } else {
                    joined = true;
                    to.insert(peer, sender.clone());
                    match frame {
                        Frame::Hello { name, links, .. } => room.join_as(peer, name, links),
                        Frame::HelloLink { link, .. } => room.join_link(peer, link.hash(), now()),
                        _ => panic!("a connection starts with a hello"),
                    }
                };
                deliver(outs, to);
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                // As `nodecraft-cli relay` does every so often.
                let mut peers = peers.lock().unwrap();
                let (room, to) = &mut *peers;
                deliver(room.expire(now()), to);
            }
            Err(_) => {
                let mut peers = peers.lock().unwrap();
                let (room, to) = &mut *peers;
                to.remove(&peer);
                deliver(room.leave(peer), to);
                return;
            }
        }
    }
}

/// An app that shares live, recording the windows it would open.
fn app(opened: &Rc<RefCell<Vec<String>>>) -> NodeCraftApp {
    app_with(opened, Arc::new(MemoryStore::default()))
}

/// [`app`], keeping the relays' access tokens in `keys`.
fn app_with(opened: &Rc<RefCell<Vec<String>>>, keys: Arc<dyn SecretStore>) -> NodeCraftApp {
    let opened = Rc::clone(opened);
    let mut services = Services::default();
    let open: OpenWindow = Box::new(move |link| {
        opened.borrow_mut().push(link.to_owned());
        Ok(())
    });
    let sharing = NodeCraftApp::register_sharing(&mut services, open, keys).unwrap();
    let mut app = NodeCraftApp::with_services(services).unwrap();
    app.sharing = Some(sharing);
    app
}

/// `builder`, drawing for real when `NODECRAFT_SHOTS` names a folder for [`shot`].
fn shots<State>(builder: egui_kittest::HarnessBuilder<State>) -> egui_kittest::HarnessBuilder<State> {
    if std::env::var_os("NODECRAFT_SHOTS").is_some() { builder.wgpu() } else { builder }
}

/// Saves what `h` shows as `name`, for a person to look at, when `NODECRAFT_SHOTS` is set.
fn shot<State>(h: &mut egui_kittest::Harness<'_, State>, name: &str) {
    if let Some(dir) = std::env::var_os("NODECRAFT_SHOTS") {
        h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
    }
}

fn chip(app: &NodeCraftApp) -> String {
    app.sharing.as_ref().unwrap().chip()
}

/// Ticks `apps` until `done` holds.
fn until(apps: &mut [&mut NodeCraftApp], done: impl Fn(&[&mut NodeCraftApp]) -> bool) {
    let ctx = egui::Context::default();
    let started = Instant::now();
    while !done(apps) {
        assert!(started.elapsed() < Duration::from_secs(10), "never came: {:?}", apps.iter().map(|app| chip(app)).collect::<Vec<_>>());
        for app in apps.iter_mut() {
            app.tick_sharing(&ctx);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn entered(app: &NodeCraftApp) -> bool {
    app.sharing.as_ref().and_then(|sharing| sharing.live.as_ref()).is_some_and(|live| live.entered)
}

fn link(app: &NodeCraftApp) -> String {
    app.sharing.as_ref().unwrap().live.as_ref().unwrap().link.reveal()
}

#[test]
fn a_shared_project_reaches_who_joins_and_stopping_keeps_it_there() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let mut owner = app(&opened);
    assert_eq!(chip(&owner), "Share");
    assert_eq!(owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap(), json!({"sharing": true}));
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    assert!(owner.sharing.as_ref().unwrap().panel.open, "the panel opens to show the join link");
    let status = owner.session.dispatch("share.status", &json!({})).unwrap();
    assert_eq!(status["state"], "live");
    let link = link(&owner);
    let room = link.rsplit('=').next().unwrap();
    assert!(!status.to_string().contains(room), "the status never holds the room id");
    // Sharing again is refused while this one lasts.
    assert_eq!(owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap_err().kind, ErrorKind::Conflict);

    // An edit after sharing reaches who joins later.
    let note = NodeId::from_bytes([0x5a; 16]);
    let node = nodecraft_nodes::text::kind().descriptor().instantiate(note, &BTreeMap::new()).unwrap();
    owner.session.dispatch("node.add", &json!({"canvas": owner.canvas, "node": node})).unwrap();

    let mut joiner = app(&opened);
    let ctx = egui::Context::default();
    joiner.join_live(&ctx, &link).unwrap();
    let has_note = |app: &NodeCraftApp| app.session.document().canvases().values().any(|canvas| canvas.nodes().contains_key(&note));
    assert!(!has_note(&joiner));
    // Nothing can be made in the joining window before the shared project comes: it would be lost.
    let early = nodecraft_nodes::text::kind().descriptor().instantiate(NodeId::from_bytes([0x5b; 16]), &BTreeMap::new()).unwrap();
    assert!(joiner.session.dispatch("node.add", &json!({"canvas": joiner.canvas, "node": early})).is_err());
    until(&mut [&mut owner, &mut joiner], |apps| has_note(apps[1]) && chip(apps[1]) == "Live");

    // And the joiner's edits reach the owner.
    let reply = NodeId::from_bytes([0x5c; 16]);
    let node = nodecraft_nodes::text::kind().descriptor().instantiate(reply, &BTreeMap::new()).unwrap();
    joiner.session.dispatch("node.add", &json!({"canvas": joiner.canvas, "node": node})).unwrap();
    let has_reply = |app: &NodeCraftApp| app.session.document().canvases().values().any(|canvas| canvas.nodes().contains_key(&reply));
    until(&mut [&mut owner, &mut joiner], |apps| has_reply(apps[0]));
    assert_eq!(joiner.session.document().id(), owner.session.document().id());
    let canvases = |app: &NodeCraftApp| app.session.document().canvases().keys().copied().collect::<Vec<_>>();
    assert_eq!(canvases(&joiner), canvases(&owner));
    assert!(joiner.session.document().canvases().contains_key(&joiner.canvas), "the joiner shows a shared canvas");
    assert_eq!(joiner.sharing.as_ref().unwrap().live.as_ref().unwrap().status.role, Some(Role::Owner), "a room id joins as its owner");

    // Whoever joined is asked before every run, however small; who shares it isn't, for that alone.
    assert!(joiner.always_asks_on(joiner.canvas) && !owner.always_asks_on(owner.canvas));

    // The joiner leaves; the shared project stays open in its window, the person's own.
    joiner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut joiner], |apps| chip(apps[0]) == "Share");
    assert_eq!(joiner.session.document().id(), owner.session.document().id());
    assert_eq!(joiner.session.dispatch("share.status", &json!({})).unwrap(), json!({"state": "off"}));
    assert!(joiner.notice.as_deref().is_some_and(|notice| notice.contains("stays open")));
    assert!(opened.borrow().is_empty(), "nothing here opened a window");
    // Stopping again has nothing to stop.
    assert_eq!(joiner.session.dispatch("share.stop", &json!({})).unwrap_err().kind, ErrorKind::Conflict);
}

/// A relay that is full for a moment doesn't end the sharing: the room and its link stay, and
/// what was made meanwhile goes in once it has room.
#[test]
fn a_relay_that_is_full_for_now_is_tried_again_and_the_link_still_works() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let (relay, peers) = relay_refusing(1);
    let mut owner = app(&opened);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Reconnecting…");
    let State::Reconnecting { why, .. } = &owner.sharing.as_ref().unwrap().live.as_ref().unwrap().state else { panic!("reconnecting") };
    assert_eq!(why, "the relay is full; try again in a moment");
    let shared = link(&owner);
    let note = NodeId::from_bytes([0x5a; 16]);
    text_note(&mut owner, note);
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    assert_eq!(link(&owner), shared);
    let mut joiner = app(&opened);
    joiner.join_live(&egui::Context::default(), &shared).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| {
        apps[1].session.document().canvases().values().any(|canvas| canvas.nodes().contains_key(&note)) && chip(apps[1]) == "Live"
    });
    drop(peers);
}

fn text_note(app: &mut NodeCraftApp, id: NodeId) {
    let node = nodecraft_nodes::text::kind().descriptor().instantiate(id, &BTreeMap::new()).unwrap();
    app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap();
}

fn holds(app: &NodeCraftApp, id: NodeId) -> bool {
    app.session.document().canvases().values().any(|canvas| canvas.nodes().contains_key(&id))
}

fn live(app: &mut NodeCraftApp) -> &mut Live {
    app.sharing.as_mut().unwrap().live.as_mut().unwrap()
}

/// Puts `people` in the room, in a window that goes on hearing from the relay: each report says anew who is there.
fn cast(app: &mut NodeCraftApp, people: Vec<nodecraft_sync::Person>) {
    let live = live(app);
    live.status.people.clone_from(&people);
    live.cast = Some(people);
}

/// Review of #714: a plan taken while the connection was down, then an edit before it came back,
/// once settled the edit as the room's, and the next merge took it away.
#[test]
fn an_edit_made_while_disconnected_after_taking_a_plan_still_goes_out() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let mut owner = app(&opened);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut joiner = app(&opened);
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[1]) == "Live" && !apps[1].session.document().canvases().is_empty());

    // The owner's edit comes in as a plan the joiner takes while its connection looks down.
    let first = NodeId::from_bytes([0x61; 16]);
    text_note(&mut owner, first);
    let ctx = egui::Context::default();
    let started = Instant::now();
    let connected = loop {
        assert!(started.elapsed() < Duration::from_secs(10), "the owner's edit never came");
        owner.tick_sharing(&ctx);
        joiner.tick_sharing(&ctx);
        if live(&mut joiner).in_flight {
            let State::Connected(n) = live(&mut joiner).state else { continue };
            live(&mut joiner).state = State::Reconnecting { why: "test".into(), at: Instant::now() + Duration::from_secs(60) };
            while live(&mut joiner).in_flight {
                joiner.tick_sharing(&ctx);
                std::thread::sleep(Duration::from_millis(2));
            }
            if holds(&joiner, first) {
                break State::Connected(n);
            }
            live(&mut joiner).state = State::Connected(n);
        }
        std::thread::sleep(Duration::from_millis(5));
    };

    // Offline, the joiner adds its own; then the connection is back.
    let offline = NodeId::from_bytes([0x62; 16]);
    text_note(&mut joiner, offline);
    joiner.tick_sharing(&ctx);
    live(&mut joiner).state = connected;
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[0], offline));
    // And it stays, as the owner's next edit comes through.
    let second = NodeId::from_bytes([0x63; 16]);
    text_note(&mut owner, second);
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], second));
    assert!(holds(&joiner, offline) && holds(&owner, offline));
}

/// Review of #714: stopping left the worker thread and its connection running.
#[test]
fn stopping_closes_the_connection() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let (relay, peers) = relay_peers();
    let mut owner = app(&opened);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    let in_room = || peers.lock().unwrap().1.len();
    // The relay may count the owner in a moment after the owner counts itself live.
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live" && in_room() == 1);
    // Quiet first, so nothing from the relay is left to find the window gone.
    let ctx = egui::Context::default();
    let settled = Instant::now();
    while settled.elapsed() < Duration::from_millis(300) {
        owner.tick_sharing(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    owner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    let started = Instant::now();
    while in_room() != 0 {
        assert!(started.elapsed() < Duration::from_secs(10), "the connection stayed open");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn opening_another_copy_of_the_project_ends_sharing_and_sends_nothing() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let mut owner = app(&opened);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    assert_eq!(owner.session.dispatch("share.status", &json!({})).unwrap()["state"], "connecting", "status says so at once");
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    // Another document with the same project id, as an older copy of the file would be.
    let id = owner.session.document().id();
    owner.session.adopt_joined(nodecraft_engine::collab::joining(id).unwrap()).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    assert!(owner.notice.as_deref().is_some_and(|notice| notice.contains("another project was opened")), "{:?}", owner.notice);
}

/// A project picked among files for the canvas takes a shared one's place as one opened from the File
/// menu does: the sharing ends, and none of it goes into the room.
#[test]
fn a_project_picked_for_the_canvas_ends_sharing_as_opening_one_does() {
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let (first, second) = (dir.path().join("first.ncraft"), dir.path().join("second.ncraft"));
    for (journal, file) in [("one", &first), ("two", &second)] {
        let mut app = stored(dir.path(), journal, &keys, None);
        app.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
    }
    let mut owner = stored(dir.path(), "three", &keys, Some(&first));
    owner.session.dispatch("share.start", &json!({"relay": relay()})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut h = egui_kittest::Harness::builder().with_size(egui::Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
    h.run_steps(4);
    let ctx = h.ctx.clone();
    assert!(h.state_mut().open_picked(&second, &ctx));
    let started = Instant::now();
    while chip(h.state()) != "Share" {
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", h.state().notice);
        h.step();
        h.state_mut().tick_sharing(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(second)));
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("another project was opened")), "{:?}", h.state().notice);
}

#[test]
fn joining_opens_a_window_with_the_link_and_never_hands_it_back() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut app = app(&opened);
    let link = format!("ws://relay.example:7070/#room={}", "ab".repeat(32));
    assert_eq!(app.session.dispatch("share.join", &json!({"link": link})).unwrap(), json!({"opening": true}));
    app.tick_sharing(&egui::Context::default());
    assert_eq!(*opened.borrow(), vec![link]);
    assert_eq!(chip(&app), "Share", "this window isn't shared by opening another");
    let bad = app.session.dispatch("share.join", &json!({"link": "ws://relay/#room=12"})).unwrap_err();
    assert_eq!(bad.kind, ErrorKind::InvalidInput);
}

#[test]
fn a_relay_that_isnt_there_leaves_the_project_as_it_was() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = format!("ws://{}/", listener.local_addr().unwrap());
    drop(listener);
    let mut app = app(&opened);
    let before = app.session.document().clone();
    // No relay given and none in settings.
    assert_eq!(app.session.dispatch("share.start", &json!({})).unwrap_err().kind, ErrorKind::InvalidInput);
    app.sharing.as_mut().unwrap().set_relay(Some(relay));
    app.session.dispatch("share.start", &json!({})).unwrap();
    until(&mut [&mut app], |apps| chip(apps[0]) == "Reconnecting…");
    assert_eq!(app.session.dispatch("share.status", &json!({})).unwrap()["state"], "reconnecting");
    assert_eq!(*app.session.document(), before);
    app.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut app], |apps| chip(apps[0]) == "Share");
}

#[test]
fn the_share_chip_opens_the_panel() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut h = egui_kittest::Harness::builder()
        .with_size(Vec2::new(1200.0, 800.0))
        .with_max_steps(60)
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app(&opened));
    h.run();
    use egui_kittest::kittest::Queryable;
    crate::app::topbar_tests::open_entry(&mut h, "Share");
    h.run();
    assert!(h.state().sharing.as_ref().unwrap().panel.open);
    h.get_by_label("Join a shared project in a new window");
    assert!(h.query_by_label("Stop sharing").is_none());
    crate::app::panel_check::check_open_panels(&h, "Share, not sharing");
}

/// The Share panel, idle and live, opens inside the panel area with no crossing controls at the
/// two window sizes the top-bar panels are checked at (#959).
#[test]
fn the_share_panel_keeps_its_layout_idle_and_live_at_both_sizes() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    for size in [Vec2::new(1000.0, 700.0), Vec2::new(1600.0, 900.0)] {
        // A relay of its own per size: a room keeps its document after everyone leaves.
        let relay = relay();
        let mut owner = app(&opened);
        if let Some(sharing) = &mut owner.sharing {
            sharing.panel.open = true;
        }
        let mut h = egui_kittest::Harness::builder().with_size(size).with_max_steps(60).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
        h.run();
        crate::app::panel_check::check_open_panels(&h, &format!("Share, not sharing, at {size:?}"));
        let mut owner = h.into_state();
        owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
        until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
        if let Some(sharing) = &mut owner.sharing {
            sharing.panel.open = true;
        }
        let mut h = egui_kittest::Harness::builder().with_size(size).with_max_steps(60).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
        h.run();
        use egui_kittest::kittest::Queryable;
        assert!(h.query_by_label("Stop sharing").is_some(), "the live panel is showing");
        crate::app::panel_check::check_open_panels(&h, &format!("Share, live, at {size:?}"));
        h.state_mut().session.dispatch("share.stop", &json!({})).unwrap();
    }
}

/// A relay that takes a project only from who says `token`; its address.
fn relay_asking_for(token: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("ws://{}/", listener.local_addr().unwrap());
    let wanted: AccessToken = token.parse().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut socket = tungstenite::accept(stream.unwrap()).unwrap();
            let wanted = wanted.clone();
            std::thread::spawn(move || {
                let Ok(Frame::Hello { token, .. }) = Frame::decode(&socket.read().unwrap().into_data()) else { panic!("a hello comes first") };
                let answers = if token.expect("whoever shares says whether they have one") == wanted {
                    Room::new().join_as(0, None, true)
                } else {
                    vec![Out::Close(0, Frame::Refused("this relay needs an access token to share a project".into()))]
                };
                for out in answers.into_iter().flat_map(Out::apart) {
                    let (Out::Send(_, frame) | Out::Close(_, frame)) = out else { continue };
                    socket.send(tungstenite::Message::binary(frame.encode().unwrap())).unwrap();
                }
                while socket.read().is_ok() {}
            });
        }
    });
    address
}

/// A relay that asks for a token says so; typed in the panel, the token shares the project, is
/// kept in the keychain for that relay, and is used the next time without being asked for.
#[test]
fn a_relay_that_asks_for_a_token_gets_the_one_typed_in_the_panel_and_then_the_kept_one() {
    use egui_kittest::kittest::Queryable;
    const TOKEN: &str = "a-word-of-sixteen";
    let relay = relay_asking_for(TOKEN);
    let keys = Arc::new(MemoryStore::default());
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut owner = app_with(&opened, keys.clone());
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share" && apps[0].notice.is_some());
    assert!(owner.notice.as_deref().is_some_and(|notice| notice.contains("needs an access token")), "{:?}", owner.notice);

    let mut h = egui_kittest::Harness::builder()
        .with_size(Vec2::new(1200.0, 800.0))
        .with_max_steps(60)
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
    h.run();
    // The panel stays open with the relay in it, ready for the token.
    let field = h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Access token");
    field.focus();
    h.run();
    h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Access token").type_text(TOKEN);
    h.run();
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Share").last().unwrap().click();
    h.run_steps(3);
    let mut owner = h.into_state();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let account = Account::server("relay", &relay).unwrap();
    assert_eq!(keys.get(&account).unwrap().unwrap().expose(), TOKEN);
    let sharing = owner.sharing.as_ref().unwrap();
    assert!(sharing.panel.token.is_empty());
    assert!(!owner.session.dispatch("share.status", &json!({})).unwrap().to_string().contains(TOKEN));

    owner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
}

#[test]
fn what_isnt_a_token_is_said_and_stays_to_be_put_right() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut app = app(&opened);
    app.sharing.as_mut().unwrap().panel.token = "short".into();
    app.session.dispatch("share.start", &json!({"relay": relay()})).unwrap();
    app.tick_sharing(&egui::Context::default());
    assert!(app.notice.as_deref().is_some_and(|notice| notice.contains("16 to 256") && !notice.contains("short")), "{:?}", app.notice);
    assert_eq!(chip(&app), "Share");
    assert_eq!(app.sharing.as_ref().unwrap().panel.token, "short");
}

#[test]
#[ignore = "manual public-safe capture; SHARE_RENDER_DIR"]
fn share_token_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("SHARE_RENDER_DIR").unwrap());
    let opened = Rc::new(RefCell::new(Vec::new()));
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "share-token-dark.png"), (crate::theme::ThemeKind::Light, "share-token-light.png")] {
        let mut owner = app(&opened);
        owner.theme = theme;
        owner.sharing.as_mut().unwrap().set_relay(Some("ws://relay.example:7342/".into()));
        let mut h = egui_kittest::Harness::builder()
            .wgpu()
            .with_size(Vec2::new(1200.0, 800.0))
            .with_max_steps(60)
            .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
        crate::theme::apply(&h.ctx, theme);
        h.run();
        crate::app::topbar_tests::open_entry(&mut h, "Share");
        for _ in 0..4 {
            h.run();
        }
        h.render().unwrap().save(dir.join(name)).unwrap();
    }
}

/// A Train style card holding a trained Soul ID, recorded as a run records it.
pub(crate) fn with_soul_id(app: &mut NodeCraftApp) {
    let on = app.canvas;
    let card = NodeId::from_bytes([90; 16]);
    let session = &mut app.session;
    session.dispatch("node.create", &json!({"canvas": on, "id": card, "kind": nodecraft_nodes::generation::STYLE_KIND, "pos": {"x": 900, "y": 900}})).unwrap();
    session.dispatch("node.title", &json!({"canvas": on, "id": card, "title": "Mara"})).unwrap();
    let style = nodecraft_media::style::Style {
        provider: "higgsfield".into(),
        trainer: "higgsfield/soul-id/v2".into(),
        family: "soul-2".into(),
        trigger: String::new(),
        weights: "https://api.higgsfield.ai/v1/custom-references/7c9e6679-7425-40de-944b-e07fc1f90ae7".into(),
    };
    let hash = session.import_asset(&nodecraft_media::style::encode(&style).unwrap()).unwrap();
    let asset = nodecraft_types::AssetRef { hash, mime: "application/vnd.nodecraft.style+json; family=soul-2".parse().unwrap(), meta: Default::default() };
    let results = json!([{"node": card, "generation": {"id": nodecraft_types::GenerationId::from_bytes([91; 16]), "outputs": [Value::Media(asset)]}}]);
    session.dispatch("run.record", &json!({"canvas": on, "results": results})).unwrap();
}

#[test]
fn the_share_panel_says_a_projects_soul_ids_work_only_on_the_account_that_trained_them() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut h = egui_kittest::Harness::builder()
        .with_size(Vec2::new(1200.0, 800.0))
        .with_max_steps(60)
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app(&opened));
    h.run();
    use egui_kittest::kittest::Queryable;
    crate::app::topbar_tests::open_entry(&mut h, "Share");
    h.run();
    let note = "This project uses Higgsfield Soul IDs";
    assert!(h.query_by_label_contains(note).is_none(), "no Soul IDs, no note");
    with_soul_id(h.state_mut());
    h.run();
    h.run();
    assert!(h.query_by_label_contains(note).is_some(), "the note follows the document's revision");
}

#[test]
#[ignore = "manual public-safe capture; SOUL180_RENDER_DIR"]
fn soul180_share_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("SOUL180_RENDER_DIR").unwrap());
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut owner = app(&opened);
    with_soul_id(&mut owner);
    let mut h = egui_kittest::Harness::builder()
        .wgpu()
        .with_size(Vec2::new(1200.0, 800.0))
        .with_max_steps(60)
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
    h.run();
    crate::app::topbar_tests::open_entry(&mut h, "Share");
    for _ in 0..4 {
        h.run();
    }
    h.render().unwrap().save(dir.join("soul180-share-panel.png")).unwrap();
}

#[test]
#[ignore = "manual public-safe capture; SHARE698_RENDER_DIR"]
fn share698_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("SHARE698_RENDER_DIR").unwrap());
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let mut owner = app(&opened);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "share698-dark.png"), (crate::theme::ThemeKind::Light, "share698-light.png")] {
        owner.theme = theme;
        let mut shot = egui_kittest::Harness::builder()
            .wgpu()
            .with_size(Vec2::new(1200.0, 800.0))
            .with_max_steps(60)
            .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
        crate::theme::apply(&shot.ctx, theme);
        shot.run();
        shot.render().unwrap().save(dir.join(name)).unwrap();
        owner = shot.into_state();
    }
}

fn people(app: &NodeCraftApp) -> Vec<nodecraft_sync::Person> {
    app.sharing.as_ref().and_then(|sharing| sharing.live.as_ref()).map(|live| live.status.people.clone()).unwrap_or_default()
}

#[test]
fn each_person_sees_where_the_others_are_until_they_leave() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let mut owner = app(&opened);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let note = NodeId::from_bytes([0x6a; 16]);
    text_note(&mut owner, note);
    let mut joiner = app(&opened);
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], note) && chip(apps[1]) == "Live");
    // The owner selects the note: the joiner sees it, under the name the relay gives.
    owner.selection.only(note);
    until(&mut [&mut owner, &mut joiner], |apps| people(apps[1]).first().is_some_and(|person| person.presence.selection == vec![note]));
    let seen = joiner.session.dispatch("share.status", &json!({})).unwrap()["people"].clone();
    assert_eq!(seen, json!([{"peer": seen[0]["peer"], "name": "Owner", "role": "owner", "canvas": owner.canvas, "cursor": null, "selected": 1}]));
    // And the owner sees the joiner, on the canvas it opened.
    let canvas = joiner.canvas;
    until(&mut [&mut owner, &mut joiner], |apps| people(apps[0]).first().is_some_and(|person| person.presence.canvas == Some(canvas)));
    assert_eq!(people(&owner).len(), 1);
    // On a canvas made private, nothing more is said about where the owner is.
    owner.session.dispatch("canvas.set_private", &json!({"canvas": owner.canvas, "private": true})).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| people(apps[1]).first().is_some_and(|person| person.presence == nodecraft_sync::Presence::default()));
    // Once the joiner leaves, it is gone for the owner.
    joiner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| people(apps[0]).is_empty());
}

/// An app that shares its canvas live, for a picture of what other people do on it.
pub(in crate::app) fn shared() -> NodeCraftApp {
    let mut owner = app(&Rc::new(RefCell::new(Vec::new())));
    owner.session.dispatch("share.start", &json!({"relay": relay()})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    owner.sharing.as_mut().unwrap().panel.open = false;
    owner
}

/// Robin points at `at` and has `selection` selected.
pub(in crate::app) fn robin(app: &mut NodeCraftApp, at: [f32; 2], selection: Vec<NodeId>) {
    let presence = nodecraft_sync::Presence { canvas: Some(app.canvas), cursor: Some(at), selection };
    live(app).status.people = vec![nodecraft_sync::Person { peer: 3, name: "Robin".into(), role: Role::Edit, presence, link: None }];
}

/// Live sharing with these people in the room, for a window that never ticks it.
pub(in crate::app) fn crowd(names: &[&str]) -> Sharing {
    let mut owner = app(&Rc::default());
    owner.session.dispatch("share.start", &json!({"relay": relay()})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let person = |(peer, name): (usize, &&str)| nodecraft_sync::Person {
        peer: peer as u64 + 3,
        name: (*name).to_owned(),
        role: Role::Edit,
        presence: Default::default(),
        link: None,
    };
    live(&mut owner).status.people = names.iter().enumerate().map(person).collect();
    owner.sharing.take().unwrap()
}

/// An owner sharing live, seeing a person called Robin pointing at `at` with `note` selected.
fn seen_by_owner(opened: &Rc<RefCell<Vec<String>>>, note: NodeId, at: [f32; 2]) -> NodeCraftApp {
    let mut owner = app(opened);
    owner.session.dispatch("share.start", &json!({"relay": relay()})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    // The panel says who is here once the relay has taken the project in.
    until(&mut [&mut owner], |apps| entered(apps[0]));
    text_note(&mut owner, note);
    let presence = nodecraft_sync::Presence { canvas: Some(owner.canvas), cursor: Some(at), selection: vec![note] };
    // The harness doesn't tick sharing, so nothing reported replaces this.
    live(&mut owner).status.people = vec![nodecraft_sync::Person { peer: 3, name: "Robin".into(), role: Role::Edit, presence, link: None }];
    owner
}

#[test]
fn another_persons_initial_takes_you_to_their_pointer() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let at = [4000.0, -2500.0];
    let owner = seen_by_owner(&opened, NodeId::from_bytes([0x6b; 16]), at);
    let mut h = egui_kittest::Harness::builder()
        .with_size(Vec2::new(1200.0, 800.0))
        .with_max_steps(60)
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
    h.run();
    use egui_kittest::kittest::Queryable;
    // In the bar, and in the panel, which sharing opened.
    let button = egui::accesskit::Role::Button;
    let faces: Vec<Rect> = h.query_all_by_role_and_label(button, "Robin").map(|face| face.rect()).collect();
    let bar = h.state().shell_frame().actions;
    assert!(faces.len() == 2 && faces.iter().filter(|face| bar.contains_rect(**face)).count() == 1, "{faces:?} in {bar:?}");
    for face in 0..faces.len() {
        h.state_mut().view = Default::default();
        h.run();
        h.query_all_by_role_and_label(button, "Robin").nth(face).unwrap().click();
        h.run();
        let app = h.state();
        let centre = app.view.to_screen(app.viewport.min, egui::pos2(at[0], at[1]));
        assert!((centre - app.viewport.center()).length() < 1.0, "{centre:?} isn't the middle of {:?}", app.viewport);
    }
}

/// What another person has selected is outlined whole: the title row is a part of the card.
#[test]
fn another_persons_ring_goes_round_the_whole_card() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let note = NodeId::from_bytes([0x6d; 16]);
    let owner = seen_by_owner(&opened, note, [0.0, 0.0]);
    let mut h = egui_kittest::Harness::builder()
        .with_size(Vec2::new(1200.0, 800.0))
        .with_max_steps(60)
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
    for zoom in [1.0, 0.2] {
        h.state_mut().view.zoom = zoom;
        h.run();
        let app = h.state();
        let t = app.theme.tokens();
        let card = app.view.rect_to_screen(app.viewport.min, app.painted[&note]);
        let rings: Vec<egui::Rect> = h
            .output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(ring) if ring.stroke.width == t.presence_ring && t.presence_colors.contains(&ring.stroke.color) => Some(ring.rect),
                _ => None,
            })
            .collect();
        let [ring] = rings.as_slice() else { panic!("one ring at {zoom}: {rings:?}") };
        let expected = card.expand(t.presence_gap);
        assert!((ring.min - expected.min).length() < 0.5 && (ring.max - expected.max).length() < 0.5, "{ring:?} round {card:?} at {zoom}");
    }
}

#[test]
#[ignore = "manual public-safe capture; PRESENCE120_RENDER_DIR"]
fn presence120_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("PRESENCE120_RENDER_DIR").unwrap());
    let opened = Rc::new(RefCell::new(Vec::new()));
    let note = NodeId::from_bytes([0x6c; 16]);
    let mut owner = seen_by_owner(&opened, note, [0.0, 0.0]);
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "presence120-dark.png"), (crate::theme::ThemeKind::Light, "presence120-light.png")] {
        owner.theme = theme;
        let mut shot = egui_kittest::Harness::builder()
            .wgpu()
            .with_size(Vec2::new(1200.0, 800.0))
            .with_max_steps(60)
            .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
        crate::theme::apply(&shot.ctx, theme);
        shot.run();
        // Robin points just past the note's corner.
        let card = shot.state().painted.get(&note).copied().unwrap();
        let people = &mut live(shot.state_mut()).status.people;
        people[0].presence.cursor = Some([card.max.x + 30.0, card.center().y]);
        shot.run();
        shot.render().unwrap().save(dir.join(name)).unwrap();
        owner = shot.into_state();
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_sharing() {
    use crate::app::appearance::look_tests::save_both;
    let Some(dir) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let opened = Rc::new(RefCell::new(Vec::new()));
    let window = |app: NodeCraftApp, size: Vec2| {
        let builder = egui_kittest::Harness::builder().wgpu().with_size(size).with_pixels_per_point(2.0).with_max_steps(60);
        let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.state_mut().sharing.as_mut().unwrap().panel.open = true;
        h.run_steps(8);
        h
    };
    let mut idle = app(&opened);
    idle.sharing.as_mut().unwrap().panel.relay = "ws://relay.example:7070".into();
    save_both(&mut window(idle, Vec2::new(1000.0, 700.0)), &dir, "share-idle");
    save_both(&mut window(app(&opened), Vec2::new(640.0, 400.0)), &dir, "share-idle-small");
    let owner = seen_by_owner(&opened, NodeId::from_bytes([0x6c; 16]), [0.0, 0.0]);
    let mut h = window(owner, Vec2::new(1000.0, 700.0));
    save_both(&mut h, &dir, "share-live");
    live(h.state_mut()).state = State::Reconnecting { why: "the relay went away".into(), at: Instant::now() + Duration::from_secs(9) };
    save_both(&mut h, &dir, "share-reconnecting");
}

/// Cards in the large project.
const LARGE: usize = 3000;

/// `app`'s project with [`LARGE`] more cards on its canvas, each with a little text.
fn fill(app: &mut NodeCraftApp) {
    let canvas = app.canvas;
    let changes = (0..LARGE)
        .map(|n| {
            let id = NodeId::from_bytes(*blake3::hash(&n.to_le_bytes()).as_bytes().first_chunk::<16>().unwrap());
            let mut node = nodecraft_graph::Node::new(id, "source.text");
            node.params.insert("text".into(), nodecraft_types::Value::Text(format!("Card {n}: a line of words to carry")));
            nodecraft_graph::Change::AddNode { canvas, node }
        })
        .collect();
    app.session.apply_remote(nodecraft_graph::Changeset::new(changes)).unwrap();
}

#[test]
fn a_large_project_comes_in_without_a_frame_over_budget() {
    const FRAME_BUDGET: Duration = Duration::from_millis(25);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let mut owner = app(&opened);
    fill(&mut owner);
    let cards = |app: &NodeCraftApp| app.session.document().canvases().values().map(|canvas| canvas.nodes().len()).sum::<usize>();
    let all = cards(&owner);
    let ctx = egui::Context::default();
    let mut slowest = Duration::ZERO;
    let mut tick = |app: &mut NodeCraftApp| {
        let started = Instant::now();
        app.tick_sharing(&ctx);
        slowest = slowest.max(started.elapsed());
    };
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    let started = Instant::now();
    while chip(&owner) != "Live" {
        assert!(started.elapsed() < Duration::from_secs(60), "never shared: {}", chip(&owner));
        tick(&mut owner);
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut joiner = app(&opened);
    joiner.join_live(&ctx, &link(&owner)).unwrap();
    let started = Instant::now();
    while !(cards(&joiner) == all && chip(&joiner) == "Live") {
        assert!(started.elapsed() < Duration::from_secs(60), "never came: {} of {all} cards, {}", cards(&joiner), chip(&joiner));
        tick(&mut owner);
        tick(&mut joiner);
        std::thread::sleep(Duration::from_millis(2));
    }
    let caught_up = started.elapsed();
    assert_eq!(joiner.session.document(), owner.session.document());

    // The same catch-up as changesets in one frame, as it was before: far over the budget.
    let mut session = nodecraft_engine::session::Session::new(joining(owner.session.document().id()).unwrap()).unwrap();
    let started = Instant::now();
    for set in nodecraft_graph::diff::diff(session.document(), owner.session.document()).unwrap() {
        session.apply_remote(set).unwrap();
    }
    let in_one_frame = started.elapsed();
    assert_eq!(session.document(), owner.session.document());
    eprintln!("slowest frame {slowest:?}; catch-up {caught_up:?}; in one frame {in_one_frame:?}");
    // Each measured frame also copies the document for the worker and drives the transport;
    // the one-frame baseline only diffs and applies. Keep a 25 ms floor for fixed frame costs.
    assert!(
        slowest < FRAME_BUDGET.max(in_one_frame.mul_f64(0.1)),
        "a frame took {slowest:?}, exceeding both the 25 ms frame budget and 10% of the catch-up in one frame ({in_one_frame:?})"
    );
}

/// The desktop reaches a `wss://` relay as it does a `ws://` one (#1067), and an address without
/// its start is a secure one; what a relay carries in the open is said.
#[test]
fn the_desktop_shares_through_wss_and_says_when_a_relay_is_in_the_open() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let ctx = egui::Context::default();
    // Port 9 takes no connections: only the address counts here.
    for (relay, link_start, encrypted) in [
        ("wss://127.0.0.1:9/", "wss://127.0.0.1:9/#", true),
        ("127.0.0.1:9", "ws://127.0.0.1:9#", true),
        ("relay.invalid", "wss://relay.invalid#", true),
        ("ws://relay.invalid", "ws://relay.invalid#", false),
    ] {
        let mut app = app(&opened);
        app.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
        app.tick_sharing(&ctx);
        assert!(link(&app).starts_with(link_start), "{relay}");
        assert_eq!(app.session.dispatch("share.status", &json!({})).unwrap()["encrypted"], encrypted, "{relay}");
    }
    let mut app = app(&opened);
    let link = format!("wss://relay.example/#room={}", "ab".repeat(32));
    app.session.dispatch("share.join", &json!({"link": link})).unwrap();
    app.tick_sharing(&ctx);
    assert_eq!(*opened.borrow(), [link]);
}

#[test]
fn the_share_panel_warns_about_a_relay_in_the_open() {
    use egui_kittest::{Harness, kittest::Queryable};
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut app = app(&opened);
    app.sharing.as_mut().unwrap().panel.open = true;
    let mut h = shots(Harness::builder().with_size(egui::vec2(1100.0, 760.0))).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    let mut warned = |relay: &str| {
        h.state_mut().sharing.as_mut().unwrap().panel.relay = relay.into();
        h.run_steps(3);
        if relay.starts_with("ws://relay") {
            shot(&mut h, "share-relay-in-the-open");
        }
        h.query_by_label_contains("isn't encrypted").is_some()
    };
    assert!(!warned("") && !warned("wss://relay.example") && !warned("relay.example") && !warned("ws://192.168.1.4:7070"));
    assert!(warned("ws://relay.example:7070"));
}

#[test]
fn an_https_page_reaches_wss_or_this_machine() {
    for relay in ["wss://relay.example/", "ws://localhost:7070/", "ws://127.0.0.1:7070/", "ws://[::1]:7070/", "ws://app.localhost/"] {
        assert!(can_reach(relay, true).is_ok(), "{relay}");
    }
    for relay in ["ws://relay.example:7070/", "ws://localhost.example/", "ws://128.0.0.1/"] {
        assert_eq!(can_reach(relay, true).unwrap_err().kind, ErrorKind::Unsupported, "{relay}");
        assert!(can_reach(relay, false).is_ok(), "{relay}");
    }
    assert!(can_reach("wss://relay.example/", false).is_ok());
}

/// A peer's edit that arrives while a background save writes (#367) waits for the save instead
/// of being taken in on the UI thread, which would wait for the disk there: ticks go on, the
/// connection stays, and the edit lands once the save has settled.
#[test]
fn a_peers_edit_waits_for_a_background_save_and_ticks_go_on() {
    #[derive(Default)]
    struct Gate(Mutex<Vec<nodecraft_engine::save_runner::SaveJob>>);
    impl nodecraft_engine::save_runner::SaveRunner for Gate {
        fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
            self.0.lock().unwrap().push(job);
            Ok(())
        }
    }
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let mut owner = {
        let opened = Rc::clone(&opened);
        let mut services = Services::default();
        let open: OpenWindow = Box::new(move |link| {
            opened.borrow_mut().push(link.to_owned());
            Ok(())
        });
        let sharing = NodeCraftApp::register_sharing(&mut services, open, Arc::new(MemoryStore::default())).unwrap();
        let setup = crate::app::storage::StorageSetup { recovery: dir.path().join("session.journal"), locks: None, open: None };
        let (mut app, _, stored) = NodeCraftApp::from_storage_setup(services, Some(setup), "").unwrap();
        assert!(stored);
        app.sharing = Some(sharing);
        app
    };
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut joiner = app(&opened);
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[1]) == "Live" && !apps[1].session.document().canvases().is_empty());

    let gate = Arc::new(Gate::default());
    owner.session.set_save_runner(gate.clone());
    let file = dir.path().join("shared.ncraft");
    assert_eq!(owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap()["saving"], true);
    let note = NodeId::from_bytes([0x71; 16]);
    text_note(&mut joiner, note);
    // With the save's job held, a tick that took the edit in would wait forever.
    let ctx = egui::Context::default();
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(500) {
        owner.tick_sharing(&ctx);
        joiner.tick_sharing(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!holds(&owner, note), "nothing is taken into the state being saved");
    // Live, and possibly "catching up" once the held edit has reached it.
    assert!(chip(&owner).starts_with("Live"), "the connection stays: {}", chip(&owner));
    std::mem::take(&mut *gate.0.lock().unwrap()).into_iter().for_each(nodecraft_engine::save_runner::SaveJob::run);
    assert_eq!(owner.session.poll_file().unwrap().unwrap()["saved"], true);
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[0], note));
}

/// An app that keeps its project in `dir`, and the rooms it shares it in, as the desktop does;
/// `file` is opened in it. What a second one finds there is what a restart would.
fn stored(dir: &std::path::Path, journal: &str, keys: &Arc<MemoryStore>, file: Option<&std::path::Path>) -> NodeCraftApp {
    let mut services = Services::default();
    let open: OpenWindow = Box::new(|_| Ok(()));
    let mut sharing = NodeCraftApp::register_sharing(&mut services, open, Arc::clone(keys) as Arc<dyn SecretStore>).unwrap();
    sharing.keep_rooms_in(dir.join("shared-rooms"));
    let setup = crate::app::storage::StorageSetup { recovery: dir.join(journal), locks: None, open: None };
    let (mut app, _, stored) = NodeCraftApp::from_storage_setup(services, Some(setup), "").unwrap();
    assert!(stored, "{:?}", app.notice);
    app.sharing = Some(sharing);
    if let Some(file) = file {
        app.session.dispatch("file.open", &json!({"location": file.to_str().unwrap(), "discard_dirty": true})).unwrap();
        app.canvas = sheet_view::home_canvas(app.session.document()).unwrap();
    }
    app
}

fn titled(app: &mut NodeCraftApp, id: NodeId, title: &str) {
    let canvas = app.session.document().canvases().values().find(|canvas| canvas.nodes().contains_key(&id)).unwrap().id();
    app.session.dispatch("node.title", &json!({"canvas": canvas, "id": id, "title": title})).unwrap();
}

fn title(app: &NodeCraftApp, id: NodeId) -> String {
    app.session.document().canvases().values().find_map(|canvas| canvas.nodes().get(&id)).unwrap().title.clone()
}

/// Closing the app ends the window, not the room (review item automation-security-i1): opened
/// again, the project goes back into the same room from the Share panel. What changed on both sides
/// meanwhile comes together, the same join link and share links work, and nothing written down
/// lets anyone in.
#[test]
fn a_shared_project_goes_back_into_its_room_after_a_restart() {
    use egui_kittest::{Harness, kittest::Queryable};
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let mut owner = stored(dir.path(), "first", &keys, None);
    assert_eq!(owner.session.dispatch("share.resume", &json!({})).unwrap_err().kind, ErrorKind::NotFound, "never shared");
    let (card, theirs) = (NodeId::from_bytes([0x81; 16]), NodeId::from_bytes([0x82; 16]));
    text_note(&mut owner, card);
    titled(&mut owner, card, "Ours");
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let shared = link(&owner);
    let made = owner.session.dispatch("share.link_create", &json!({"role": "view", "name": "Bo"})).unwrap();
    let mut joiner = app(&Rc::default());
    joiner.join_live(&egui::Context::default(), &shared).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live");
    text_note(&mut joiner, theirs);
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[0], theirs) && chip(apps[0]) == "Live");
    // Saved, and closed at once.
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
    owner.close_sharing();
    owner.close_storage();
    drop(owner);
    titled(&mut joiner, card, "Theirs");
    for kept in std::fs::read_dir(dir.path().join("shared-rooms")).unwrap().flatten() {
        let bytes = std::fs::read(kept.path()).unwrap();
        for secret in [shared.rsplit('=').next().unwrap(), made["key"].as_str().unwrap()] {
            assert!(!bytes.windows(secret.len()).any(|part| part == secret.as_bytes()), "{:?} lets anyone in", kept.path());
        }
    }

    let mut owner = stored(dir.path(), "second", &keys, Some(&file));
    let offline = NodeId::from_bytes([0x83; 16]);
    text_note(&mut owner, offline);
    owner.tick_sharing(&egui::Context::default());
    let status = owner.session.dispatch("share.status", &json!({})).unwrap();
    assert_eq!((&status["state"], &status["resume"]["relay"]), (&json!("off"), &json!(relay)), "{status}");
    owner.sharing.as_mut().unwrap().panel.open = true;
    let mut h =
        shots(Harness::builder().with_size(egui::vec2(1100.0, 760.0)).with_max_steps(60)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), owner);
    h.run_steps(3);
    assert!(h.query_by_label("New room").is_some() && h.query_by_label_contains("Last shared").is_some());
    shot(&mut h, "share-resume");
    h.get_by_label("Resume sharing").click();
    h.run_steps(3);
    let mut owner = h.into_state();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && holds(apps[1], offline) && title(apps[0], card) == "Theirs");
    assert_eq!(link(&owner), shared, "the same room");
    assert!(holds(&owner, theirs) && holds(&owner, offline));
    assert_eq!(title(&joiner, card), "Theirs", "what they changed isn't put back");
    let links = owner.session.dispatch("share.links", &json!({})).unwrap();
    assert_eq!(links["links"][0]["id"], made["id"], "{links}");

    // A new room takes its place.
    owner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    owner.session.dispatch("share.start", &json!({"relay": self::relay()})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    assert_ne!(link(&owner), shared);
}

/// A window that stopped sharing keeps its links for going on. One that another window has revoked since
/// isn't brought back by it.
#[test]
fn a_link_another_window_revoked_is_not_brought_back_by_resuming() {
    let (relay, peers) = relay_peers();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let ctx = egui::Context::default();
    let mut first = stored(dir.path(), "first", &keys, None);
    text_note(&mut first, NodeId::from_bytes([0x91; 16]));
    first.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut first], |apps| chip(apps[0]) == "Live" && entered(apps[0]));
    let mut make = |name: &str| first.session.dispatch("share.link_create", &json!({"role": "edit", "name": name})).unwrap()["id"].clone();
    let (ana, bo) = (make("Ana"), make("Bo"));
    first.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
    until(&mut [&mut first], |apps| chip(apps[0]) == "Live");
    first.session.dispatch("share.stop", &json!({})).unwrap();

    // Once the first has kept the room with the file, a window that opened a copy goes on from it.
    let copy = dir.path().join("copy.ncraft");
    std::fs::copy(&file, &copy).unwrap();
    let started = Instant::now();
    let mut second = (0..)
        .find_map(|n| {
            assert!(started.elapsed() < Duration::from_secs(20), "the room was never kept");
            first.tick_sharing(&ctx);
            let mut second = stored(dir.path(), &format!("second-{n}"), &keys, Some(&copy));
            second.tick_sharing(&ctx);
            std::thread::sleep(Duration::from_millis(20));
            second.sharing.as_ref().unwrap().resumable().is_some_and(|room| room.goes_on).then_some(second)
        })
        .unwrap();
    second.session.dispatch("share.resume", &json!({})).unwrap();
    until(&mut [&mut second], |apps| chip(apps[0]) == "Live" && entered(apps[0]));
    second.session.dispatch("share.link_revoke", &json!({"id": ana})).unwrap();
    until(&mut [&mut second], |_| peers.lock().unwrap().0.links().count() == 1);
    second.close_sharing();
    second.close_storage();
    drop(second);

    first.session.dispatch("share.resume", &json!({})).unwrap();
    until(&mut [&mut first], |apps| chip(apps[0]) == "Live" && entered(apps[0]));
    let listed = first.session.dispatch("share.links", &json!({})).unwrap();
    let ids: Vec<_> = listed["links"].as_array().unwrap().iter().map(|link| link["id"].clone()).collect();
    assert_eq!(ids, [bo]);
}

/// Stop and resume in one window, never saved: what was changed between goes out, and what the
/// others changed isn't put back.
#[test]
fn a_window_that_stopped_sharing_resumes_in_the_same_room() {
    let relay = relay();
    let opened = Rc::default();
    let mut owner = app(&opened);
    let card = NodeId::from_bytes([0x84; 16]);
    text_note(&mut owner, card);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let shared = link(&owner);
    let mut joiner = app(&opened);
    joiner.join_live(&egui::Context::default(), &shared).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live");
    owner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    titled(&mut joiner, card, "Theirs");
    let alone = NodeId::from_bytes([0x85; 16]);
    text_note(&mut owner, alone);
    // A mistyped token doesn't lose the room.
    owner.sharing.as_mut().unwrap().panel.token = "too short".into();
    owner.session.dispatch("share.resume", &json!({})).unwrap();
    owner.tick_sharing(&egui::Context::default());
    assert_eq!(chip(&owner), "Share");
    owner.sharing.as_mut().unwrap().panel.token.clear();
    owner.session.dispatch("share.resume", &json!({})).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && title(apps[0], card) == "Theirs" && holds(apps[1], alone));
    assert_eq!(link(&owner), shared);
    // One room the relay never let it into isn't offered, and the one before it still is.
    owner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    owner.session.dispatch("share.start", &json!({"relay": "ws://127.0.0.1:9"})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Reconnecting…");
    owner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    assert_eq!(owner.session.dispatch("share.status", &json!({})).unwrap()["resume"]["relay"], json!(relay));
}

/// `app` in a window that is asked to close as the desktop's is; its frames never wait on a dialog.
fn window(app: NodeCraftApp) -> egui_kittest::Harness<'static, NodeCraftApp> {
    let builder = shots(egui_kittest::Harness::builder().with_size(egui::vec2(1100.0, 760.0)).with_max_steps(60));
    let mut h = builder.build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            app.keep_copy_close_request(ui.ctx());
            app.show(ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

/// Asks `h`'s window to close; whether it does.
fn closes(h: &mut egui_kittest::Harness<'static, NodeCraftApp>) -> bool {
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    h.step();
    let held = commands(h).contains(&egui::ViewportCommand::CancelClose);
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.clear();
    h.run_steps(2);
    !held
}

fn commands(h: &egui_kittest::Harness<'static, NodeCraftApp>) -> Vec<egui::ViewportCommand> {
    h.output().viewport_output.get(&egui::ViewportId::ROOT).map(|out| out.commands.clone()).unwrap_or_default()
}

/// A project joined from someone else is in the window's memory only: when the sharing ends, and
/// when the window closes, whoever may edit it is asked whether to keep a copy.
#[test]
fn a_joined_project_can_be_kept_when_the_sharing_ends_and_when_the_window_closes() {
    use egui_kittest::kittest::Queryable;
    const ASKED: &str = "Keep a copy of this project?";
    let _serial = super::super::export_tests::EXPORT_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let mut owner = app(&Rc::default());
    let card = NodeId::from_bytes([0x91; 16]);
    text_note(&mut owner, card);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut joiner = app(&Rc::default());
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live");
    let id = joiner.session.document().id();
    let asked = |h: &egui_kittest::Harness<'static, NodeCraftApp>| h.query_all_by_label(ASKED).next().is_some();
    let mut h = window(joiner);
    assert!(!asked(&h), "nothing is asked while it is shared");

    // Closing while it is shared is held; Cancel goes on.
    assert!(!closes(&mut h), "the window would take the project with it");
    crate::app::panel_check::check_answers(&h, "Save a copy…", &["Cancel"], "Close without a copy");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!asked(&h));
    assert_eq!(chip(h.state()), "Live");

    // The sharing ends: it asks, and Not now leaves the project here.
    h.state_mut().session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [h.state_mut()], |apps| chip(apps[0]) == "Share");
    h.run_steps(3);
    assert!(asked(&h));
    shot(&mut h, "keep-a-copy");
    h.get_by_label("Not now").click();
    h.run_steps(3);
    assert!(!asked(&h) && holds(h.state(), card));

    // Closing asks again. A cancelled save dialog keeps the window.
    assert!(!closes(&mut h));
    shot(&mut h, "keep-a-copy-closing");
    h.get_by_label("Save a copy…").click();
    h.run_steps(2);
    super::super::export_tests::finish(&mut h);
    assert!(!commands(&h).contains(&egui::ViewportCommand::Close), "nothing was saved");
    assert!(!closes(&mut h));
    // Saved, the window closes by itself, and what it saved is the project.
    let path = dir.path().join("kept.ncraft");
    h.state_mut().exports.answer = Some(path.clone());
    h.get_by_label("Save a copy…").click();
    let started = Instant::now();
    let mut closed = false;
    while !closed {
        assert!(started.elapsed() < Duration::from_secs(10), "never saved: {:?}", h.state().notice);
        h.step();
        closed = commands(&h).contains(&egui::ViewportCommand::Close);
        std::thread::sleep(Duration::from_millis(2));
    }
    let kept = nodecraft_format::decode(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(kept.project.id(), id);
    assert!(kept.project.canvases().values().any(|canvas| canvas.nodes().contains_key(&card)));
    assert!(closes(&mut h), "it is kept");
}

/// The File menu saves a copy at any time. Once saved, closing asks only after another change.
#[test]
fn the_file_menu_saves_a_copy_of_a_joined_project() {
    use egui_kittest::kittest::Queryable;
    let _serial = super::super::export_tests::EXPORT_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kept.ncraft");
    let mut owner = app(&Rc::default());
    let card = NodeId::from_bytes([0x92; 16]);
    text_note(&mut owner, card);
    owner.session.dispatch("share.start", &json!({"relay": relay()})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut joiner = app(&Rc::default());
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live");
    let mut h = window(joiner);
    h.state_mut().exports.answer = Some(path.clone());
    super::super::topbar_tests::reveal(&mut h, "Save a copy…");
    shot(&mut h, "file-menu-joined");
    h.get_by_label("Save a copy…").click();
    h.run_steps(2);
    super::super::export_tests::finish(&mut h);
    assert_eq!(h.state().notice.as_deref(), Some("Saved a copy as kept.ncraft."));
    assert!(path.exists());
    assert!(closes(&mut h));
    text_note(h.state_mut(), NodeId::from_bytes([0x93; 16]));
    assert!(!closes(&mut h), "it changed since the copy");
}

/// What was typed in a custom shader's editor and not applied is in this window only and no copy
/// has it: the question before closing says so, and so does the notice once a copy is saved.
#[test]
fn a_copy_says_that_unapplied_shader_changes_arent_in_it() {
    use egui_kittest::kittest::Queryable;
    const LACKS: &str = "The unapplied changes to a custom shader aren't in the copy.";
    let _serial = super::super::export_tests::EXPORT_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut joined = app(&Rc::default());
    joined.keep_copy.joined();
    let shader = NodeId::from_bytes([0x94; 16]);
    let card = json!({"canvas": joined.canvas, "id": shader, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 0, "y": 0}});
    joined.session.dispatch("node.create", &card).unwrap();
    let mut h = window(joined);
    assert!(!closes(&mut h));
    assert!(h.query_by_label(LACKS).is_none(), "nothing was typed");
    h.get_by_label("Cancel").click();
    h.run_steps(3);

    h.state_mut().open_shader_editor(shader);
    h.state_mut().shader_editor.as_mut().unwrap().draft.source.push_str("// more");
    h.state_mut().put_shader_aside();
    assert!(!closes(&mut h));
    h.get_by_label(LACKS);
    h.get_by_label("Cancel").click();
    h.run_steps(3);

    h.state_mut().exports.answer = Some(dir.path().join("kept.ncraft"));
    h.state_mut().start_save_copy();
    h.run_steps(2);
    super::super::export_tests::finish(&mut h);
    assert_eq!(h.state().notice.clone(), Some(format!("Saved a copy as kept.ncraft. {LACKS}")));
}

/// A link that only lets its holder look doesn't let them keep the project: they aren't asked,
/// and the command stays refused once the sharing has ended.
#[test]
fn who_may_only_view_a_project_isnt_asked_to_keep_it() {
    let mut owner = app(&Rc::default());
    let card = NodeId::from_bytes([0x94; 16]);
    text_note(&mut owner, card);
    let mut h = window(owner);
    h.state_mut().keep_copy.joined();
    h.state_mut().session.set_access(Access::left(Role::View));
    h.state_mut().sharing_left(0);
    h.run_steps(2);
    assert!(egui_kittest::kittest::Queryable::query_all_by_label(&h, "Keep a copy of this project?").next().is_none());
    assert!(closes(&mut h));
    let copy = json!({"path": std::env::temp_dir().join("never.ncraft")});
    assert_eq!(h.state_mut().session.dispatch("file.save_copy", &copy).unwrap_err().kind, ErrorKind::Forbidden);
}

#[test]
fn how_long_ago_a_project_was_shared_is_said_in_words() {
    for (then, said) in [(1000, "just now"), (940, "1 minute ago"), (0, "16 minutes ago")] {
        assert_eq!(resume::ago(then, 1000), said);
    }
    assert_eq!((resume::ago(0, 7200), resume::ago(0, 90_000), resume::ago(9, 3)), ("2 hours ago".into(), "1 day ago".into(), "just now".into()));
}

/// What is kept of the room of the project open in `app` goes with the file it was last saved as.
fn goes_on(app: &NodeCraftApp, dir: &std::path::Path) -> bool {
    let rooms = nodecraft_engine::collab::Rooms::new(dir.join("shared-rooms"));
    rooms.find(app.session.document().id(), app.session.saved_file()).is_some_and(|room| room.goes_on)
}

/// `app` can't go back into the room its project was last shared in, and says so.
fn not_resumed(app: &mut NodeCraftApp) {
    app.tick_sharing(&egui::Context::default());
    let status = app.session.dispatch("share.status", &json!({})).unwrap();
    assert!(status["resume"].is_null() && status["last_room"]["relay"].is_string(), "{status}");
    let refused = app.session.dispatch("share.resume", &json!({})).unwrap_err();
    assert!(refused.kind == ErrorKind::Conflict && refused.message.contains("new room"), "{refused:?}");
    app.tick_sharing(&egui::Context::default());
    assert_eq!(chip(app), "Share");
}

/// What was agreed with the room is kept as of a save, so only that file goes on from it. A
/// project recovered after a crash holds what others did since, and an older copy lacks it: taken
/// for changes made here, it would undo theirs. Neither is resumed; the saved file is.
#[test]
fn a_recovered_project_or_an_older_copy_isnt_resumed_over_what_others_did() {
    use egui_kittest::{Harness, kittest::Queryable};
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let (file, older) = (dir.path().join("shared.ncraft"), dir.path().join("older.ncraft"));
    let mut owner = stored(dir.path(), "first", &keys, None);
    let (card, theirs) = (NodeId::from_bytes([0xa1; 16]), NodeId::from_bytes([0xa2; 16]));
    text_note(&mut owner, card);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut joiner = app(&Rc::default());
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live");
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    let kept = || {
        let files = std::fs::read_dir(dir.path().join("shared-rooms")).unwrap().map(|file| file.unwrap().path());
        files.map(|file| (std::fs::read(&file).unwrap(), file)).collect::<std::collections::BTreeSet<_>>()
    };
    let saved = kept();
    std::fs::copy(&file, &older).unwrap();
    // Theirs comes in and isn't saved here; then the app is killed, and they go on.
    text_note(&mut joiner, theirs);
    titled(&mut joiner, card, "Before");
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[0], theirs) && title(apps[0], card) == "Before");
    let project = owner.session.document().clone();
    let location = owner.session.file_status().location;
    // Coming in isn't saving: what is kept still goes with the file, which lacks it.
    let live = owner.sharing.as_mut().unwrap().live.take().unwrap();
    live.worker.finish().unwrap().wait(Instant::now() + Duration::from_secs(10)).unwrap();
    assert!(kept() == saved, "what was agreed is kept only as of a save");
    drop(owner);
    titled(&mut joiner, card, "After");
    joiner.session.dispatch("node.remove", &json!({"canvas": joiner.canvas, "id": theirs})).unwrap();

    let mut recovered = stored(dir.path(), "second", &keys, None);
    recovered.session.recover(nodecraft_format::Snapshot { project, assets: Default::default(), epoch: 0 }, location).unwrap();
    not_resumed(&mut recovered);
    recovered.sharing.as_mut().unwrap().panel.open = true;
    let mut h =
        shots(Harness::builder().with_size(egui::vec2(1100.0, 760.0)).with_max_steps(60)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), recovered);
    h.run_steps(3);
    assert!(h.query_by_label("New room").is_some() && h.query_by_label("Resume sharing").is_none());
    assert!(h.query_by_label_contains("open the file you last saved").is_some());
    shot(&mut h, "share-not-resumed");
    drop(h);

    // The file it was saved as goes back, and nothing they did is undone.
    let mut owner = stored(dir.path(), "third", &keys, Some(&file));
    owner.tick_sharing(&egui::Context::default());
    owner.session.dispatch("share.resume", &json!({})).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && title(apps[0], card) == "After");
    assert!(!holds(&owner, theirs) && !holds(&joiner, theirs) && title(&joiner, card) == "After");
    let later = NodeId::from_bytes([0xa3; 16]);
    text_note(&mut joiner, later);
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[0], later));
    owner.session.dispatch("file.save", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    drop(owner);

    // The copy made before is of the same project, without what came since.
    let mut copy = stored(dir.path(), "fourth", &keys, Some(&older));
    assert!(!holds(&copy, later));
    not_resumed(&mut copy);
    // Saved again, it still isn't the file that goes on.
    copy.session.dispatch("file.save", &json!({})).unwrap();
    not_resumed(&mut copy);
    drop(copy);
    let mut owner = stored(dir.path(), "fifth", &keys, Some(&file));
    owner.tick_sharing(&egui::Context::default());
    assert!(owner.session.dispatch("share.status", &json!({})).unwrap()["resume"].is_object());
}

/// Saved while it isn't shared, in the window that shared it and in one opened later, the project
/// goes on from what was agreed all the same.
#[test]
fn a_project_changed_and_saved_while_not_shared_is_resumed() {
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let mut owner = stored(dir.path(), "first", &keys, None);
    let card = NodeId::from_bytes([0xb1; 16]);
    text_note(&mut owner, card);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let shared = link(&owner);
    let mut joiner = app(&Rc::default());
    joiner.join_live(&egui::Context::default(), &shared).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live");
    owner.session.dispatch("share.stop", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Share");
    // The first save keeps what was agreed; the next only which file goes on from it, at a frame
    // or at the close.
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    let added: Vec<NodeId> = (0..3).map(|n| NodeId::from_bytes([0xb2 + n; 16])).collect();
    text_note(&mut owner, added[0]);
    owner.session.dispatch("file.save", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    text_note(&mut owner, added[1]);
    owner.session.dispatch("file.save", &json!({})).unwrap();
    owner.close_sharing();
    assert!(goes_on(&owner, dir.path()));
    owner.close_storage();
    drop(owner);

    let mut owner = stored(dir.path(), "second", &keys, Some(&file));
    owner.tick_sharing(&egui::Context::default());
    text_note(&mut owner, added[2]);
    owner.session.dispatch("file.save", &json!({})).unwrap();
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    titled(&mut joiner, card, "Theirs");
    owner.session.dispatch("share.resume", &json!({})).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && title(apps[0], card) == "Theirs" && added.iter().all(|id| holds(apps[1], *id)));
    assert_eq!(link(&owner), shared);
}

/// Going back right after a save waits until what is kept names that save. Read before, it named
/// the one before, and going back was refused as from another copy.
#[test]
fn going_back_right_after_a_save_waits_until_it_is_kept() {
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let [card, added] = [0xea, 0xeb].map(|n| NodeId::from_bytes([n; 16]));
    let (mut owner, mut joiner, held) = owner_and_joiner(dir.path(), &keys, &relay, card);
    let shared = link(&owner);
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap();
    held.write();
    owner.session.finish_file().unwrap().unwrap();
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    drop(owner);

    let ctx = egui::Context::default();
    let mut owner = stored(dir.path(), "second", &keys, Some(&file));
    owner.tick_sharing(&ctx);
    // A slow disk: what is written next waits.
    let (on, slow) = std::sync::mpsc::channel::<()>();
    owner.sharing.as_mut().unwrap().disk.write(move || {
        let _ = slow.recv();
        Ok(())
    });
    text_note(&mut owner, added);
    owner.session.dispatch("file.save", &json!({})).unwrap();
    owner.tick_sharing(&ctx);
    owner.session.dispatch("share.resume", &json!({})).unwrap();
    for _ in 0..20 {
        owner.tick_sharing(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(chip(&owner), "Connecting…");
    drop(on);
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && holds(apps[1], added));
    assert_eq!(link(&owner), shared);
}

/// Quitting waits for a save still writing; the room is kept with the file that makes.
#[test]
fn a_save_that_ends_as_the_app_quits_is_kept_with_its_room() {
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let mut owner = stored(dir.path(), "first", &keys, None);
    text_note(&mut owner, NodeId::from_bytes([0xc1; 16]));
    owner.session.dispatch("share.start", &json!({"relay": relay()})).unwrap();
    // A room is kept only once the relay has taken the project into it.
    until(&mut [&mut owner], |apps| apps[0].sharing.as_ref().unwrap().live.as_ref().is_some_and(|live| live.entered));
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap();
    owner.finish_native_exit_with(|_| nodecraft_engine::action_exec::CaptureShutdown { remaining: 0, panicked: 0 });
    assert!(goes_on(&owner, dir.path()));
}

/// While the connection is away the relay hasn't said again what a link lets its holder do: when
/// the sharing ends then, a viewer still may not keep a copy, and an editor may.
#[test]
fn who_may_keep_a_copy_is_remembered_while_reconnecting() {
    for (role, may) in [("view", false), ("edit", true)] {
        let hush = Arc::new(AtomicBool::new(false));
        let (relay, peers) = relay_that(0, Arc::clone(&hush));
        let mut owner = app(&Rc::default());
        let card = NodeId::from_bytes([0xd1; 16]);
        text_note(&mut owner, card);
        owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
        until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
        let made = owner.session.dispatch("share.link_create", &json!({"role": role, "name": "Bo"})).unwrap();
        let link = format!("{}#link={}", link(&owner).split('#').next().unwrap(), made["key"].as_str().unwrap());
        // The link lets someone in once the relay has heard of it.
        until(&mut [&mut owner], |_| peers.lock().unwrap().0.links().count() == 1);
        let mut joiner = app(&Rc::default());
        joiner.join_live(&egui::Context::default(), &link).unwrap();
        until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live");
        // The connection drops; the next has said its hello and not heard back.
        hush.store(true, Ordering::SeqCst);
        until(&mut [&mut joiner], |apps| {
            let live = apps[0].sharing.as_ref().unwrap().live.as_ref().unwrap();
            matches!(live.state, State::Reconnecting { .. }) && live.status.role.is_none()
        });
        joiner.session.dispatch("share.stop", &json!({})).unwrap();
        let ctx = egui::Context::default();
        joiner.tick_sharing(&ctx);
        assert_eq!(chip(&joiner), "Share");
        assert_eq!(joiner.session.access().copies().is_ok(), may, "{role}");
        assert_eq!(joiner.session.access().role, Role::Owner, "what is here is theirs to change");
    }
}

/// Holds background saves until told to write, as a slow disk would.
#[derive(Default)]
struct Held(Mutex<Vec<nodecraft_engine::save_runner::SaveJob>>);

impl nodecraft_engine::save_runner::SaveRunner for Held {
    fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}

impl Held {
    fn write(&self) {
        std::mem::take(&mut *self.0.lock().unwrap()).into_iter().for_each(nodecraft_engine::save_runner::SaveJob::run);
    }
}

/// An owner sharing `card`, kept in `dir`, whose background saves wait for [`Held::write`], and
/// who joined; both have it.
fn owner_and_joiner(dir: &std::path::Path, keys: &Arc<MemoryStore>, relay: &str, card: NodeId) -> (NodeCraftApp, NodeCraftApp, Arc<Held>) {
    let mut owner = stored(dir, "first", keys, None);
    let held = Arc::new(Held::default());
    owner.session.set_save_runner(held.clone());
    text_note(&mut owner, card);
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut joiner = app(&Rc::default());
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[1], card) && chip(apps[1]) == "Live" && chip(apps[0]) == "Live");
    (owner, joiner, held)
}

/// Ticks both until a change of the joiner's is on its way into `owner`: the worker has it, and
/// what it makes of it hasn't been taken.
fn until_on_its_way(owner: &mut NodeCraftApp, joiner: &mut NodeCraftApp, theirs: NodeId) {
    let ctx = egui::Context::default();
    // Quiet first, so that the next turn is the one with their change.
    let mut quiet = Instant::now();
    while quiet.elapsed() < Duration::from_millis(200) {
        owner.tick_sharing(&ctx);
        joiner.tick_sharing(&ctx);
        if live(owner).in_flight || live(joiner).in_flight {
            quiet = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    text_note(joiner, theirs);
    let started = Instant::now();
    while !live(owner).in_flight {
        assert!(started.elapsed() < Duration::from_secs(10), "their change never came");
        owner.tick_sharing(&ctx);
        joiner.tick_sharing(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!holds(owner, theirs));
}

/// A save made while someone else is editing is kept with its room all the same. Their change, on
/// its way when the save starts, used to be taken in first, and the file just saved then no longer
/// counted as the one open here: after a crash it was refused as another copy.
#[test]
fn a_save_made_while_others_are_editing_goes_back_into_its_room() {
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let [card, theirs, later] = [0xe1, 0xe2, 0xe3].map(|n| NodeId::from_bytes([n; 16]));
    let (mut owner, mut joiner, held) = owner_and_joiner(dir.path(), &keys, &relay, card);
    let shared = link(&owner);
    until_on_its_way(&mut owner, &mut joiner, theirs);
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap();
    let ctx = egui::Context::default();
    owner.tick_sharing(&ctx);
    // Time for what the worker makes of their change to wait here.
    std::thread::sleep(Duration::from_millis(200));
    held.write();
    assert_eq!(owner.session.poll_file().unwrap().unwrap()["saved"], true);
    owner.tick_sharing(&ctx);
    assert!(holds(&owner, theirs) && owner.session.file_status().dirty, "taken in in the first frame after the save");
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    // Killed; they go on, and undo and change what was there at the save.
    drop(owner);
    joiner.session.dispatch("node.remove", &json!({"canvas": joiner.canvas, "id": theirs})).unwrap();
    titled(&mut joiner, card, "After");
    text_note(&mut joiner, later);

    let mut owner = stored(dir.path(), "second", &keys, Some(&file));
    assert!(!holds(&owner, theirs));
    owner.tick_sharing(&ctx);
    owner.session.dispatch("share.resume", &json!({})).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && holds(apps[0], later) && title(apps[0], card) == "After");
    assert_eq!(link(&owner), shared);
    assert!(!holds(&owner, theirs) && !holds(&joiner, theirs) && title(&joiner, card) == "After", "nothing they did is undone");
}

/// The same with changes made here just before the save and right after it. The record names what
/// was saved, not less: what went out before the save isn't sent again over what others made of it.
#[test]
fn a_save_between_changes_made_here_is_kept_as_it_was_saved() {
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let [card, theirs, after] = [0xe4, 0xe5, 0xe6].map(|n| NodeId::from_bytes([n; 16]));
    let (mut owner, mut joiner, held) = owner_and_joiner(dir.path(), &keys, &relay, card);
    until_on_its_way(&mut owner, &mut joiner, theirs);
    titled(&mut owner, card, "Saved");
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap();
    let ctx = egui::Context::default();
    owner.tick_sharing(&ctx);
    held.write();
    // Settles the save, before a frame could see it done.
    text_note(&mut owner, after);
    assert!(owner.session.file_status().dirty);
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    until(&mut [&mut owner, &mut joiner], |apps| holds(apps[0], theirs) && holds(apps[1], after) && title(apps[1], card) == "Saved");
    drop(owner);
    titled(&mut joiner, card, "After");

    let mut owner = stored(dir.path(), "second", &keys, Some(&file));
    assert!(title(&owner, card) == "Saved" && !holds(&owner, after));
    owner.tick_sharing(&ctx);
    owner.session.dispatch("share.resume", &json!({})).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && holds(apps[0], after) && holds(apps[0], theirs));
    until(&mut [&mut owner, &mut joiner], |apps| title(apps[0], card) == "After");
    assert_eq!(title(&joiner, card), "After", "what they made of it isn't put back");
}

/// A keychain that asks the person first, and waits for the answer while `asking` is held.
struct Asking {
    keys: Arc<MemoryStore>,
    asking: Mutex<()>,
}

impl SecretStore for Asking {
    fn get(&self, account: &Account) -> Result<Option<Secret>, nodecraft_engine::secrets::SecretError> {
        let _answered = self.asking.lock().unwrap();
        self.keys.get(account)
    }
    fn set(&self, account: &Account, secret: &Secret) -> Result<(), nodecraft_engine::secrets::SecretError> {
        self.keys.set(account, secret)
    }
    fn delete(&self, account: &Account) -> Result<bool, nodecraft_engine::secrets::SecretError> {
        self.keys.delete(account)
    }
}

/// Going back into the room is asked for while a save is still writing, which ends before the
/// keychain has given the room's key. The file on disk was then another one than the room was asked
/// for with, and going back was refused as from another copy. Closing instead keeps the room with
/// what was saved.
#[test]
fn a_save_that_ends_while_the_room_is_being_opened_doesnt_stop_going_back() {
    let relay = relay();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryStore::default());
    let file = dir.path().join("shared.ncraft");
    let [card, first, second] = [0xe7, 0xe8, 0xe9].map(|n| NodeId::from_bytes([n; 16]));
    let (mut owner, mut joiner, held) = owner_and_joiner(dir.path(), &keys, &relay, card);
    let shared = link(&owner);
    owner.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap();
    held.write();
    owner.session.finish_file().unwrap().unwrap();
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
    drop(owner);

    let ctx = egui::Context::default();
    let asking = Arc::new(Asking { keys: Arc::clone(&keys), asking: Mutex::default() });
    let opening = |journal: &str, added: NodeId| {
        let mut owner = stored(dir.path(), journal, &keys, Some(&file));
        owner.sharing.as_mut().unwrap().keys = asking.clone();
        let held = Arc::new(Held::default());
        owner.session.set_save_runner(held.clone());
        owner.tick_sharing(&ctx);
        text_note(&mut owner, added);
        owner.session.dispatch("file.save", &json!({"background": true})).unwrap();
        owner.session.dispatch("share.resume", &json!({})).unwrap();
        owner.tick_sharing(&ctx);
        held.write();
        assert_eq!(owner.session.poll_file().unwrap().unwrap()["saved"], true);
        for _ in 0..20 {
            owner.tick_sharing(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(chip(&owner), "Connecting…");
        owner
    };
    let unanswered = asking.asking.lock().unwrap();
    let mut owner = opening("second", first);
    owner.close_sharing();
    // The close asked for it and waits a moment for it only, which a busy disk may take longer than.
    let closed = Instant::now();
    while !goes_on(&owner, dir.path()) {
        assert!(closed.elapsed() < Duration::from_secs(20), "what was saved is kept with the room at the close");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(owner);
    let mut owner = opening("third", second);
    drop(unanswered);
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[0]) == "Live" && holds(apps[1], first) && holds(apps[1], second));
    assert_eq!(link(&owner), shared);
    until(&mut [&mut owner], |apps| goes_on(apps[0], dir.path()));
}

/// A new project ends live sharing (#1226): that is said before, the others keep theirs, nothing of
/// the new one reaches them, and it is the person's own whatever the link let them do.
#[test]
fn a_new_project_says_it_ends_live_sharing_and_sends_nothing() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let relay = relay();
    let mut owner = app(&opened);
    owner.session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live");
    let mut joiner = app(&opened);
    joiner.join_live(&egui::Context::default(), &link(&owner)).unwrap();
    until(&mut [&mut owner, &mut joiner], |apps| chip(apps[1]) == "Live" && apps[0].session.document() == apps[1].session.document());
    let shared = joiner.session.document().clone();
    let full = |app: &mut NodeCraftApp| app.session.swap_resource::<nodecraft_engine::canvas_cmds::SharedLive>(None).is_some();
    assert!(full(&mut owner) && full(&mut joiner), "canvases know the project is shared");

    let before = owner.before_new(false);
    assert!(before.asks() && before.shared == Some(true));
    assert_eq!(joiner.before_new(false).shared, Some(false));
    owner.session.set_access(Access::new(Role::View, None).unwrap());
    assert!(owner.start_new_project(true), "{:?}", owner.notice);
    assert_eq!(chip(&owner), "Share");
    assert!(owner.notice.as_deref().is_some_and(|notice| notice.contains("Live sharing stopped")), "{:?}", owner.notice);
    assert_ne!(owner.session.document().id(), shared.id());
    owner.session.dispatch("canvas.create", &json!({"canvas": CanvasId::from_bytes([0x61; 16])})).expect("the new project is the person's own");
    for _ in 0..20 {
        owner.tick_sharing(&egui::Context::default());
        joiner.tick_sharing(&egui::Context::default());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(joiner.session.document(), &shared);
    assert!(!full(&mut owner));
}

mod panel;

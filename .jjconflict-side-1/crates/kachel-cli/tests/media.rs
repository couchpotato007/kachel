//! The media players of the session on a private bus (ADR 0104, #273). Each test starts a program of `kachel/media`
//! with `kachel run --real dbus` on a `dbus-daemon` of its own. The players are offered by the test with zbus, the way
//! a player offers MPRIS: a connection that owns `org.mpris.MediaPlayer2.NAME`. The program serves a control object
//! (`Describe`, `Toggle`, `Next`, `Previous`, `Seek`) that the tests use to see the players and to act as the user
//! does.

mod common;

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use common::bus::{run_streaming_mode, PrivateBus, Running};
use common::player::{Player, State};
use zbus::Connection;

const CONTROL: &str = "org.example.MediaControl";
const CONTROL_PATH: &str = "/org/example/Control";

/// The most a wait of a test takes on the real clock: a player that does not show by then has failed.
const LIMIT: Duration = Duration::from_secs(5);

/// The program. Its placeholder `EDITION` is in the answer of `Describe`, so that a reload is seen. The players are
/// "ID|NAME|PLAYBACK|TITLE|ARTIST|ALBUM|LENGTH|POSITION|TOGGLE|NEXT|PREVIOUS|SEEK" each, joined with ";" after
/// `players=`.
const PROGRAM: &str = r#"import "kachel/dbus"
import "kachel/media"
BAR_IMPORT
import "std/array"
import "std/option"
import "std/str"

fn playback_name(p: media.Playback): string
  match p
    media.Playing => "playing"
    media.Paused => "paused"
    media.Stopped => "stopped"
  end
end

fn length_text(p: media.Player): string
  match p.length
    Some(d) => "{float(d)}"
    None => "none"
  end
end

fn position_text(id: string): string
  match media.position(id)
    Some(d) => "{float(d)}"
    None => "none"
  end
end

fn current_id(): string
  match media.current()
    Some(p) => p.id
    None => "none"
  end
end

--- The cover of a player as the program sees it: "picture" or "none" (#274).
fn cover_text(id: string): string
  match media.cover(id)
    Some(_) => "picture"
    None => "none"
  end
end

fn summary(): string
  let items = array.map(media.players(), fn(p)
    "{p.id}|{p.name}|{playback_name(p.playback)}|{p.title}|{p.artist}|{p.album}|{length_text(p)}|"
      .. "{position_text(p.id)}|{p.can_toggle}|{p.can_next}|{p.can_previous}|{p.can_seek}|{cover_text(p.id)}"
  end)
  "edition=EDITION current=" .. current_id() .. " players=" .. str.join(items, ";")
end

fn word(call: dbus.Call, i: int): string
  option.unwrap_or(option.and_then(array.get(call.args, i), fn(v) dbus.as_string(v) end), "")
end

fn number(call: dbus.Call, i: int): int
  option.unwrap_or(option.and_then(array.get(call.args, i), fn(v) dbus.as_int(v) end), 0)
end

fn describe_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  Ok([dbus.Str(summary())])
end

fn toggle_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  media.toggle(word(call, 0))
  Ok([])
end

fn next_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  media.next(word(call, 0))
  Ok([])
end

fn previous_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  media.previous(word(call, 0))
  Ok([])
end

fn seek_call(call: dbus.Call): Result[[dbus.Value], dbus.Error]
  media.seek(word(call, 0), ms(number(call, 1) / 1000))
  Ok([])
end

pub fn main()
  BAR_CALL
  dbus.own("org.example.MediaControl")
  media.start()
  dbus.serve("/org/example/Control", {name = "org.example.MediaControl", methods = [
      {name = "Describe", takes = [], gives = [("text", "s")], handle = describe_call},
      {name = "Toggle", takes = [("id", "s")], gives = [], handle = toggle_call},
      {name = "Next", takes = [("id", "s")], gives = [], handle = next_call},
      {name = "Previous", takes = [("id", "s")], gives = [], handle = previous_call},
      {name = "Seek", takes = [("id", "s"), ("us", "x")], gives = [], handle = seek_call}],
    properties = [], signals = []})
end
"#;

/// The bar of the program: a reload is seen only in a run with a surface, so the headless run has one.
const BAR_IMPORT: &str = "import \"kachel/shell\"";
const BAR_CALL: &str =
    "shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 40px}, Column {Text {text = \"bar\"}})";

/// The program of an edition.
fn program(edition: u32) -> String {
    PROGRAM.replace("EDITION", &edition.to_string()).replace("BAR_IMPORT", BAR_IMPORT).replace("BAR_CALL", BAR_CALL)
}

/// A directory of a test with its own name; the pid makes it unique to this run.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("media_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory is made");
    dir
}

/// A connection of the test to the private bus.
fn bus_client(address: &str) -> Connection {
    zbus::block_on(async { zbus::connection::Builder::address(address).build().await.expect("the test connects") })
}

/// Starts the program on `bus` and waits until its control answers. Returns the program, the test's connection to the
/// control and the directory of the program.
fn media(bus: &PrivateBus, name: &str, edition: u32, mode: &str) -> (Running, Connection, PathBuf) {
    let dir = scratch(&format!("{name}_{mode}"));
    fs::write(dir.join("main.kl"), program(edition)).expect("the program is written");
    let (running, _lines) = run_streaming_mode(&dir, &bus.address, common::NO_BUS, mode, &["--headless"]);
    let client = bus_client(&bus.address);
    wait_within("the program answers its control", || describe_of(&client).is_some());
    (running, client, dir)
}

fn describe_of(client: &Connection) -> Option<String> {
    let reply = zbus::block_on(client.call_method(Some(CONTROL), CONTROL_PATH, Some(CONTROL), "Describe", &())).ok()?;
    let (text,): (String,) = reply.body().deserialize().ok()?;
    Some(text)
}

/// The answer of `Describe`, which must come.
fn describe(client: &Connection) -> String {
    describe_of(client).expect("Describe answers")
}

/// The call of an action of the control, with its arguments.
fn act<B: serde::Serialize + zbus::zvariant::DynamicType>(client: &Connection, method: &str, body: &B) {
    zbus::block_on(client.call_method(Some(CONTROL), CONTROL_PATH, Some(CONTROL), method, body))
        .expect("the action is answered");
}

/// Polls `condition` until it holds, for at most `LIMIT`. Panics with `what` when the time is up.
fn wait_within(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen within {LIMIT:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Sleeps until the time of the wall clock, in ms within a 500 ms cell, is between `from` and `to`.
fn wait_for_phase(from: u128, to: u128) {
    let deadline = Instant::now() + LIMIT;
    loop {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_millis();
        if (from..to).contains(&(ms % 500)) {
            return;
        }
        assert!(Instant::now() < deadline, "the phase of the clock did not come");
        thread::sleep(Duration::from_millis(1));
    }
}

/// The current player of an answer of `Describe`: its id, or "none".
fn current_of(text: &str) -> String {
    let rest = text.split_once("current=").map_or("", |(_, rest)| rest);
    rest.split_once(' ').map_or(rest, |(id, _)| id).to_string()
}

/// The fields of each player of an answer of `Describe`.
fn players_of(text: &str) -> Vec<Vec<String>> {
    let list = text.split_once("players=").map_or("", |(_, rest)| rest);
    list.split(';').filter(|p| !p.is_empty()).map(|p| p.split('|').map(str::to_string).collect()).collect()
}

/// The field `index` of the player `id` of an answer of `Describe`, "" when the player is not listed.
fn field_of(text: &str, id: &str, index: usize) -> String {
    players_of(text).into_iter().find(|p| p[0] == id).map_or(String::new(), |p| p[index].clone())
}

fn id_of(name: &str) -> String {
    format!("org.mpris.MediaPlayer2.{name}")
}

#[test]
fn two_players_are_listed_with_their_identity_and_their_tracks() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "two", 1, backend);
        let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha Player"));
        let mut paused = State::playing("Beta");
        paused.playback = "Paused".to_string();
        let beta = Player::offer(&bus.address, "beta", paused);
        wait_within("both players are listed", || players_of(&describe(&client)).len() == 2);
        let text = describe(&client);
        // The name is the identity; the title, artist and album are the texts of the track; the length is in ms.
        assert_eq!(field_of(&text, &id_of("alpha"), 1), "Alpha Player", "{text}");
        assert_eq!(field_of(&text, &id_of("alpha"), 2), "playing", "{text}");
        assert_eq!(field_of(&text, &id_of("alpha"), 3), "Song", "{text}");
        assert_eq!(field_of(&text, &id_of("alpha"), 4), "Artist", "{text}");
        assert_eq!(field_of(&text, &id_of("alpha"), 5), "Album", "{text}");
        assert_eq!(field_of(&text, &id_of("alpha"), 6), "240000.0", "{text}");
        assert_eq!(field_of(&text, &id_of("beta"), 1), "Beta", "{text}");
        assert_eq!(field_of(&text, &id_of("beta"), 2), "paused", "{text}");
        // The current one is the playing one.
        assert_eq!(current_of(&text), id_of("alpha"), "{text}");
        drop((alpha, beta));
    }
}

#[test]
fn current_follows_play_pause_and_the_stop_of_the_players() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "current", 1, backend);
        let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha"));
        let mut paused = State::playing("Beta");
        paused.playback = "Paused".to_string();
        let beta = Player::offer(&bus.address, "beta", paused);
        wait_within("both players are listed", || players_of(&describe(&client)).len() == 2);
        assert_eq!(current_of(&describe(&client)), id_of("alpha"));
        // Beta starts to play after alpha: it started last, so it is current.
        beta.change(|s| s.playback = "Playing".to_string());
        wait_within("beta is current", || current_of(&describe(&client)) == id_of("beta"));
        // Beta pauses while alpha plays: alpha takes its place.
        beta.change(|s| s.playback = "Paused".to_string());
        wait_within("alpha is current again", || current_of(&describe(&client)) == id_of("alpha"));
        // Beta plays and then stops: no player plays, and beta stopped last, so it is current.
        beta.change(|s| s.playback = "Playing".to_string());
        wait_within("beta is current", || current_of(&describe(&client)) == id_of("beta"));
        alpha.change(|s| s.playback = "Stopped".to_string());
        wait_within("the playing beta stays current", || current_of(&describe(&client)) == id_of("beta"));
        beta.change(|s| s.playback = "Stopped".to_string());
        // Both have stopped: beta stopped last, so it is current; alpha stopped first.
        wait_within("beta, which stopped last, is current", || current_of(&describe(&client)) == id_of("beta"));
        drop((alpha, beta));
    }
}

#[test]
fn metadata_changes_are_read_again() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "metadata", 1, backend);
        let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha"));
        wait_within("alpha is listed", || players_of(&describe(&client)).len() == 1);
        alpha.change(|s| {
            s.title = "Other song".to_string();
            s.artist = vec!["First".to_string(), "Second".to_string()];
            s.album = "Other album".to_string();
            s.length_us = 60_000_000;
        });
        wait_within("the new metadata is read", || field_of(&describe(&client), &id_of("alpha"), 3) == "Other song");
        let text = describe(&client);
        assert_eq!(field_of(&text, &id_of("alpha"), 4), "First, Second", "{text}");
        assert_eq!(field_of(&text, &id_of("alpha"), 5), "Other album", "{text}");
        assert_eq!(field_of(&text, &id_of("alpha"), 6), "60000.0", "{text}");
        drop(alpha);
    }
}

#[test]
fn seeked_sets_the_position() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "seeked", 1, backend);
        let mut paused = State::playing("Beta");
        paused.playback = "Paused".to_string();
        let beta = Player::offer(&bus.address, "beta", paused);
        wait_within("beta is listed", || players_of(&describe(&client)).len() == 1);
        // Paused, the position stands: the signal sets it, with no time added.
        beta.seeked(73_000_000);
        wait_within("the seek is known", || field_of(&describe(&client), &id_of("beta"), 7) == "73000.0");
        drop(beta);
    }
}

#[test]
fn the_actions_reach_the_player_with_their_arguments() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "actions", 1, backend);
        let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha"));
        wait_within("alpha is listed", || players_of(&describe(&client)).len() == 1);
        act(&client, "Toggle", &(id_of("alpha"),));
        act(&client, "Next", &(id_of("alpha"),));
        act(&client, "Previous", &(id_of("alpha"),));
        act(&client, "Seek", &(id_of("alpha"), 10_000_000i64));
        act(&client, "Toggle", &("org.mpris.MediaPlayer2.nobody".to_string(),));
        wait_within("the calls arrive", || alpha.recorded().len() == 4);
        assert_eq!(
            alpha.recorded(),
            vec![
                "PlayPause".to_string(),
                "Next".to_string(),
                "Previous".to_string(),
                "SetPosition /org/mpris/MediaPlayer2/Track/1 10000000".to_string()
            ]
        );
        // A mark that is false does nothing: the player cannot go next. The mark is read before the action is asked.
        alpha.change(|s| s.can_next = false);
        wait_within("the mark of next is read", || field_of(&describe(&client), &id_of("alpha"), 9) == "false");
        act(&client, "Next", &(id_of("alpha"),));
        // A track without a usable id: the seek is a `Seek` by the difference to the position (about 10 s here). The track
        // is not in the description, so the seek is asked again until the change is read and the `Seek` arrives.
        alpha.change(|s| s.track = "/".to_string());
        let deadline = Instant::now() + LIMIT;
        while !alpha.recorded().last().is_some_and(|c| c.starts_with("Seek ")) {
            assert!(Instant::now() < deadline, "the seek by difference did not arrive: {:?}", alpha.recorded());
            act(&client, "Seek", &(id_of("alpha"), 10_000_000i64));
            thread::sleep(Duration::from_millis(100));
        }
        let calls = alpha.recorded();
        let offset: i64 =
            calls[calls.len() - 1].strip_prefix("Seek ").expect("a Seek call").parse().expect("an offset");
        assert!((9_000_000..=10_000_000).contains(&offset), "{calls:?}");
        assert!(!calls.iter().skip(4).any(|c| c == "Next"), "the marked-false Next did nothing: {calls:?}");
        drop(alpha);
    }
}

#[test]
fn a_seeked_without_a_position_is_ignored() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "seeked_text", 1, backend);
        let mut paused = State::playing("Beta");
        paused.playback = "Paused".to_string();
        paused.position_us = 60_000_000;
        let beta = Player::offer(&bus.address, "beta", paused);
        wait_within("beta is listed", || field_of(&describe(&client), &id_of("beta"), 7) == "60000.0");
        // A `Seeked` whose argument is no integer says nothing about the place: the position stands.
        beta.seeked_text("nowhere");
        thread::sleep(Duration::from_millis(300));
        assert_eq!(field_of(&describe(&client), &id_of("beta"), 7), "60000.0");
        drop(beta);
    }
}

#[test]
fn a_seek_counts_the_time_since_the_last_read() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "seek_time", 1, backend);
        // Playing from 10 s, with a track id that is no path: the seek is a `Seek` by the difference to the place.
        let mut state = State::playing("Alpha");
        state.track = "spotify:track:1".to_string();
        state.position_us = 10_000_000;
        let alpha = Player::offer(&bus.address, "alpha", state);
        wait_within("alpha is listed", || !players_of(&describe(&client)).is_empty());
        // Nothing reads the position for a second, and the seek comes near the end of a 500 ms cell of the grid, where the
        // grid of `time.now` lags the time most. The wait for that point takes up to 500 ms, so the seek to 20 s is then
        // 8.5 to 9 s away from the place.
        wait_for_phase(440, 460);
        thread::sleep(Duration::from_millis(1000));
        act(&client, "Seek", &(id_of("alpha"), 20_000_000i64));
        wait_within("the seek arrives", || alpha.recorded().iter().any(|c| c.starts_with("Seek ")));
        let offset: i64 = alpha
            .recorded()
            .iter()
            .find_map(|c| c.strip_prefix("Seek ").map(|o| o.parse().expect("an offset")))
            .expect("a Seek call");
        assert!((8_200_000..=9_100_000).contains(&offset), "the offset counts the second: {offset}");
        drop(alpha);
    }
}

#[test]
fn a_player_whose_first_read_fails_is_listed_after_its_next_signal() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "first_read", 1, backend);
        let alpha = Player::offer_unserved(&bus.address, "alpha", State::playing("Alpha"));
        // The name is on the bus, but the first read fails: the player is not listed.
        thread::sleep(Duration::from_millis(500));
        assert!(players_of(&describe(&client)).is_empty(), "{}", describe(&client));
        // Its interface is served, and its next signal makes the shell read it again: now it is listed.
        alpha.serve_player();
        alpha.announce();
        wait_within("alpha is listed after the signal", || !players_of(&describe(&client)).is_empty());
        drop(alpha);
    }
}

#[test]
fn of_33_players_32_are_listed() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "limit", 1, backend);
        let players: Vec<Player> =
            (0..33).map(|i| Player::offer(&bus.address, &format!("p{i:02}"), State::playing("Player"))).collect();
        wait_within("32 players are listed", || players_of(&describe(&client)).len() == 32);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(players_of(&describe(&client)).len(), 32, "the list holds at most 32");
        drop(players);
    }
}

#[test]
fn a_player_that_drops_its_connection_leaves_the_list() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "drops", 1, backend);
        let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha"));
        let beta = Player::offer(&bus.address, "beta", State::playing("Beta"));
        wait_within("both players are listed", || players_of(&describe(&client)).len() == 2);
        drop(beta);
        wait_within("beta leaves the list", || players_of(&describe(&client)).len() == 1);
        assert!(!describe(&client).contains(&id_of("beta")));
        drop(alpha);
    }
}

#[test]
fn playerctld_is_not_listed() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, _dir) = media(&bus, "playerctld", 1, backend);
        let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha"));
        let playerctld = Player::offer(&bus.address, "playerctld", State::playing("playerctld"));
        wait_within("alpha is listed", || !players_of(&describe(&client)).is_empty());
        let text = describe(&client);
        assert!(!text.contains("playerctld"), "{text}");
        assert_eq!(players_of(&text).len(), 1, "{text}");
        drop((alpha, playerctld));
    }
}

#[test]
fn a_reload_lists_each_player_once() {
    for backend in common::BACKENDS {
        let bus = PrivateBus::start();
        let (_program, client, dir) = media(&bus, "reload", 1, backend);
        let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha"));
        let beta = Player::offer(&bus.address, "beta", State::playing("Beta"));
        wait_within("both players are listed", || players_of(&describe(&client)).len() == 2);
        fs::write(dir.join("main.kl"), program(2)).expect("the edit is written");
        wait_within("the reload runs the second edition", || describe(&client).starts_with("edition=2 "));
        wait_within("both players are listed again", || players_of(&describe(&client)).len() == 2);
        thread::sleep(Duration::from_millis(300));
        let text = describe(&client);
        assert_eq!(players_of(&text).len(), 2, "each player once: {text}");
        drop((alpha, beta));
    }
}

#[test]
fn a_headless_run_loads_no_cover_from_the_web_even_on_the_real_bus() {
    for backend in common::BACKENDS {
        // The address cannot exist: the headless run does not connect to it, so there is no warning either (#274, ADR
        // 0104).
        let bus = PrivateBus::start();
        let (program, client, dir) = media(&bus, "covers", 1, backend);
        let mut state = State::playing("Cover Player");
        state.art_url = Some("https://covers.invalid/a.png".to_string());
        let player = Player::offer(&bus.address, "cover", state);
        wait_within("the player is listed", || players_of(&describe(&client)).len() == 1);
        thread::sleep(Duration::from_secs(1));
        let text = describe(&client);
        assert_eq!(field_of(&text, &id_of("cover"), 12), "none", "{text}");
        let stderr = fs::read_to_string(dir.join("stderr.txt")).expect("the stderr file is there");
        assert!(!stderr.contains("W0024"), "no warning for a cover of a headless run: {stderr}");
        drop((player, program));
    }
}

/// (e): a media player that is listed before the change is followed across it: its pause and its play after the change are
/// read by the program (ADR 0110, #277, part C2).
#[test]
fn a_media_player_is_followed_across_the_change() {
    let bus = PrivateBus::start();
    let dir = scratch("player_change");
    let live = common::live::Live::start_on_bus(&dir, &program(1), Some("ask"), &bus.address);
    let client = bus_client(&bus.address);
    wait_within("the program answers its control", || describe_of(&client).is_some());
    let alpha = Player::offer(&bus.address, "alpha", State::playing("Alpha"));
    wait_within("alpha is listed", || players_of(&describe(&client)).len() == 1);
    live.change_now();
    alpha.change(|s| s.playback = "Paused".to_string());
    wait_within("alpha is paused after the change", || field_of(&describe(&client), &id_of("alpha"), 2) == "paused");
    alpha.change(|s| s.playback = "Playing".to_string());
    wait_within("alpha plays again after the change", || field_of(&describe(&client), &id_of("alpha"), 2) == "playing");
    assert_eq!(players_of(&describe(&client)).len(), 1, "{}", describe(&client));
    drop(alpha);
}

//! End to end against a mock Last.fm: a small HTTP server on 127.0.0.1 in the
//! test process. Sign-in, batches, an ignored play, a rate limit, and runs
//! stopped at each point between sending and emptying the log, then resumed.
//! No request leaves the computer.

use jiff::tz::TimeZone;
use rw_lastfm::api::{signature, ApiConfig, Client, Session, UreqTransport};
use rw_lastfm::ledger::DeviceId;
use rw_lastfm::send::{self, Checkpoint, Hooks, NoHooks, Options, Retry, Stop};
use rw_lastfm::store::{MemoryStore, SessionStore};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "test-api-key";
const SECRET: &str = "test-shared-secret";
const SK: &str = "mock-session-key";
const USER: &str = "mockuser";

// ------------------------------------------------------------------ mock

#[derive(Default)]
struct State {
    /// auth.getSession answers "not authorised yet" this many times first
    unauthorised_polls: u32,
    /// The next scrobble requests answered with error 29 (HTTP 429)
    rate_limited: u32,
    /// Sessions revoked: every call with the key gets error 9
    revoked: bool,
    /// A hidden history: an unsigned user.getRecentTracks gets error 17, a
    /// call signed by the owner's session reads it
    private_history: bool,
    /// The history can't be read at all, signed or not (error 17)
    history_down: bool,
    /// Signed history lookups get this Last.fm error
    signed_history_error: Option<u32>,
    /// Unsigned history lookups get this Last.fm error
    unsigned_history_error: Option<u32>,
    /// The next history lookups are read, then the connection is closed
    /// without an answer
    drop_history: u32,
    /// Scrobbles per history page (200 when 0); several pages make the
    /// client page through
    page_size: usize,
    /// A track playing now, without a date, tops page 1 of the history
    now_playing: bool,
    /// The next scrobble requests are carried out, then the connection is
    /// closed without an answer (a timeout after Last.fm took the batch)
    drop_answers: u32,
    /// The answer to this carried-out scrobble request (1-based) is lost
    drop_nth: Option<usize>,
    /// After this many carried-out scrobble requests, every one gets 429
    rate_limit_after: Option<usize>,
    /// Retry-After sent with a 429
    retry_after: u64,
    /// A batch holding this artist gets error 6 for the whole request
    refuse_artist: Option<String>,
    /// Every scrobble request gets error 6
    refuse_all: bool,
    /// This artist's plays are ignored with code 4 (too new) this many times
    too_new: Option<(String, u32)>,
    methods: Vec<String>,
    /// Batch sizes of the scrobble requests that were carried out
    batches: Vec<usize>,
    /// Accepted scrobbles: (artist, track, UTC start)
    scrobbles: Vec<(String, String, i64)>,
    ignored: Vec<(String, i64)>,
    refused_requests: usize,
    history_calls: usize,
    bad_requests: Vec<String>,
}

struct Mock {
    url: String,
    state: Arc<Mutex<State>>,
}

impl Mock {
    fn start() -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/2.0/", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State { unauthorised_polls: 1, retry_after: 1, ..Default::default() }));
        let st = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let st = st.clone();
                std::thread::spawn(move || serve(stream, &st));
            }
        });
        Mock { url, state }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
}

fn serve(stream: TcpStream, st: &Mutex<State>) {
    let mut r = BufReader::new(stream.try_clone().unwrap());
    let mut first = String::new();
    if r.read_line(&mut first).is_err() || first.is_empty() {
        return;
    }
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).unwrap();
    let params = parse_form(&String::from_utf8(body).unwrap());
    let (status, extra, json) = {
        let mut st = st.lock().unwrap();
        let reply = handle(first.trim(), &params, &mut st);
        let carried_out = reply.0 == 200 && params.get("method").map(String::as_str) == Some("track.scrobble");
        if carried_out && st.drop_answers > 0 {
            st.drop_answers -= 1;
            return;
        }
        if carried_out && st.drop_nth == Some(st.batches.len()) {
            return;
        }
        if st.drop_history > 0 && params.get("method").map(String::as_str) == Some("user.getRecentTracks") {
            st.drop_history -= 1;
            return;
        }
        reply
    };
    let text = json.to_string();
    let mut w = stream;
    let _ = write!(
        w,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{text}",
        text.len()
    );
}

fn parse_form(s: &str) -> HashMap<String, String> {
    s.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (unescape(k), unescape(v))
        })
        .collect()
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap()
}

fn err(code: u32, message: &str) -> Value {
    json!({ "error": code, "message": message })
}

fn handle(line: &str, p: &HashMap<String, String>, st: &mut State) -> (u16, String, Value) {
    let method = p.get("method").cloned().unwrap_or_default();
    st.methods.push(method.clone());
    if !line.starts_with("POST /2.0/ ") {
        st.bad_requests.push(line.to_string());
        return (400, String::new(), err(3, "Invalid Method"));
    }
    if p.get("api_key").map(String::as_str) != Some(KEY) {
        return (403, String::new(), err(10, "Invalid API key"));
    }
    if p.get("format").map(String::as_str) != Some("json") {
        st.bad_requests.push(format!("{method}: no format=json"));
    }
    if method != "user.getRecentTracks" || p.contains_key("api_sig") {
        let pairs: Vec<(String, String)> = p.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if p.get("api_sig") != Some(&signature(&pairs, SECRET)) {
            st.bad_requests.push(format!("{method}: bad api_sig"));
            return (403, String::new(), err(13, "Invalid method signature supplied"));
        }
    }
    match method.as_str() {
        "auth.getToken" => (200, String::new(), json!({ "token": "mock-token" })),
        "auth.getSession" => {
            if p.get("token").map(String::as_str) != Some("mock-token") {
                return (403, String::new(), err(15, "This token has expired"));
            }
            if st.unauthorised_polls > 0 {
                st.unauthorised_polls -= 1;
                return (403, String::new(), err(14, "This token has not been authorized"));
            }
            (200, String::new(), json!({ "session": { "name": USER, "key": SK, "subscriber": 0 } }))
        }
        "track.scrobble" => {
            if st.revoked || p.get("sk").map(String::as_str) != Some(SK) {
                return (403, String::new(), err(9, "Invalid session key - Please re-authenticate"));
            }
            let limited = st.rate_limit_after.is_some_and(|n| st.batches.len() >= n);
            if st.rate_limited > 0 || limited {
                st.rate_limited = st.rate_limited.saturating_sub(1);
                return (429, format!("Retry-After: {}\r\n", st.retry_after), err(29, "Rate Limit Exceeded"));
            }
            let n = (0..).take_while(|i| p.contains_key(&format!("artist[{i}]"))).count();
            if n == 0 || n > 50 {
                st.bad_requests.push(format!("scrobble batch of {n}"));
                return (400, String::new(), err(6, "Invalid parameters"));
            }
            let refused = st.refuse_all
                || st.refuse_artist.as_ref().is_some_and(|a| (0..n).any(|i| &p[&format!("artist[{i}]")] == a));
            if refused {
                st.refused_requests += 1;
                return (400, String::new(), err(6, "Invalid parameters - Your request is missing a required parameter"));
            }
            let mut items = Vec::new();
            let (mut acc, mut ign) = (0, 0);
            for i in 0..n {
                let artist = p[&format!("artist[{i}]")].clone();
                let track = p[&format!("track[{i}]")].clone();
                let ts: i64 = p[&format!("timestamp[{i}]")].parse().unwrap();
                let too_new = match &mut st.too_new {
                    Some((a, left)) if *a == artist && *left > 0 => {
                        *left -= 1;
                        true
                    }
                    _ => false,
                };
                let (code, text) = if artist == "Ignored Artist" {
                    ign += 1;
                    st.ignored.push((artist.clone(), ts));
                    ("1", "Artist was ignored")
                } else if too_new {
                    ign += 1;
                    ("4", "Timestamp was too new")
                } else {
                    acc += 1;
                    st.scrobbles.push((artist.clone(), track.clone(), ts));
                    ("0", "")
                };
                items.push(json!({
                    "artist": { "corrected": "0", "#text": artist },
                    "track": { "corrected": "0", "#text": track },
                    "timestamp": ts.to_string(),
                    "ignoredMessage": { "code": code, "#text": text },
                }));
            }
            st.batches.push(n);
            let list = if n == 1 { items.pop().unwrap() } else { Value::Array(items) };
            (200, String::new(), json!({ "scrobbles": { "@attr": { "accepted": acc, "ignored": ign }, "scrobble": list } }))
        }
        "user.getRecentTracks" => {
            st.history_calls += 1;
            let signed = p.contains_key("sk");
            if signed && (st.revoked || p["sk"] != SK) {
                return (403, String::new(), err(9, "Invalid session key - Please re-authenticate"));
            }
            if st.history_down || (st.private_history && !signed) {
                return (403, String::new(), err(17, "Login: User required to be logged in"));
            }
            let forced = if signed { st.signed_history_error } else { st.unsigned_history_error };
            if let Some(code) = forced {
                let status = if matches!(code, 8 | 11 | 16) { 500 } else { 403 };
                let status = if code == 29 { 429 } else { status };
                return (status, String::new(), err(code, &format!("forced error {code}")));
            }
            let from: i64 = p["from"].parse().unwrap();
            let to: i64 = p["to"].parse().unwrap();
            let page: usize = p["page"].parse().unwrap();
            let size = if st.page_size == 0 { 200 } else { st.page_size };
            // Newest first, as Last.fm lists them
            let mut all: Vec<&(String, String, i64)> =
                st.scrobbles.iter().filter(|(_, _, ts)| *ts >= from && *ts <= to).collect();
            all.sort_by_key(|s| std::cmp::Reverse(s.2));
            let pages = all.len().div_ceil(size).max(1);
            let mut tracks: Vec<Value> = all
                .iter()
                .skip((page - 1) * size)
                .take(size)
                .map(|(a, t, ts)| {
                    json!({ "artist": { "#text": a }, "name": t, "date": { "uts": ts.to_string(), "#text": "" } })
                })
                .collect();
            if st.now_playing && page == 1 {
                tracks.insert(0, json!({ "artist": { "#text": "Now" }, "name": "Playing", "@attr": { "nowplaying": "true" } }));
            }
            (
                200,
                String::new(),
                json!({ "recenttracks": { "track": tracks,
                    "@attr": { "user": USER, "page": page.to_string(), "totalPages": pages.to_string(),
                               "total": all.len().to_string() } } }),
            )
        }
        _ => (400, String::new(), err(3, "Invalid Method")),
    }
}

// ------------------------------------------------------------------ fixture

/// 2026-11-16 08:53:20 UTC. Berlin is on winter time, +1.
const NOW: i64 = 1_794_819_200;
const BERLIN_OFFSET: i64 = 3600;
/// Plays written every 4 minutes, starting two days before NOW
fn local_ts(i: i64) -> i64 {
    NOW + BERLIN_OFFSET - 2 * 86_400 + i * 240
}

const IGNORED_AT: i64 = 53;
const PLAYS: i64 = 57;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rw-lastfm-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const HEADER: &str = "#AUDIOSCROBBLER/1.1\n#TZ/UNKNOWN\n#CLIENT/RockWheel 0c02f94422M-261115\n";

/// 57 L lines (one by an artist Last.fm ignores), 3 S lines, a broken line,
/// a play too old for Last.fm; and the firmware's waiting play beside it
fn ipod(name: &str) -> (PathBuf, PathBuf) {
    let root = scratch(name);
    let vol = root.join("IPOD");
    std::fs::create_dir_all(vol.join(".rockbox")).unwrap();
    std::fs::write(vol.join(".rockbox/scrobbler_play.dat"), b"\x01waiting").unwrap();
    let mut log = HEADER.to_string();
    log.push_str(&format!("Old Band\tOld\tLong Ago\t1\t180\tL\t{}\t\n", NOW + BERLIN_OFFSET - 20 * 86_400));
    for i in 0..PLAYS {
        let artist = if i == IGNORED_AT { "Ignored Artist".to_string() } else { format!("Artist {i}") };
        log.push_str(&format!("{artist}\tAlbum Ä\tSong {i} – «ü»\t{}\t200\tL\t{}\t\n", i % 12 + 1, local_ts(i)));
        if i % 20 == 5 {
            log.push_str(&format!("Skipper\tAlbum\tSkipped {i}\t1\t300\tS\t{}\t\n", local_ts(i) + 10));
        }
    }
    log.push_str("Broken line without enough fields\n");
    std::fs::write(vol.join(".scrobbler.log"), &log).unwrap();
    (vol, root.join("data"))
}

struct Crash(Checkpoint);
impl Hooks for Crash {
    fn at(&self, p: Checkpoint) -> Result<(), String> {
        if p == self.0 {
            Err("simulated crash".into())
        } else {
            Ok(())
        }
    }
}

struct Env {
    mock: Mock,
    cfg: ApiConfig,
    transport: UreqTransport,
    zone: RefCell<TimeZone>,
    device: RefCell<DeviceId>,
    sleeps: RefCell<Vec<Duration>>,
    /// The run's clock; pauses move it on
    clock: Cell<i64>,
    /// `Options::discard_ahead`
    discard: Cell<bool>,
}

impl Env {
    fn new() -> Env {
        let mock = Mock::start();
        let mut cfg = ApiConfig::new(KEY, SECRET);
        cfg.api_url = mock.url.clone();
        Env {
            mock,
            cfg,
            transport: UreqTransport::new(),
            zone: RefCell::new(TimeZone::get("Europe/Berlin").unwrap()),
            device: RefCell::new(DeviceId("000A2700TEST0001".into())),
            sleeps: RefCell::new(Vec::new()),
            clock: Cell::new(NOW),
            discard: Cell::new(false),
        }
    }

    fn client(&self) -> Client<'_> {
        Client::new(&self.cfg, &self.transport)
    }

    fn run(&self, vol: &Path, data: &Path, now: i64, hooks: &dyn Hooks) -> Result<send::Report, String> {
        let session = Session { name: USER.into(), key: SK.into() };
        self.clock.set(now);
        let sleep = |d: Duration| {
            self.sleeps.borrow_mut().push(d);
            self.clock.set(self.clock.get() + d.as_secs() as i64);
        };
        let clock = || self.clock.get();
        let zone = self.zone.borrow();
        let device = self.device.borrow();
        let opts = Options {
            volume: vol,
            device: &device,
            data_dir: data,
            zone: Some(&zone),
            clock: &clock,
            dry_run: false,
            account: None,
            discard_ahead: self.discard.get(),
            retry: Retry::default(),
            sleep: &sleep,
            hooks,
        };
        let client = self.client();
        send::run(&opts, Some((&client, &session)))
    }

    /// Every accepted play exactly once, at its UTC start
    fn assert_each_play_once(&self) {
        let st = self.mock.state();
        let mut seen = HashMap::new();
        for (a, _, ts) in &st.scrobbles {
            *seen.entry((a.clone(), *ts)).or_insert(0) += 1;
        }
        assert_eq!(st.scrobbles.len(), (PLAYS - 1) as usize, "accepted scrobbles");
        for i in (0..PLAYS).filter(|&i| i != IGNORED_AT) {
            let key = (format!("Artist {i}"), local_ts(i) - BERLIN_OFFSET);
            assert_eq!(seen.get(&key), Some(&1), "play {i} once at its UTC time");
        }
        assert!(st.bad_requests.is_empty(), "{:?}", st.bad_requests);
    }
}

fn log_of(vol: &Path) -> String {
    std::fs::read_to_string(vol.join(".scrobbler.log")).unwrap()
}

// ------------------------------------------------------------------ tests

#[test]
fn sign_in_send_crash_before_emptying_and_resume() {
    let env = Env::new();
    let (vol, data) = ipod("main");
    let before = log_of(&vol);

    // Sign-in: token, the browser page, then the session once allowed
    let store = MemoryStore::default();
    let client = env.client();
    let token = client.get_token().unwrap();
    let page = env.cfg.auth_page(&token);
    assert_eq!(page, format!("https://www.last.fm/api/auth/?api_key={KEY}&token=mock-token"));
    let polls = RefCell::new(0);
    let session = client
        .wait_for_session(&token, Duration::from_secs(3), Duration::from_secs(60), &|_| *polls.borrow_mut() += 1)
        .unwrap();
    assert_eq!(*polls.borrow(), 1, "one 'not yet' before the session");
    assert_eq!(session, Session { name: USER.into(), key: SK.into() });
    store.save(&session).unwrap();
    assert_eq!(store.load().unwrap().unwrap().key, SK);

    // The first run is rate-limited once, sends 50 + 7, then "crashes"
    // after everything is recorded, before the log is emptied
    env.mock.state().rate_limited = 1;
    let e = env.run(&vol, &data, NOW, &Crash(Checkpoint::Emptying)).unwrap_err();
    assert_eq!(e, "simulated crash");
    assert_eq!(env.mock.state().batches, vec![50, 7]);
    // Retry-After said 1 s; the backoff step, 2 s, is longer
    assert_eq!(env.sleeps.borrow().as_slice(), &[Duration::from_secs(2)]);
    assert_eq!(env.mock.state().history_calls, 2, "the history read before each batch");
    assert_eq!(env.mock.state().ignored, vec![("Ignored Artist".to_string(), local_ts(IGNORED_AT) - BERLIN_OFFSET)]);
    assert_eq!(log_of(&vol), before, "the log is untouched");
    env.assert_each_play_once();

    // The next run sends nothing and empties the log
    let calls = env.mock.state().methods.len();
    let r = env.run(&vol, &data, NOW + 30, &NoHooks).unwrap();
    assert_eq!(env.mock.state().methods.len(), calls, "no request at all");
    assert_eq!(r.plays, PLAYS as usize + 1);
    assert_eq!(r.already_sent, PLAYS as usize);
    assert_eq!(r.too_old, 1);
    assert_eq!(r.skips, 3);
    assert_eq!(r.malformed.len(), 1);
    assert_eq!((r.accepted, r.batches), (0, 0));
    assert!(r.log_emptied, "{r:?}");
    assert_eq!(log_of(&vol), "", "emptied to zero bytes");
    assert_eq!(std::fs::read(vol.join(".rockbox/scrobbler_play.dat")).unwrap(), b"\x01waiting");
    assert_eq!(std::fs::read_to_string(r.archived_to.unwrap()).unwrap(), before);
    env.assert_each_play_once();

    // The firmware writes a fresh header and a new play: it goes out alone
    let mut log = HEADER.to_string();
    log.push_str(&format!("New Band\tNew\tNew Song\t1\t200\tL\t{}\t\n", NOW + BERLIN_OFFSET - 600));
    std::fs::write(vol.join(".scrobbler.log"), log).unwrap();
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!((r.accepted, r.batches), (1, 1));
    assert!(r.log_emptied);
    assert_eq!(env.mock.state().batches, vec![50, 7, 1]);
}

#[test]
fn crash_after_the_answer_before_recording_it() {
    let env = Env::new();
    let (vol, data) = ipod("answered");
    let before = log_of(&vol);

    // Last.fm takes the second batch, then the program dies
    let e = env.run(&vol, &data, NOW, &Crash(Checkpoint::Answered { batch: 1 })).unwrap_err();
    assert_eq!(e, "simulated crash");
    assert_eq!(env.mock.state().batches, vec![50, 7]);

    // Straight away the unanswered plays wait: nothing is sent again
    let r = env.run(&vol, &data, NOW + 60, &NoHooks).unwrap();
    assert_eq!(r.uncertain, 7);
    assert_eq!(r.already_sent, 50);
    assert!(!r.log_emptied);
    assert_eq!(log_of(&vol), before);
    assert_eq!(env.mock.state().batches, vec![50, 7]);

    // Later they are looked up in the account's history: six are there; the
    // ignored one isn't, goes again and is ignored again (no double scrobble)
    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.found, 6);
    assert_eq!(r.ignored.len(), 1);
    assert_eq!(r.accepted, 0);
    assert!(r.log_emptied, "{r:?}");
    assert_eq!(env.mock.state().batches, vec![50, 7, 1]);
    assert!(env.mock.state().methods.contains(&"user.getRecentTracks".to_string()));
    env.assert_each_play_once();
}

#[test]
fn crash_after_marking_before_sending() {
    let env = Env::new();
    let (vol, data) = ipod("marked");

    let e = env.run(&vol, &data, NOW, &Crash(Checkpoint::Sending { batch: 0 })).unwrap_err();
    assert_eq!(e, "simulated crash");
    assert!(env.mock.state().batches.is_empty(), "nothing reached Last.fm");

    // The check finds none of them, so all go out once
    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.found, 0);
    assert_eq!(r.accepted, (PLAYS - 1) as usize);
    assert!(r.log_emptied);
    env.assert_each_play_once();
}

#[test]
fn a_revoked_session_stops_without_touching_the_log() {
    let env = Env::new();
    let (vol, data) = ipod("revoked");
    let before = log_of(&vol);
    env.mock.state().revoked = true;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(matches!(r.stop, Some(Stop::SignInAgain(_))), "{:?}", r.stop);
    assert_eq!(r.unsent, PLAYS as usize);
    assert_eq!(env.mock.state().methods.iter().filter(|m| *m == "track.scrobble").count(), 1);
    assert!(!r.log_emptied);
    assert_eq!(log_of(&vol), before);

    // Signed in again: everything goes, once
    env.mock.state().revoked = false;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!(r.accepted, (PLAYS - 1) as usize);
    assert!(r.log_emptied);
    env.assert_each_play_once();
}

#[test]
fn rate_limited_every_time_leaves_everything_for_later() {
    let env = Env::new();
    let (vol, data) = ipod("ratelimit");
    let before = log_of(&vol);
    env.mock.state().rate_limited = 100;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(matches!(r.stop, Some(Stop::Network(_))), "{:?}", r.stop);
    assert_eq!(r.retries, 4);
    assert_eq!(env.sleeps.borrow().len(), 4);
    assert_eq!(r.unsent, PLAYS as usize);
    assert_eq!(log_of(&vol), before);
    env.mock.state().rate_limited = 0;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(r.log_emptied);
    env.assert_each_play_once();
}

#[test]
fn an_answer_lost_after_last_fm_took_the_batch() {
    let env = Env::new();
    let (vol, data) = ipod("lost");
    env.mock.state().drop_answers = 1;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(matches!(r.stop, Some(Stop::NoAnswer(_))), "{:?}", r.stop);
    assert_eq!(r.uncertain, 50);
    assert_eq!(r.unsent, 7);
    assert_eq!(env.mock.state().batches, vec![50], "taken, though unanswered");
    assert!(!r.log_emptied);

    // Later: the 50 are found in the history, only the other 7 go out
    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.found, 50);
    assert_eq!(r.accepted, 6);
    assert_eq!(r.ignored.len(), 1);
    assert!(r.log_emptied, "{r:?}");
    assert_eq!(env.mock.state().batches, vec![50, 7]);
    env.assert_each_play_once();
}

#[test]
fn transport_tells_not_sent_from_no_answer() {
    use rw_lastfm::api::{Transport, TransportError};
    let t = UreqTransport::new();
    // Nothing listens on the port: refused, certainly not sent
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let e = t.post_form(&format!("http://127.0.0.1:{port}/2.0/"), "a=b").unwrap_err();
    assert!(matches!(e, TransportError::NotSent(_)), "{e:?}");
    // The server reads the request and hangs up: it may have acted on it
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/2.0/", l.local_addr().unwrap());
    std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s);
        let mut line = String::new();
        while r.read_line(&mut line).map(|n| n > 0).unwrap_or(false) && line != "\r\n" {
            line.clear();
        }
    });
    let e = t.post_form(&url, "a=b").unwrap_err();
    assert!(matches!(e, TransportError::Uncertain(_)), "{e:?}");
}

/// Review 1, M3: a hidden history is read with the session's signature
#[test]
fn a_hidden_history_is_read_with_the_session() {
    let env = Env::new();
    let (vol, data) = ipod("private");
    env.mock.state().private_history = true;
    let _ = env.run(&vol, &data, NOW, &Crash(Checkpoint::Answered { batch: 0 })).unwrap_err();

    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.stop, None);
    assert_eq!((r.found, r.accepted, r.unchecked), (50, 6, 0));
    assert!(r.log_emptied, "{r:?}");
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(env.mock.state().batches, vec![50, 7]);
    env.assert_each_play_once();
}

/// Review 1, M3 fallback: a history that can't be read even signed. Plays
/// never sent go out on the ledger's word, and the report says so;
/// unanswered ones wait, and once too old are settled unverified, never resent
#[test]
fn an_unreadable_history_falls_back_to_the_ledger() {
    let env = Env::new();
    let (vol, data) = ipod("unreadable");
    env.mock.state().history_down = true;
    let _ = env.run(&vol, &data, NOW, &Crash(Checkpoint::Answered { batch: 0 })).unwrap_err();

    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.stop, None, "no 'sign in again' for an unreadable history");
    assert_eq!(r.uncertain, 50);
    // 7 went out unchecked; `unchecked` counts the 6 accepted (one was ignored)
    assert_eq!((r.accepted, r.unchecked), (6, 6));
    assert!(!r.log_emptied);
    assert!(r.warnings.iter().any(|w| w.contains("history couldn't be read")), "{:?}", r.warnings);

    let r = env.run(&vol, &data, NOW + 15 * 86_400, &NoHooks).unwrap();
    assert_eq!(r.unverified, 50);
    assert!(r.log_emptied, "{r:?}");
    assert_eq!(env.mock.state().batches, vec![50, 7]);
    env.assert_each_play_once();
}

/// Review 1, H1 (probe P3): a second computer, or a wiped data folder, after a
/// partial run sends only what isn't in the account's history yet
#[test]
fn a_second_computer_sends_only_what_the_history_lacks() {
    let env = Env::new();
    let (vol, data) = ipod("second");
    env.mock.state().rate_limit_after = Some(1);
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(matches!(r.stop, Some(Stop::Network(_))), "{:?}", r.stop);
    assert_eq!((r.accepted, r.unsent), (50, 7));
    assert!(!r.log_emptied);

    // Computer B: its own, empty ledger
    env.mock.state().rate_limit_after = None;
    let other = data.with_file_name("data-b");
    let r = env.run(&vol, &other, NOW + 3600, &NoHooks).unwrap();
    assert_eq!((r.found, r.accepted, r.ignored.len()), (50, 6, 1));
    assert!(r.log_emptied, "{r:?}");
    assert_eq!(env.mock.state().batches, vec![50, 7]);
    env.assert_each_play_once();
}

/// Review 1, H2 (probe P2): the same iPod under another volume name (or
/// drive letter) after a crash before emptying sends nothing again
#[test]
fn another_volume_name_sends_nothing_again() {
    let env = Env::new();
    let (vol, data) = ipod("renamed");
    *env.device.borrow_mut() = DeviceId("volume:IPOD".into());
    let _ = env.run(&vol, &data, NOW, &Crash(Checkpoint::Emptying)).unwrap_err();
    *env.device.borrow_mut() = DeviceId("volume:IPOD 1".into());
    let calls = env.mock.state().methods.len();
    let r = env.run(&vol, &data, NOW + 60, &NoHooks).unwrap();
    assert_eq!(env.mock.state().methods.len(), calls, "no request at all");
    assert_eq!(r.already_sent, PLAYS as usize);
    assert!(r.log_emptied);
    env.assert_each_play_once();
}

/// Review 1, M1 (probe P1): an unanswered batch is looked up at the times
/// that were sent, though the computer's zone has changed since
#[test]
fn an_unanswered_batch_is_checked_at_the_times_sent() {
    let env = Env::new();
    let (vol, data) = ipod("zone");
    env.mock.state().drop_answers = 1;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!(r.uncertain, 50);
    *env.zone.borrow_mut() = TimeZone::get("America/New_York").unwrap();
    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.found, 50);
    // The 7 never sent are read in New York time now: shifted, but each once
    assert_eq!(r.accepted, 6);
    let st = env.mock.state();
    for i in (0..50).filter(|&i| i != IGNORED_AT) {
        let n = st.scrobbles.iter().filter(|s| s.0 == format!("Artist {i}")).count();
        assert_eq!(n, 1, "play {i} once");
    }
}

/// Review 1, L1: an `inflight` record carries the time its batch went out,
/// not the run's start
#[test]
fn inflight_is_stamped_when_the_batch_went_out() {
    let env = Env::new();
    let (vol, data) = ipod("stamp");
    {
        let mut st = env.mock.state();
        st.rate_limited = 3;
        st.retry_after = 60;
        st.drop_nth = Some(2);
    }
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!(r.uncertain, 7);
    // Three minute-long pauses before batch 1 went out at about NOW + 180
    assert_eq!(env.sleeps.borrow().len(), 3);
    // At NOW + 400 the run's start is over 5 minutes ago, the send isn't: wait
    let r = env.run(&vol, &data, NOW + 400, &NoHooks).unwrap();
    assert_eq!((r.uncertain, r.found), (7, 0));
    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.found, 6);
    assert!(r.log_emptied, "{r:?}");
    env.assert_each_play_once();
}

/// Review 1, M4 (probe P4): error 6 on every request stops after three single
/// plays, settles nothing and keeps the log
#[test]
fn error_6_on_every_request_keeps_the_log() {
    let env = Env::new();
    let (vol, data) = ipod("refuse-all");
    let before = log_of(&vol);
    env.mock.state().refuse_all = true;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(matches!(r.stop, Some(Stop::Refused(_))), "{:?}", r.stop);
    assert!(r.refused.is_empty());
    assert_eq!(r.unsent, PLAYS as usize);
    assert_eq!(env.mock.state().refused_requests, 1 + 3, "the batch, then three single plays");
    assert!(!r.log_emptied);
    assert_eq!(log_of(&vol), before);
    // Fixed on Last.fm's side: everything goes
    env.mock.state().refuse_all = false;
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(r.log_emptied, "{r:?}");
    env.assert_each_play_once();
}

/// Review 1, M4: error 6 that one play brings on is final once the batch's
/// other plays have gone through one by one
#[test]
fn error_6_on_one_play_is_final_when_the_others_go() {
    let env = Env::new();
    let (vol, data) = ipod("refuse-one");
    env.mock.state().refuse_artist = Some("Artist 1".into());
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!(r.stop, None);
    assert_eq!(r.refused.len(), 1);
    assert_eq!(r.refused[0].artist, "Artist 1");
    assert_eq!(r.accepted, (PLAYS - 2) as usize);
    assert!(r.log_emptied, "{r:?}");
}

/// Review 1, M5 (probe P5): plays ahead of the computer's clock wait in the
/// log and go once their time has passed; code 4 is retried, not final
#[test]
fn plays_ahead_of_the_clock_wait() {
    let env = Env::new();
    let root = scratch("ahead");
    let vol = root.join("IPOD");
    std::fs::create_dir_all(&vol).unwrap();
    // The iPod's clock 2 hours ahead
    let ahead: String = (0..3)
        .map(|i| format!("Artist {i}\tAlbum\tSong {i}\t1\t200\tL\t{}\t\n", NOW + BERLIN_OFFSET + 7200 - 600 + i * 240))
        .collect();
    std::fs::write(vol.join(".scrobbler.log"), format!("{HEADER}{ahead}")).unwrap();
    let data = root.join("data");
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!((r.in_future, r.accepted), (3, 0));
    assert!(!r.clock_ahead);
    assert!(env.mock.state().methods.is_empty(), "nothing sent");
    assert!(!r.log_emptied && r.log_kept.is_some());

    // Last.fm's margin is narrower: code 4 once, then taken
    env.mock.state().too_new = Some(("Artist 0".into(), 1));
    let r = env.run(&vol, &data, NOW + 3 * 3600, &NoHooks).unwrap();
    assert_eq!((r.accepted, r.in_future, r.ignored.len()), (2, 1, 0));
    assert!(!r.log_emptied);
    let r = env.run(&vol, &data, NOW + 3 * 3600 + 60, &NoHooks).unwrap();
    assert_eq!(r.accepted, 1);
    assert!(r.log_emptied, "{r:?}");
}

/// Review 1, M5: more than a day ahead, the report says to check the clock
/// and the plays stay in the log
#[test]
fn a_day_ahead_asks_to_check_the_clock() {
    let env = Env::new();
    let root = scratch("day-ahead");
    let vol = root.join("IPOD");
    std::fs::create_dir_all(&vol).unwrap();
    let line = format!("Artist 0\tAlbum\tSong\t1\t200\tL\t{}\t\n", NOW + BERLIN_OFFSET + 2 * 86_400);
    std::fs::write(vol.join(".scrobbler.log"), format!("{HEADER}{line}")).unwrap();
    let r = env.run(&vol, &root.join("data"), NOW, &NoHooks).unwrap();
    assert!(r.clock_ahead);
    assert!(r.warnings.iter().any(|w| w.contains("check the iPod's clock")), "{:?}", r.warnings);
    assert!(!r.log_emptied);
    assert!(log_of(&vol).contains("Artist 0"));
}

/// Review 1, polish: the history comes in several pages with a track playing
/// now on top; every page is read
#[test]
fn a_history_of_several_pages() {
    let env = Env::new();
    let (vol, data) = ipod("pages");
    {
        let mut st = env.mock.state();
        st.page_size = 7;
        st.now_playing = true;
    }
    let _ = env.run(&vol, &data, NOW, &Crash(Checkpoint::Answered { batch: 0 })).unwrap_err();
    let calls = env.mock.state().history_calls;
    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.found, 50);
    assert!(env.mock.state().history_calls - calls >= 8, "50 scrobbles, 7 a page");
    assert!(r.log_emptied, "{r:?}");
    env.assert_each_play_once();
}

/// Review 2, N1 (probe P10): a refused signature on the lookup falls back to
/// the unsigned call and names the cause
#[test]
fn a_refused_signed_lookup_falls_back_to_unsigned() {
    let env = Env::new();
    let (vol, data) = ipod("signed-13");
    env.mock.state().signed_history_error = Some(13);
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!(r.stop, None, "{:?}", r.stop);
    assert_eq!((r.accepted, r.unchecked), (PLAYS as usize - 1, 0));
    assert!(r.warnings.iter().any(|w| w.contains("signed lookup: Last.fm error 13")), "{:?}", r.warnings);
    assert!(r.log_emptied);
    env.assert_each_play_once();
}

/// Review 2, N1: a key refused by the unsigned call too stops the run, with
/// that error
#[test]
fn a_key_refused_by_both_lookups_stops_with_that_error() {
    let env = Env::new();
    let (vol, data) = ipod("both-26");
    let before = log_of(&vol);
    {
        let mut st = env.mock.state();
        st.signed_history_error = Some(26);
        st.unsigned_history_error = Some(26);
    }
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    match &r.stop {
        Some(Stop::ApiAccount(m)) => assert!(m.contains("error 26"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(env.mock.state().batches.is_empty());
    assert_eq!(log_of(&vol), before);
}

/// Review 2, N2 (probe P9): a backend error on the lookup alone doesn't block
/// sending: the history counts as unreadable
#[test]
fn a_lookup_backend_error_does_not_block_sending() {
    let env = Env::new();
    let (vol, data) = ipod("lookup-8");
    {
        let mut st = env.mock.state();
        st.signed_history_error = Some(8);
        st.unsigned_history_error = Some(8);
    }
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!(r.stop, None, "{:?}", r.stop);
    assert_eq!((r.accepted, r.unchecked), (PLAYS as usize - 1, PLAYS as usize - 1));
    assert!(r.warnings.iter().any(|w| w.contains("history couldn't be read")), "{:?}", r.warnings);
    assert!(r.log_emptied);
    env.assert_each_play_once();
}

/// Review 2, N2: the rate limit on the lookup stops the run (sending would
/// meet it too)
#[test]
fn a_rate_limited_lookup_stops() {
    let env = Env::new();
    let (vol, data) = ipod("lookup-29");
    env.mock.state().signed_history_error = Some(29);
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(matches!(r.stop, Some(Stop::Network(_))), "{:?}", r.stop);
    assert_eq!(r.unsent, PLAYS as usize);
    assert!(env.mock.state().batches.is_empty());
    assert!(!r.log_emptied);
}

/// Review 2, N3 (probe P11): plays logged far ahead wait by default; asked
/// to, the run sets them aside unsent so the log can be emptied
#[test]
fn plays_far_ahead_can_be_set_aside() {
    let env = Env::new();
    let root = scratch("year-ahead");
    let vol = root.join("IPOD");
    std::fs::create_dir_all(&vol).unwrap();
    let ahead = NOW + BERLIN_OFFSET + 365 * 86_400;
    let mut log = format!("{HEADER}Future Band\tAlbum\tLater\t1\t200\tL\t{ahead}\t\n");
    for i in 0..3 {
        log.push_str(&format!("Artist {i}\tAlbum\tSong {i}\t1\t200\tL\t{}\t\n", local_ts(i)));
    }
    std::fs::write(vol.join(".scrobbler.log"), &log).unwrap();
    let data = root.join("data");

    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!((r.accepted, r.in_future, r.discarded), (3, 1, 0));
    assert!(r.clock_ahead && !r.log_emptied);
    assert_eq!(r.clock_ahead_plays.len(), 1);
    assert_eq!((r.clock_ahead_plays[0].line_no, r.clock_ahead_plays[0].utc), (4, ahead - BERLIN_OFFSET));

    env.discard.set(true);
    let r = env.run(&vol, &data, NOW + 60, &NoHooks).unwrap();
    assert_eq!((r.discarded, r.in_future, r.accepted, r.already_sent), (1, 0, 0, 3));
    // Review 3, N9: the copy is promised for when the log is emptied
    assert!(
        r.warnings.iter().any(|w| w.contains("will be kept in the archive copy when the log is emptied")),
        "{:?}",
        r.warnings
    );
    assert!(r.log_emptied, "{r:?}");
    assert!(std::fs::read_to_string(r.archived_to.unwrap()).unwrap().contains("Future Band"));
    assert!(!env.mock.state().scrobbles.iter().any(|s| s.0 == "Future Band"), "never sent");
}

/// Review 2, N4: the batch is marked before every try, so `since` is its last
/// send, not the first try before minutes of pauses
#[test]
fn inflight_is_stamped_at_the_last_try() {
    let env = Env::new();
    let (vol, data) = ipod("last-try");
    {
        let mut st = env.mock.state();
        st.rate_limited = 3;
        st.retry_after = 60;
        st.drop_nth = Some(1);
    }
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert_eq!(r.uncertain, 50);
    // The answer was lost at about NOW + 180: at NOW + 400 they still wait
    let r = env.run(&vol, &data, NOW + 400, &NoHooks).unwrap();
    assert_eq!((r.uncertain, r.found), (50, 0));
    let r = env.run(&vol, &data, NOW + 600, &NoHooks).unwrap();
    assert_eq!(r.found, 50);
    assert!(r.log_emptied, "{r:?}");
    env.assert_each_play_once();
}

/// Review 2, N7: `unchecked` counts plays Last.fm accepted, not ones that
/// failed to go
#[test]
fn unchecked_counts_only_accepted_plays() {
    let env = Env::new();
    let (vol, data) = ipod("unchecked");
    {
        let mut st = env.mock.state();
        st.history_down = true;
        st.revoked = true;
    }
    let r = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    assert!(matches!(r.stop, Some(Stop::SignInAgain(_))), "{:?}", r.stop);
    assert_eq!((r.accepted, r.unchecked), (0, 0));
}

/// Review 2, N7: a lookup whose answer was lost is read again before the
/// history counts as unreadable
#[test]
fn an_unclear_lookup_answer_is_read_again() {
    let env = Env::new();
    let (vol, data) = ipod("lookup-lost");
    env.mock.state().rate_limit_after = Some(1);
    let _ = env.run(&vol, &data, NOW, &NoHooks).unwrap();
    {
        let mut st = env.mock.state();
        st.rate_limit_after = None;
        st.drop_history = 1;
    }
    let r = env.run(&vol, &data.with_file_name("data-b"), NOW + 3600, &NoHooks).unwrap();
    assert_eq!((r.found, r.unchecked), (50, 0));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(r.log_emptied, "{r:?}");
    env.assert_each_play_once();
}

/// A run that finds the data folder's lock held (an install's hold, taken in
/// the instant after the helper's own check) touches nothing and says the
/// words rw-lastfm-agent takes for "busy, again in a minute", not a failure
#[test]
fn a_held_lock_is_busy_and_touches_nothing() {
    let env = Env::new();
    let (vol, data) = ipod("held");
    let before = log_of(&vol);
    let hold = rw_lastfm::fsutil::RunLock::acquire(&data).unwrap();
    let e = env.run(&vol, &data, NOW, &NoHooks).unwrap_err();
    assert!(e.contains(rw_lastfm::fsutil::BUSY), "{e}");
    assert_eq!(log_of(&vol), before);
    assert!(env.mock.state().scrobbles.is_empty());
    drop(hold);
    assert!(env.run(&vol, &data, NOW, &NoHooks).unwrap().log_emptied);
}

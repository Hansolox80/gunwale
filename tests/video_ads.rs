//! What the script for YouTube takes out, and what it leaves alone. It runs in WebKit's own JavaScript
//! engine.
#![cfg(target_os = "linux")]

use gunwale::adblock::AdBlockConfig;
use gunwale::video_ads::{change, script};
use javascriptcore::{Context, ContextExt, ExceptionExt};

const MARK: u64 = 0xab;
/// A video with ads, a list of them, short videos with an ad among them, and a sample that YouTube
/// reads to see whether its answers arrive as they were.
const VIDEO: &str = r#"{"title":"v","adPlacements":[1],"adSlots":[2],"playerAds":[3],"adBreakHeartbeatParams":"Q"}"#;
const SHORTS: &str = r#"{"entries":[{"id":1},{"id":2,"command":{"reelWatchEndpoint":{"adClientParams":{"isAd":true}}}},{"id":3,"command":{"reelWatchEndpoint":{}}}]}"#;
const SAMPLE: &str = r#"{"adPlacements":true,"playerAds":true,"playerResponse":{"adSlots":true}}"#;

fn sites(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

/// What `code` gives in a page of `host` with the script and the `changes` that came later, inside a
/// page of `above` if there is one.
fn ran(host: &str, above: &str, paused: &[&str], changes: &[String], code: &str) -> String {
    // As an empty frame of a page: it has the origin, and no host.
    let (host, origin) = match host.strip_prefix("frame of ") {
        Some(page) => ("", format!("https://{page}")),
        None => (host, format!("https://{host}")),
    };
    let page = format!(
        "var window = this, document = {{}}, self = {{ origin: '{origin}' }}, location = {{ hostname: '{host}', ancestorOrigins: '{above}' ? ['{above}'] : [] }};
         var native = JSON.parse, answer = '';
         function Response(text) {{ this.text = text; }}
         Response.prototype.json = function () {{ return Promise.resolve(native(this.text)); }};
         function XMLHttpRequest(type, text) {{ this.responseType = type; this.text = text; }}
         Object.defineProperty(XMLHttpRequest.prototype, 'response', {{ configurable: true, enumerable: true, get: function () {{
             return this.responseType === 'json' ? this.kept || (this.kept = native(this.text)) : this.text; }} }});
         function tell(data) {{ answer = JSON.stringify(data); }}"
    );
    let context = Context::new();
    let first = script(MARK, &AdBlockConfig::default(), &sites(paused));
    let mut last = String::new();
    for code in [&page, &first].into_iter().chain(changes).map(String::as_str).chain([code, "answer"]) {
        last = context.evaluate(code).map(|a| a.to_string()).unwrap_or_default();
        if let Some(e) = context.exception() {
            panic!("{}\n{code}", e.report().unwrap_or_default());
        }
    }
    last
}

#[test]
fn ads_go_and_the_rest_stays() {
    let on = |code: String| ran("www.youtube.com", "", &[], &[], &code);
    let video = r#"{"title":"v"}"#;
    assert_eq!(on(format!("var ytInitialPlayerResponse = {VIDEO}; tell(ytInitialPlayerResponse)")), video);
    assert_eq!(on(format!("tell(JSON.parse('{VIDEO}'))")), video);
    assert_eq!(on(format!("new Response('{VIDEO}').json().then(tell)")), video);
    assert_eq!(on(format!("tell(new XMLHttpRequest('json', '{VIDEO}').response)")), video);
    assert_eq!(on("var asked = new XMLHttpRequest('json', '{}'); tell(asked.response === asked.response)".into()), "true");
    assert_eq!(on(format!("tell(new XMLHttpRequest('', '{VIDEO}').response === '{VIDEO}')")), "true", "text is left as it is");
    assert_eq!(on(format!("tell(JSON.parse('{{\"playerResponse\":{VIDEO}}}'))")), format!(r#"{{"playerResponse":{video}}}"#));
    assert_eq!(on(format!("tell(JSON.parse('[1,null,{{\"playerResponse\":{VIDEO}}}]'))")), format!(r#"[1,null,{{"playerResponse":{video}}}]"#));
    let shorts = r#"{"entries":[{"id":1},{"id":3,"command":{"reelWatchEndpoint":{}}}]}"#;
    assert_eq!(on(format!("tell(JSON.parse('{SHORTS}'))")), shorts);
    // What a page is told ahead of the next video, as short ones have it in December 2026.
    let ahead = |kind: &str, video: &str| format!(r#"{{"{kind}":{{"unserializedPrefetchData":{{"playerResponse":{video}}}}}}}"#);
    let (long, short) = (|video| format!(r#"{{"endpoint":{}}}"#, ahead("watchEndpoint", video)), |video| {
        format!(r#"{{"entries":[{{"command":{}}},{{}},null]}}"#, ahead("reelWatchEndpoint", video))
    });
    assert_eq!(on(format!("tell(JSON.parse('{}'))", long(VIDEO))), long(video));
    assert_eq!(on(format!("tell(JSON.parse('{}'))", short(VIDEO))), short(video));
    assert_eq!(on(format!("var ytInitialReelWatchSequenceResponse = {SHORTS}; tell(ytInitialReelWatchSequenceResponse)")), shorts);
    assert_eq!(on(format!("tell(JSON.parse('{SAMPLE}'))")), SAMPLE);
    for other in ["null", "7", r#""adSlots""#, "[]", r#"{"a":[{"adSlots":[1]}]}"#] {
        assert_eq!(on(format!("tell(JSON.parse('{other}'))")), other);
    }
    assert_eq!(on("var said = ''; try { JSON.parse('{') } catch (e) { said = e.name } tell(said)".into()), r#""SyntaxError""#);
    assert_eq!(on("tell(JSON.parse('{\"a\":1}', function (k, v) { return k ? v + 1 : v; }))".into()), r#"{"a":2}"#);
}

fn taken(host: &str, above: &str, paused: &[&str], changes: &[String]) -> bool {
    !ran(host, above, paused, changes, &format!("tell(JSON.parse('{VIDEO}'))")).contains("adSlots")
}

#[test]
fn it_works_only_where_the_blocker_does() {
    for host in ["www.youtube.com", "youtube.com", "m.youtube.com", "music.youtube.com", "www.youtube-nocookie.com"] {
        assert!(taken(host, "", &[], &[]), "{host}");
        assert!(taken(host, "https://news.example", &[], &[]), "{host} inside another site");
    }
    // The owners of channels set their own ads in the first one.
    for host in ["studio.youtube.com", "notyoutube.com", "youtube.com.evil.example", "example.com", ""] {
        assert!(!taken(host, "", &[], &[]), "{host}");
    }
    assert!(taken("frame of www.youtube.com", "https://www.youtube.com", &[], &[]), "an empty frame of its page");
    assert!(!taken("frame of www.youtube.com", "https://www.youtube.com", &["youtube.com"], &[]));
    assert!(!taken("frame of example.com", "https://example.com", &[], &[]));
    assert!(!taken("www.youtube.com", "", &["youtube.com"], &[]));
    assert!(!taken("www.youtube.com", "https://www.news.example:8443", &["news.example"], &[]));
    assert!(taken("www.youtube.com", "https://news.example", &["youtube.com"], &[]), "the site around the player decides");
}

#[test]
fn an_open_view_follows_a_change() {
    let on = |paused: &[&str]| change(MARK, &AdBlockConfig::default(), &sites(paused));
    let off = change(MARK, &AdBlockConfig { enabled: false, ..Default::default() }, &[]);
    let (page, news) = ("www.youtube.com", "https://news.example");
    assert!(!taken(page, "", &[], &[on(&["youtube.com"])]), "paused");
    assert!(taken(page, "", &[], &[on(&["youtube.com"]), on(&[])]), "and on again");
    assert!(taken(page, "", &["youtube.com"], &[on(&[])]), "made while it was paused");
    assert!(!taken(page, "", &[], &[off]), "turned off");
    assert!(taken(page, "", &[], &[on(&["news.example"])]) && !taken(page, news, &[], &[on(&["news.example"])]));
    let marks = "tell(Object.getOwnPropertyNames(document))";
    assert_eq!(ran("example.com", "", &[], &[on(&[])], marks), "[]", "other sites see nothing of it");
    assert_eq!(ran(page, "", &[], &[], marks), "[]", "nor does YouTube before a change");
}

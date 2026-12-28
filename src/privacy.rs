//! Lightweight privacy protection suite.
//!
//! Covers privacy profiles (`Standard`, `Strict`, `Custom`), per-site
//! exceptions, tracking query-parameter stripping, HTTPS-Only upgrade rules,
//! native `Referer` trimming, and conditional JavaScript hardening.
//!
//! Everything here is pure Rust with zero runtime overhead when disabled:
//! [`build_protection_script`] emits only the blocks actually enabled for the
//! target host and returns an empty string (0 bytes) when no JS protection is
//! active.

use std::collections::{BTreeMap, HashSet};

use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::MAX_PAUSED_SITES;
use crate::navigation;

/// Maximum number of per-site privacy exceptions stored in config.
pub const MAX_SITE_EXCEPTIONS: usize = MAX_PAUSED_SITES;

/// High-level privacy preset shown in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PrivacyProfile {
    #[default]
    Standard,
    Strict,
    Custom,
}

/// Per-site overrides that relax individual protections on a specific host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SiteException {
    pub pause_adblock: bool,
    pub allow_fingerprinting: bool,
    pub allow_webgl: bool,
    pub allow_http: bool,
}

impl SiteException {
    /// True when no override is set (entry can be pruned from config).
    pub fn is_empty(&self) -> bool {
        !self.pause_adblock && !self.allow_fingerprinting && !self.allow_webgl && !self.allow_http
    }
}

/// User privacy configuration persisted under `config.json`'s `privacy` key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrivacySettings {
    pub profile: PrivacyProfile,
    pub ad_blocker: bool,
    /// Backward-compatible with Phase 2 `config.json` (`pausedSites`).
    pub paused_sites: Vec<String>,
    pub resist_fingerprinting: bool,
    pub block_webgl: bool,
    pub block_webgpu: bool,
    pub webrtc_ip_protection: bool,
    /// Calls go only through a relay, so that they tell nobody the public address. Off by default: few
    /// services have a relay, and calls don't start in the others.
    pub webrtc_relay_only: bool,
    pub block_hardware_sensors: bool,
    pub block_beacon_ping: bool,
    pub clipboard_permissions_guard: bool,
    pub https_only: bool,
    pub strip_tracking_params: bool,
    pub strict_referrer: bool,
    pub global_privacy_control: bool,
    pub do_not_track: bool,
    pub block_third_party_cookies: bool,
    /// Windows: ask Microsoft's SmartScreen about the pages that are opened. No profile turns it
    /// on, because it tells another company about them, and private windows never use it.
    pub smart_screen: bool,
    pub site_exceptions: BTreeMap<String, SiteException>,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self::standard()
    }
}

impl PrivacySettings {
    /// Balanced everyday defaults: ad/tracker blocking, tracking parameter
    /// stripping, strict referrer, GPC, WebRTC IP protection, beacon/ping
    /// guard and third-party cookie blocking, without breaking sites that rely
    /// on canvas/WebGL or plain HTTP. Sites may ask for permissions.
    pub fn standard() -> Self {
        Self {
            profile: PrivacyProfile::Standard,
            ad_blocker: true,
            paused_sites: Vec::new(),
            resist_fingerprinting: false,
            block_webgl: false,
            block_webgpu: false,
            webrtc_ip_protection: true,
            webrtc_relay_only: false,
            block_hardware_sensors: false,
            block_beacon_ping: true,
            clipboard_permissions_guard: false,
            https_only: false,
            strip_tracking_params: true,
            strict_referrer: true,
            global_privacy_control: true,
            do_not_track: false,
            block_third_party_cookies: true,
            smart_screen: false,
            site_exceptions: BTreeMap::new(),
        }
    }

    /// Maximum built-in hardening across every toggle.
    pub fn strict() -> Self {
        Self {
            profile: PrivacyProfile::Strict,
            ad_blocker: true,
            paused_sites: Vec::new(),
            resist_fingerprinting: true,
            block_webgl: true,
            block_webgpu: true,
            webrtc_ip_protection: true,
            webrtc_relay_only: true,
            block_hardware_sensors: true,
            block_beacon_ping: true,
            clipboard_permissions_guard: true,
            https_only: true,
            strip_tracking_params: true,
            strict_referrer: true,
            global_privacy_control: true,
            do_not_track: true,
            block_third_party_cookies: true,
            smart_screen: false,
            site_exceptions: BTreeMap::new(),
        }
    }

    /// Hardened defaults used by Private Windows: enables fingerprinting
    /// resistance, HTTPS-Only, hardware sensor blocking and DNT while leaving
    /// WebGL/WebGPU enabled so everyday sites still render cleanly unless the
    /// user explicitly toggles them off.
    pub fn private_window_defaults() -> Self {
        Self {
            profile: PrivacyProfile::Custom,
            ad_blocker: true,
            paused_sites: Vec::new(),
            resist_fingerprinting: true,
            block_webgl: false,
            block_webgpu: false,
            webrtc_ip_protection: true,
            webrtc_relay_only: true,
            block_hardware_sensors: true,
            block_beacon_ping: true,
            clipboard_permissions_guard: true,
            https_only: true,
            strip_tracking_params: true,
            strict_referrer: true,
            global_privacy_control: true,
            do_not_track: true,
            block_third_party_cookies: true,
            smart_screen: false,
            site_exceptions: BTreeMap::new(),
        }
    }

    /// Apply a preset profile while preserving `paused_sites`,
    /// `site_exceptions` and `smart_screen`.
    pub fn apply_profile(&mut self, profile: PrivacyProfile) {
        let preset = match profile {
            PrivacyProfile::Standard => Self::standard(),
            PrivacyProfile::Strict => Self::strict(),
            PrivacyProfile::Custom => {
                self.profile = PrivacyProfile::Custom;
                return;
            }
        };
        let paused_sites = std::mem::take(&mut self.paused_sites);
        let site_exceptions = std::mem::take(&mut self.site_exceptions);
        let smart_screen = self.smart_screen;
        *self = preset;
        self.smart_screen = smart_screen;
        self.paused_sites = paused_sites;
        self.site_exceptions = site_exceptions;
    }

    /// Infer which profile the current toggle combination matches.
    pub fn detect_profile(&self) -> PrivacyProfile {
        if self.toggles_match(&Self::standard()) {
            PrivacyProfile::Standard
        } else if self.toggles_match(&Self::strict()) {
            PrivacyProfile::Strict
        } else {
            PrivacyProfile::Custom
        }
    }

    /// Whether both have the same protections on, whatever they allow for single sites.
    pub fn toggles_match(&self, other: &Self) -> bool {
        self.ad_blocker == other.ad_blocker
            && self.resist_fingerprinting == other.resist_fingerprinting
            && self.block_webgl == other.block_webgl
            && self.block_webgpu == other.block_webgpu
            && self.webrtc_ip_protection == other.webrtc_ip_protection
            && self.webrtc_relay_only == other.webrtc_relay_only
            && self.block_hardware_sensors == other.block_hardware_sensors
            && self.block_beacon_ping == other.block_beacon_ping
            && self.clipboard_permissions_guard == other.clipboard_permissions_guard
            && self.https_only == other.https_only
            && self.strip_tracking_params == other.strip_tracking_params
            && self.strict_referrer == other.strict_referrer
            && self.global_privacy_control == other.global_privacy_control
            && self.do_not_track == other.do_not_track
            && self.block_third_party_cookies == other.block_third_party_cookies
    }

    /// Normalise and validate host lists, prune empty exceptions, synchronise
    /// `paused_sites` with `site_exceptions[host].pause_adblock` and keep
    /// `profile` aligned with the active toggles.
    pub fn sanitize(&mut self) {
        let raw_exceptions = std::mem::take(&mut self.site_exceptions);
        let mut clean_exceptions: BTreeMap<String, SiteException> = BTreeMap::new();
        for (host, ex) in raw_exceptions {
            if ex.is_empty() {
                continue;
            }
            let Some(key) = normalize_host(&host) else {
                continue;
            };
            if !clean_exceptions.contains_key(&key) && clean_exceptions.len() >= MAX_SITE_EXCEPTIONS {
                continue;
            }
            let entry = clean_exceptions.entry(key).or_default();
            entry.pause_adblock |= ex.pause_adblock;
            entry.allow_fingerprinting |= ex.allow_fingerprinting;
            entry.allow_webgl |= ex.allow_webgl;
            entry.allow_http |= ex.allow_http;
        }

        let raw_paused = std::mem::take(&mut self.paused_sites);
        let mut clean_paused: Vec<String> = Vec::new();
        for host in raw_paused {
            let Some(key) = normalize_host(&host) else {
                continue;
            };
            if !clean_paused.contains(&key) && clean_paused.len() < MAX_SITE_EXCEPTIONS {
                clean_paused.push(key);
            }
        }

        // Phase 2 `paused_sites` -> Phase 3 `site_exceptions`.
        for host in &clean_paused {
            if clean_exceptions.contains_key(host) || clean_exceptions.len() < MAX_SITE_EXCEPTIONS {
                clean_exceptions.entry(host.clone()).or_default().pause_adblock = true;
            }
        }

        // Phase 3 `site_exceptions` -> Phase 2 `paused_sites`.
        for (host, ex) in &clean_exceptions {
            if ex.pause_adblock && !clean_paused.contains(host) && clean_paused.len() < MAX_SITE_EXCEPTIONS {
                clean_paused.push(host.clone());
            }
        }

        clean_exceptions.retain(|_, ex| !ex.is_empty());

        self.paused_sites = clean_paused;
        self.site_exceptions = clean_exceptions;
        let detected = self.detect_profile();
        if self.profile != detected {
            self.profile = detected;
        }
    }

    /// Return the effective per-site exception for `host` (normalising `www.`).
    pub fn exception_for(&self, host: &str) -> SiteException {
        let Some(key) = normalize_host(host) else {
            return SiteException::default();
        };
        let mut ex = lookup_exception(&self.site_exceptions, &key);
        if !ex.pause_adblock && self.paused_sites.iter().any(|h| normalize_host(h).as_deref() == Some(key.as_str())) {
            ex.pause_adblock = true;
        }
        ex
    }

    /// Set or clear the per-site exception for `host`, keeping `paused_sites`
    /// in sync.
    pub fn set_site_exception(&mut self, host: &str, ex: SiteException) {
        let Some(key) = normalize_host(host) else {
            return;
        };
        // Remove any legacy un-normalised alias entries for this host.
        let alias_keys: Vec<String> = self
            .site_exceptions
            .keys()
            .filter(|k| k.as_str() != key.as_str() && normalize_host(k).as_deref() == Some(key.as_str()))
            .cloned()
            .collect();
        for alias in alias_keys {
            self.site_exceptions.remove(&alias);
        }

        if ex.is_empty() {
            self.site_exceptions.remove(&key);
            self.paused_sites.retain(|h| normalize_host(h).as_deref() != Some(key.as_str()));
            return;
        }

        if self.site_exceptions.contains_key(&key) || self.site_exceptions.len() < MAX_SITE_EXCEPTIONS {
            if ex.pause_adblock {
                if !self.paused_sites.iter().any(|h| normalize_host(h).as_deref() == Some(key.as_str()))
                    && self.paused_sites.len() < MAX_SITE_EXCEPTIONS
                {
                    self.paused_sites.push(key.clone());
                }
            } else {
                self.paused_sites.retain(|h| normalize_host(h).as_deref() != Some(key.as_str()));
            }
            self.site_exceptions.insert(key, ex);
        }
    }

    /// True if ad blocking is paused on the site identified by `url` (accepts
    /// either a full URL or a bare host name).
    pub fn is_adblock_paused(&self, url: &str) -> bool {
        let Some(host) = extract_host(url) else {
            return false;
        };
        self.exception_for(&host).pause_adblock
    }

    /// True if fingerprinting protection should be injected for `host`.
    pub fn is_fingerprinting_protected(&self, host: Option<&str>) -> bool {
        self.resist_fingerprinting && !host.is_some_and(|h| self.exception_for(h).allow_fingerprinting)
    }

    /// True if calls on `host` go only through a relay. A site that may see the details of the device
    /// may also connect directly.
    pub fn is_relay_only(&self, host: Option<&str>) -> bool {
        self.webrtc_relay_only && !host.is_some_and(|h| self.exception_for(h).allow_fingerprinting)
    }

    /// True if WebGL should be blocked for `host`.
    pub fn is_webgl_blocked(&self, host: Option<&str>) -> bool {
        self.block_webgl && !host.is_some_and(|h| self.exception_for(h).allow_webgl)
    }

    /// True if plain HTTP is allowed for `host` under the current HTTPS-Only
    /// setting, local-host exemption, temporary session allowlist and per-site
    /// exceptions.
    pub fn is_http_allowed(&self, host: &str, temp_allowed: &HashSet<String>) -> bool {
        if !self.https_only || navigation::is_local_host(host) {
            return true;
        }
        let Some(key) = normalize_host(host) else {
            return false;
        };
        host_in_set(&key, temp_allowed) || self.exception_for(&key).allow_http
    }
}

/// Normalise a host key: trim, strip trailing dots, lowercase, strip leading
/// `www.` prefixes, and validate hostname characters and length.
pub fn normalize_host(host: &str) -> Option<String> {
    let trimmed = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let normalized = trimmed.trim_start_matches("www.");
    if normalized.is_empty()
        || normalized.len() > 253
        || normalized.starts_with('.')
        || !normalized.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
    {
        return None;
    }
    Some(normalized.to_string())
}

fn extract_host(url_or_host: &str) -> Option<String> {
    if let Ok(parsed) = Url::parse(url_or_host) {
        return parsed.host_str().and_then(normalize_host);
    }
    normalize_host(url_or_host)
}

fn lookup_exception(exceptions: &BTreeMap<String, SiteException>, normalized_host: &str) -> SiteException {
    if let Some(ex) = exceptions.get(normalized_host) {
        return ex.clone();
    }
    let mut merged = SiteException::default();
    for (k, ex) in exceptions {
        if normalize_host(k).as_deref() == Some(normalized_host) {
            merged.pause_adblock |= ex.pause_adblock;
            merged.allow_fingerprinting |= ex.allow_fingerprinting;
            merged.allow_webgl |= ex.allow_webgl;
            merged.allow_http |= ex.allow_http;
        }
    }
    merged
}

fn host_in_set(normalized_host: &str, set: &HashSet<String>) -> bool {
    if set.contains(normalized_host) {
        return true;
    }
    set.iter().any(|h| normalize_host(h).as_deref() == Some(normalized_host))
}

/// Exact-match tracking query parameters (all lowercase).
const TRACKING_PARAMS: &[&str] = &[
    "fbclid",
    "gclid",
    "gbraid",
    "wbraid",
    "dclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "igsh",
    "si",
    "_hsenc",
    "_hsmi",
    "yclid",
    "twclid",
    "ttclid",
    "mkt_tok",
    "oly_enc_id",
    "oly_anon_id",
    "vero_id",
    "vero_conv",
    "s_cid",
    "spm",
    "ref_src",
    "ref_url",
    "wickedid",
    "epik",
    "sc_cid",
    "_openstat",
    "rb_clickid",
    "guccounter",
    "guce_referrer",
    "guce_referrer_sig",
];

fn is_tracking_param(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.starts_with("utm_") || TRACKING_PARAMS.contains(&lower.as_str())
}

/// Strip known tracking query parameters from `http://` and `https://` URLs.
///
/// Preserves functional query parameters, percent-encoding, path and fragment.
/// Leaves non-HTTP(S) schemes and unparseable strings untouched.
pub fn strip_tracking_params(url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else {
        return url.to_string();
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return url.to_string();
    }
    let Some(raw_query) = parsed.query() else {
        return url.to_string();
    };

    let mut kept: Vec<&str> = Vec::new();
    let mut changed = false;

    for segment in raw_query.split('&') {
        if segment.is_empty() {
            continue;
        }
        let raw_key = segment.split_once('=').map_or(segment, |(k, _)| k);
        let decoded_key = percent_decode_str(raw_key).decode_utf8_lossy();
        if is_tracking_param(&decoded_key) {
            changed = true;
        } else {
            kept.push(segment);
        }
    }

    if !changed {
        return url.to_string();
    }

    if kept.is_empty() {
        parsed.set_query(None);
    } else {
        let joined = kept.join("&");
        parsed.set_query(Some(&joined));
    }
    parsed.into()
}

/// If HTTPS-Only mode should upgrade `url` from `http://` to `https://`,
/// return the upgraded URL; otherwise return `None`.
pub fn https_upgrade_target(
    url: &str,
    https_only: bool,
    temp_allowed_hosts: &HashSet<String>,
    exceptions: &BTreeMap<String, SiteException>,
) -> Option<String> {
    if !https_only {
        return None;
    }
    let mut parsed = Url::parse(url).ok()?;
    if parsed.scheme() != "http" {
        return None;
    }
    let host = parsed.host_str()?;
    if navigation::is_local_host(host) {
        return None;
    }
    let key = normalize_host(host)?;
    if host_in_set(&key, temp_allowed_hosts) || lookup_exception(exceptions, &key).allow_http {
        return None;
    }
    parsed.set_scheme("https").ok()?;
    Some(parsed.into())
}

/// Compute the outbound `Referer` header for navigating or requesting `to_url`
/// from `from_url`.
///
/// * Non-HTTP(S) origins never send a `Referer`.
/// * HTTPS -> HTTP downgrades always omit the `Referer`.
/// * Same-origin navigations keep the full URL (without fragment/credentials).
/// * Cross-origin navigations send only `scheme://host[:port]/` when `strict`
///   is enabled, or the full sanitised URL otherwise.
pub fn referrer_for_navigation(from_url: &str, to_url: &str, strict: bool) -> Option<String> {
    let mut from = Url::parse(from_url).ok()?;
    let to = Url::parse(to_url).ok()?;
    if !matches!(from.scheme(), "http" | "https") || !matches!(to.scheme(), "http" | "https") {
        return None;
    }
    if from.scheme() == "https" && to.scheme() == "http" {
        return None;
    }

    from.set_fragment(None);
    let _ = from.set_username("");
    let _ = from.set_password(None);

    if from.origin() == to.origin() || !strict {
        return Some(from.into());
    }

    let origin = from.origin();
    if !origin.is_tuple() {
        return None;
    }
    Some(format!("{}/", origin.ascii_serialization()))
}

/// The page where people sign in to Google and YouTube. It refuses the sign-in ("This browser or app
/// may not be secure") when details of the device look made up, and there the person says who they are
/// anyway. So the details stay as they are, but only while that page is the one of the tab or window:
/// many sites have a frame of it, which learns nothing more than before. The script of each page looks
/// where it is, because a view keeps its script when it goes from one site to another.
pub const SIGN_IN_OF_GOOGLE: &str = "accounts.google.com";

/// Build the minimal JavaScript protection payload for `settings` and `host`.
///
/// Only blocks that are enabled (and not exempted on `host`) are emitted. When
/// no JS-based protection is active, returns an empty string (0 bytes).
pub fn build_protection_script(settings: &PrivacySettings, host: Option<&str>, session_seed: u64) -> String {
    let resist_fp = settings.is_fingerprinting_protected(host);
    let block_webgl = settings.is_webgl_blocked(host);
    let block_webgpu = settings.block_webgpu;
    let webrtc_ip = settings.webrtc_ip_protection;
    let block_sensors = settings.block_hardware_sensors;
    let block_beacon = settings.block_beacon_ping;
    let clipboard_guard = settings.clipboard_permissions_guard;
    let gpc = settings.global_privacy_control;
    let dnt = settings.do_not_track;
    let strict_ref = settings.strict_referrer;

    if !(resist_fp
        || block_webgl
        || block_webgpu
        || webrtc_ip
        || block_sensors
        || block_beacon
        || clipboard_guard
        || gpc
        || dnt
        || strict_ref)
    {
        return String::new();
    }

    let mut body = String::with_capacity(2048);

    // Emit shared property-definition helpers only if at least one block uses them.
    if resist_fp || block_webgpu || block_sensors || gpc || dnt {
        body.push_str(JS_HELPERS);
    }

    if resist_fp {
        let seed_lo = (session_seed & 0xffff_ffff) as u32;
        let seed_hi = (session_seed >> 32) as u32;
        // An empty frame has the origin of its page, but no address of its own. A frame can't read where
        // the page around it is when that is another site.
        body.push_str(&format!(
            "var org=(typeof origin===\"string\"&&origin)||(typeof location!==\"undefined\"&&location.origin)||\"\",page=\"\";\
try{{page=top.location.origin;}}catch(e){{}}\
if(page!==\"https://{SIGN_IN_OF_GOOGLE}\"){{\
var seedA={seed_lo}>>>0,seedB={seed_hi}>>>0;\
var h1=(seedA^0x9e3779b9)>>>0,h2=(seedB^0x85ebca6b)>>>0;\
for(var i=0;i<org.length;i++){{var ch=org.charCodeAt(i);h1=Math.imul(h1^ch,0x5bd1e995)>>>0;h2=Math.imul(h2^ch,0x27d4eb2d)>>>0;}}\
h1=(h1^(h1>>>13))>>>0;h2=(h2^(h2>>>15))>>>0;\
function prng(n){{var x=(h1^Math.imul(((n|0)+h2)|0,0x9e3779b9))>>>0;x=Math.imul(x^(x>>>16),0x85ebca6b)>>>0;x=Math.imul(x^(x>>>13),0xc2b2ae35)>>>0;return((x^(x>>>16))>>>0)/4294967296;}}\
function noiseBit(n){{return prng(n)<0.5?-1:1;}}"
        ));
        body.push_str(JS_FP_CANVAS);
        body.push_str(JS_FP_AUDIO);
        body.push_str(JS_FP_HARDWARE);
        if !block_webgl {
            body.push_str(JS_FP_WEBGL_MASK);
        }
        body.push('}');
    }

    if block_webgl {
        body.push_str(JS_BLOCK_WEBGL);
    }

    if block_webgpu {
        body.push_str(JS_BLOCK_WEBGPU);
    }

    if webrtc_ip {
        body.push_str(if settings.is_relay_only(host) { "var relayOnly=true;" } else { "var relayOnly=false;" });
        body.push_str(JS_WEBRTC_PROTECT);
    }

    if block_sensors {
        body.push_str(JS_BLOCK_SENSORS);
    }

    if block_beacon {
        body.push_str(JS_BLOCK_BEACON_PING);
    }

    if clipboard_guard {
        body.push_str(JS_CLIPBOARD_PERMISSIONS);
    }

    if gpc {
        body.push_str(JS_GPC);
    }

    if dnt {
        body.push_str(JS_DNT);
    }

    if strict_ref {
        body.push_str(JS_STRICT_REFERRER);
    }

    format!("(function(){{\"use strict\";{body}}})();")
}

const JS_HELPERS: &str = r#"function defVal(o,p,v){if(!o)return;try{Object.defineProperty(o,p,{get:function(){return v;},configurable:true});}catch(_){}}function defNav(p,v){var done=false;try{if(typeof Navigator!=="undefined"&&Navigator.prototype){Object.defineProperty(Navigator.prototype,p,{get:function(){return v;},configurable:true});done=true;}}catch(_){}if(!done||(typeof navigator!=="undefined"&&Object.prototype.hasOwnProperty.call(navigator,p))){try{if(typeof navigator!=="undefined")Object.defineProperty(navigator,p,{get:function(){return v;},configurable:true});}catch(_){}}}"#;

const JS_FP_CANVAS: &str = r#"try{if(typeof CanvasRenderingContext2D!=="undefined"&&typeof HTMLCanvasElement!=="undefined"){var origGID=CanvasRenderingContext2D.prototype.getImageData;var origTDU=HTMLCanvasElement.prototype.toDataURL;var origTB=HTMLCanvasElement.prototype.toBlob;var farble=function(d){if(!d||d.length<4)return;var px=d.length>>>2;var count=px<8?px:8;var step=Math.max(1,Math.floor(px/count));for(var k=0;k<count;k++){var idx=((k*step+(h1%step))%px)*4;var ch=(k+(h2&3))%3;var v=d[idx+ch];var delta=noiseBit(k*7+ch);d[idx+ch]=v===0?1:(v===255?254:v+delta);if(d[idx+3]===0)d[idx+3]=1;}};var cloneCanvas=function(src){var w=src.width|0,h=src.height|0;if(w<=0||h<=0||w*h>16777216)return null;var c=document.createElement("canvas");c.width=w;c.height=h;var ctx=c.getContext("2d");if(!ctx)return null;ctx.drawImage(src,0,0);var pw=w<64?w:64,ph=h<64?h:64;var img=origGID.call(ctx,0,0,pw,ph);farble(img.data);ctx.putImageData(img,0,0);return c;};if(typeof origGID==="function"){CanvasRenderingContext2D.prototype.getImageData=function(){var img=origGID.apply(this,arguments);try{farble(img.data);}catch(_){}return img;};}if(typeof origTDU==="function"){HTMLCanvasElement.prototype.toDataURL=function(){try{var c=cloneCanvas(this);if(c)return origTDU.apply(c,arguments);}catch(_){}return origTDU.apply(this,arguments);};}if(typeof origTB==="function"){HTMLCanvasElement.prototype.toBlob=function(){try{var c=cloneCanvas(this);if(c)return origTB.apply(c,arguments);}catch(_){}return origTB.apply(this,arguments);};}}}catch(_){}"#;

const JS_FP_AUDIO: &str = r#"try{if(typeof AudioBuffer!=="undefined"&&AudioBuffer.prototype&&typeof AudioBuffer.prototype.getChannelData==="function"){var origGCD=AudioBuffer.prototype.getChannelData;var seenBuf=typeof WeakMap!=="undefined"?new WeakMap():null;AudioBuffer.prototype.getChannelData=function(ch){var data=origGCD.apply(this,arguments);try{var mask=seenBuf?(seenBuf.get(this)||0):0;var bit=1<<(ch&30);if(!(mask&bit)&&data&&data.length){if(seenBuf)seenBuf.set(this,mask|bit);var step=Math.max(1,Math.floor(data.length/64));for(var i=0;i<data.length;i+=step){data[i]+=(prng(i+((ch|0)*31))-0.5)*1e-6;}}}catch(_){}return data;};}}catch(_){}try{if(typeof AnalyserNode!=="undefined"&&AnalyserNode.prototype){if(typeof AnalyserNode.prototype.getFloatFrequencyData==="function"){var origGFF=AnalyserNode.prototype.getFloatFrequencyData;AnalyserNode.prototype.getFloatFrequencyData=function(arr){var r=origGFF.apply(this,arguments);try{if(arr&&arr.length){var step=Math.max(1,Math.floor(arr.length/32));for(var i=0;i<arr.length;i+=step){if(isFinite(arr[i]))arr[i]+=(prng(i+101)-0.5)*1e-6;}}}catch(_){}return r;};}if(typeof AnalyserNode.prototype.getByteFrequencyData==="function"){var origGBF=AnalyserNode.prototype.getByteFrequencyData;AnalyserNode.prototype.getByteFrequencyData=function(arr){var r=origGBF.apply(this,arguments);try{if(arr&&arr.length){var step=Math.max(1,Math.floor(arr.length/32));for(var i=0;i<arr.length;i+=step){var v=arr[i];if(v>0&&v<255)arr[i]=v+noiseBit(i+211);}}}catch(_){}return r;};}}}catch(_){}"#;

/// `navigator.plugins` stays as it is. Every browser that shows PDF files gives the same five names, so
/// it tells nobody apart, and sites take an empty list for a program without a person.
const JS_FP_HARDWARE: &str = r#"try{defNav("hardwareConcurrency",4);defNav("deviceMemory",8);if(typeof Screen!=="undefined"&&Screen.prototype){defVal(Screen.prototype,"colorDepth",24);defVal(Screen.prototype,"pixelDepth",24);}else if(typeof screen!=="undefined"){defVal(screen,"colorDepth",24);defVal(screen,"pixelDepth",24);}if(typeof Performance!=="undefined"&&Performance.prototype&&typeof Performance.prototype.now==="function"){var origNow=Performance.prototype.now;Performance.prototype.now=function(){return Math.round(origNow.call(this)*10)/10;};}else if(typeof performance!=="undefined"&&typeof performance.now==="function"){var origPerfNow=performance.now.bind(performance);performance.now=function(){return Math.round(origPerfNow()*10)/10;};}}catch(_){}"#;

const JS_FP_WEBGL_MASK: &str = r#"try{var maskGL=function(Ctor){if(!Ctor||!Ctor.prototype||typeof Ctor.prototype.getParameter!=="function")return;var origGP=Ctor.prototype.getParameter;Ctor.prototype.getParameter=function(p){if(p===0x9245)return "Generic";if(p===0x9246)return "Generic Renderer";return origGP.apply(this,arguments);};};if(typeof WebGLRenderingContext!=="undefined")maskGL(WebGLRenderingContext);if(typeof WebGL2RenderingContext!=="undefined")maskGL(WebGL2RenderingContext);}catch(_){}"#;

const JS_BLOCK_WEBGL: &str = r#"try{var blockGL=function(Ctor){if(!Ctor||!Ctor.prototype||typeof Ctor.prototype.getContext!=="function")return;var origGC=Ctor.prototype.getContext;Ctor.prototype.getContext=function(t){if(typeof t==="string"&&/webgl/i.test(t))return null;return origGC.apply(this,arguments);};};if(typeof HTMLCanvasElement!=="undefined")blockGL(HTMLCanvasElement);if(typeof OffscreenCanvas!=="undefined")blockGL(OffscreenCanvas);}catch(_){}"#;

const JS_BLOCK_WEBGPU: &str = r#"try{defNav("gpu",undefined);}catch(_){}"#;

/// Leaves out of what a page learns the addresses of this computer in the local network. The calls
/// themselves go on using them.
const JS_WEBRTC_PROTECT: &str = r#"try{var localCand=/(?:typ\s+host\b|\.local\b)/i;var localAddr=/(?:\b(?:10\.\d{1,3}\.\d{1,3}\.\d{1,3}|127\.\d{1,3}\.\d{1,3}\.\d{1,3}|169\.254\.\d{1,3}\.\d{1,3}|192\.168\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}|f[cd][0-9a-f]{2}:|fe80:))/i;var clean=function(l){return l.replace(/ raddr \S+ rport \d+/i," raddr 0.0.0.0 rport 0");};var hideCand=function(ev){var c=ev&&ev.candidate;if(!c||typeof c.candidate!=="string"||!c.candidate)return true;if(localCand.test(c.candidate))return false;var text=clean(c.candidate);if(text!==c.candidate){try{Object.defineProperty(ev,"candidate",{value:new RTCIceCandidate({candidate:text,sdpMid:c.sdpMid,sdpMLineIndex:c.sdpMLineIndex,usernameFragment:c.usernameFragment})});}catch(_){return false;}}return true;};var stripSdp=function(desc){if(!desc||typeof desc.sdp!=="string")return desc;var sdp=desc.sdp.split("\r\n").filter(function(l){return !(l.indexOf("a=candidate:")===0&&localCand.test(l));}).map(function(l){return l.indexOf("a=candidate:")===0?clean(l):/^(?:c=|a=rtcp:)/.test(l)&&localAddr.test(l)?l.replace(/IP[46] \S+/,"IP4 0.0.0.0"):l;}).join("\r\n");return {type:desc.type,sdp:sdp};};var patchedProtos=typeof WeakSet!=="undefined"?new WeakSet():null;var wrapPC=function(name){var Orig=window[name];if(typeof Orig!=="function")return;var WrappedPC=function(cfg,constraints){var next=cfg&&typeof cfg==="object"?Object.assign({},cfg):{};if(relayOnly)next.iceTransportPolicy="relay";return arguments.length>1?new Orig(next,constraints):new Orig(next);};WrappedPC.prototype=Orig.prototype;try{Object.setPrototypeOf(WrappedPC,Orig);}catch(_){}if(!patchedProtos||!patchedProtos.has(Orig.prototype)){if(patchedProtos)patchedProtos.add(Orig.prototype);if(typeof Orig.prototype.setConfiguration==="function"){var origSC=Orig.prototype.setConfiguration;Orig.prototype.setConfiguration=function(cfg){var next=cfg&&typeof cfg==="object"?Object.assign({},cfg):{};if(relayOnly)next.iceTransportPolicy="relay";return origSC.call(this,next);};}if(typeof Orig.prototype.addEventListener==="function"){var origAEL=Orig.prototype.addEventListener;Orig.prototype.addEventListener=function(type,fn,opts){if(type==="icecandidate"&&typeof fn==="function"){var wrapped=function(ev){if(!hideCand(ev))return;return fn.call(this,ev);};return origAEL.call(this,type,wrapped,opts);}return origAEL.apply(this,arguments);};}var desc=Object.getOwnPropertyDescriptor(Orig.prototype,"onicecandidate");if(desc&&desc.set){Object.defineProperty(Orig.prototype,"onicecandidate",{get:desc.get,set:function(fn){if(typeof fn!=="function")return desc.set.call(this,fn);return desc.set.call(this,function(ev){if(!hideCand(ev))return;return fn.call(this,ev);});},configurable:true});}["localDescription","currentLocalDescription","pendingLocalDescription"].forEach(function(prop){var d=Object.getOwnPropertyDescriptor(Orig.prototype,prop);if(d&&d.get){Object.defineProperty(Orig.prototype,prop,{get:function(){return stripSdp(d.get.call(this));},configurable:true});}});}try{Object.defineProperty(window,name,{value:WrappedPC,writable:true,configurable:true});}catch(_){}};wrapPC("RTCPeerConnection");wrapPC("webkitRTCPeerConnection");}catch(_){}"#;

const JS_BLOCK_SENSORS: &str = r#"try{var rejectSensor=function(){try{return Promise.reject(new DOMException("Blocked by privacy policy","NotAllowedError"));}catch(_){return Promise.reject(new Error("Blocked by privacy policy"));}};defNav("getBattery",rejectSensor);defNav("getGamepads",function(){return [];});defNav("usb",undefined);defNav("bluetooth",undefined);defNav("serial",undefined);defNav("hid",undefined);if(typeof window!=="undefined")defVal(window,"IdleDetector",undefined);var blockedEv={deviceorientation:1,deviceorientationabsolute:1,devicemotion:1};var wrapSensorAdd=function(target){if(!target||typeof target.addEventListener!=="function")return;var orig=target.addEventListener;target.addEventListener=function(type){if(typeof type==="string"&&blockedEv[type.toLowerCase()])return;return orig.apply(this,arguments);};};if(typeof EventTarget!=="undefined"&&EventTarget.prototype)wrapSensorAdd(EventTarget.prototype);if(typeof window!=="undefined"&&typeof window.addEventListener==="function"&&(typeof EventTarget==="undefined"||!EventTarget.prototype||window.addEventListener!==EventTarget.prototype.addEventListener))wrapSensorAdd(window);if(typeof window!=="undefined"){["ondeviceorientation","ondeviceorientationabsolute","ondevicemotion"].forEach(function(ev){try{Object.defineProperty(window,ev,{get:function(){return null;},set:function(){},configurable:true});}catch(_){}});}}catch(_){}"#;

const JS_BLOCK_BEACON_PING: &str = r#"try{var stripPing=function(ev){try{var t=ev&&ev.target;var el=t&&typeof t.closest==="function"?t.closest("a[ping],area[ping]"):null;if(el)el.removeAttribute("ping");}catch(_){}};if(typeof document!=="undefined"&&typeof document.addEventListener==="function"){document.addEventListener("click",stripPing,true);document.addEventListener("auxclick",stripPing,true);}if(typeof Navigator!=="undefined"&&Navigator.prototype&&typeof Navigator.prototype.sendBeacon==="function"){var origBeacon=Navigator.prototype.sendBeacon;var trackerRe=/(?:google-analytics\.com|googletagmanager\.com|doubleclick\.net|googlesyndication\.com|facebook\.com\/tr|connect\.facebook\.net|hotjar\.com|mixpanel\.com|segment\.(?:io|com)|amplitude\.com|sentry\.io|clarity\.ms|scorecardresearch\.com|quantserve\.com|fullstory\.com|heapanalytics\.com|newrelic\.com|nr-data\.net|datadoghq\.com|bugsnag\.com|branch\.io|appsflyer\.com|adjust\.com|taboola\.com|outbrain\.com|criteo\.(?:com|net)|adnxs\.com|pubmatic\.com|rubiconproject\.com|openx\.net|analytics\.tiktok\.com|px\.ads\.linkedin\.com|bat\.bing\.com|mc\.yandex\.ru|\/(?:beacon|collect|telemetry|pixel|track|analytics|ping|log_event)(?:[/?#]|$))/i;Navigator.prototype.sendBeacon=function(url){try{var abs=new URL(String(url),location.href).href;if(trackerRe.test(abs))return true;}catch(_){}return origBeacon.apply(this,arguments);};}}catch(_){}"#;

const JS_CLIPBOARD_PERMISSIONS: &str = r#"try{var lastGesture=0;var markGesture=function(e){if(e&&e.isTrusted)lastGesture=Date.now();};if(typeof window!=="undefined"&&typeof window.addEventListener==="function"){["pointerdown","mousedown","keydown","click","paste"].forEach(function(ev){try{window.addEventListener(ev,markGesture,true);}catch(_){}});}var hasGesture=function(){if(Date.now()-lastGesture<2000)return true;try{if(navigator.userActivation&&navigator.userActivation.isActive)return true;}catch(_){}return false;};var denyClip=function(){try{return Promise.reject(new DOMException("Clipboard read blocked","NotAllowedError"));}catch(_){return Promise.reject(new Error("Clipboard read blocked"));}};var wrapClip=function(obj){if(!obj)return;["read","readText"].forEach(function(m){if(typeof obj[m]!=="function")return;var orig=obj[m];obj[m]=function(){if(!hasGesture())return denyClip();return orig.apply(this,arguments);};});};if(typeof Clipboard!=="undefined"&&Clipboard.prototype)wrapClip(Clipboard.prototype);else if(typeof navigator!=="undefined"&&navigator.clipboard)wrapClip(navigator.clipboard);var denyGeo=function(errCb){if(typeof errCb==="function"){setTimeout(function(){try{errCb({code:1,PERMISSION_DENIED:1,POSITION_UNAVAILABLE:2,TIMEOUT:3,message:"Geolocation blocked"});}catch(_){}},0);}};var wrapGeo=function(obj){if(!obj)return;if(typeof obj.getCurrentPosition==="function"){obj.getCurrentPosition=function(_ok,err){denyGeo(err);};}if(typeof obj.watchPosition==="function"){obj.watchPosition=function(_ok,err){denyGeo(err);return 0;};}};if(typeof Geolocation!=="undefined"&&Geolocation.prototype)wrapGeo(Geolocation.prototype);else if(typeof navigator!=="undefined"&&navigator.geolocation)wrapGeo(navigator.geolocation);if(typeof Notification!=="undefined"){try{Notification.requestPermission=function(cb){if(typeof cb==="function"){try{cb("denied");}catch(_){}}return Promise.resolve("denied");};}catch(_){}try{Object.defineProperty(Notification,"permission",{get:function(){return "denied";},configurable:true});}catch(_){}}}catch(_){}"#;

const JS_GPC: &str = r#"try{defNav("globalPrivacyControl",true);}catch(_){}"#;

const JS_DNT: &str = r#"try{defNav("doNotTrack","1");}catch(_){}"#;

const JS_STRICT_REFERRER: &str = r#"try{var stricter={"no-referrer":1,"same-origin":1,"strict-origin":1,"strict-origin-when-cross-origin":1};var applyRef=function(){try{var parent=document.head||document.documentElement;if(!parent)return false;var metas=document.querySelectorAll("meta[name]");for(var i=0;i<metas.length;i++){var n=(metas[i].getAttribute("name")||"").trim().toLowerCase();if(n!=="referrer")continue;var c=(metas[i].getAttribute("content")||"").trim().toLowerCase();if(stricter[c])return true;}var m=document.createElement("meta");m.name="referrer";m.content="strict-origin-when-cross-origin";parent.appendChild(m);return true;}catch(_){return true;}};if(typeof document!=="undefined"&&!applyRef()){document.addEventListener("DOMContentLoaded",applyRef,{once:true});}}catch(_){}"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn all_off() -> PrivacySettings {
        PrivacySettings {
            profile: PrivacyProfile::Custom,
            ad_blocker: false,
            paused_sites: Vec::new(),
            resist_fingerprinting: false,
            block_webgl: false,
            block_webgpu: false,
            webrtc_ip_protection: false,
            webrtc_relay_only: false,
            block_hardware_sensors: false,
            block_beacon_ping: false,
            clipboard_permissions_guard: false,
            https_only: false,
            strip_tracking_params: false,
            strict_referrer: false,
            global_privacy_control: false,
            do_not_track: false,
            block_third_party_cookies: false,
            smart_screen: false,
            site_exceptions: BTreeMap::new(),
        }
    }

    #[test]
    fn strip_tracking_params_removes_known_trackers_and_preserves_functional_parts() {
        assert_eq!(
            strip_tracking_params(
                "https://example.com/article?id=42&utm_source=hn&UTM_MEDIUM=social&fbclid=abc&q=hello%20world#comments"
            ),
            "https://example.com/article?id=42&q=hello%20world#comments"
        );
        assert_eq!(
            strip_tracking_params("https://youtu.be/dQw4w9WgXcQ?si=tracker123&t=45"),
            "https://youtu.be/dQw4w9WgXcQ?t=45"
        );
        assert_eq!(
            strip_tracking_params("https://example.com/page?utm_campaign=spring&gclid=1&gbraid=2&wbraid=3&dclid=4"),
            "https://example.com/page"
        );
        // Fragment kept, no trailing `?`.
        assert_eq!(
            strip_tracking_params("https://example.com/post?mc_cid=1&mc_eid=2&guccounter=1&guce_referrer=a#top"),
            "https://example.com/post#top"
        );
        // All remaining listed trackers are stripped case-insensitively.
        let all_trackers = "https://example.com/p?keep=1&msclkid=1&igshid=1&igsh=1&_hsenc=1&_hsmi=1\
            &yclid=1&twclid=1&ttclid=1&mkt_tok=1&oly_enc_id=1&oly_anon_id=1&vero_id=1&vero_conv=1\
            &s_cid=1&spm=1&ref_src=1&ref_url=1&wickedid=1&epik=1&sc_cid=1&_openstat=1&rb_clickid=1\
            &guce_referrer_sig=1&utm_custom_tag=1&bare";
        assert_eq!(strip_tracking_params(all_trackers), "https://example.com/p?keep=1&bare");
    }

    #[test]
    fn strip_tracking_params_leaves_clean_and_non_http_urls_untouched() {
        let clean = "https://example.com/search?q=rust%20lang&page=2#results";
        assert_eq!(strip_tracking_params(clean), clean);
        assert_eq!(strip_tracking_params("gunwale://settings?utm_source=test"), "gunwale://settings?utm_source=test");
        assert_eq!(strip_tracking_params("about:blank"), "about:blank");
        assert_eq!(strip_tracking_params("file:///tmp/index.html?utm_source=x"), "file:///tmp/index.html?utm_source=x");
        assert_eq!(strip_tracking_params("not a url"), "not a url");
    }

    #[test]
    fn https_upgrade_rules_handle_public_local_temp_and_exceptions() {
        let temp = HashSet::new();
        let mut exceptions = BTreeMap::new();

        // Off -> never upgrades.
        assert_eq!(https_upgrade_target("http://example.com/a", false, &temp, &exceptions), None);
        // Already HTTPS or non-HTTP -> never upgrades.
        assert_eq!(https_upgrade_target("https://example.com/a", true, &temp, &exceptions), None);
        assert_eq!(https_upgrade_target("gunwale://settings", true, &temp, &exceptions), None);
        assert_eq!(https_upgrade_target("about:blank", true, &temp, &exceptions), None);

        // Public HTTP upgrades cleanly.
        assert_eq!(
            https_upgrade_target("http://example.com/path?x=1#sec", true, &temp, &exceptions).as_deref(),
            Some("https://example.com/path?x=1#sec")
        );
        assert_eq!(
            https_upgrade_target("http://8.8.8.8/test", true, &temp, &exceptions).as_deref(),
            Some("https://8.8.8.8/test")
        );

        // Local hosts are always bypassed.
        for local in [
            "http://localhost:3000/api",
            "http://app.localhost/dev",
            "http://127.0.0.1:8080/",
            "http://[::1]:8080/",
            "http://192.168.1.25/admin",
            "http://10.0.0.5/status",
            "http://172.16.0.10/dashboard",
            "http://printer.local/",
        ] {
            assert_eq!(https_upgrade_target(local, true, &temp, &exceptions), None, "{local} must not upgrade");
        }

        // Temp-allowed host bypasses (normalising www.).
        let mut temp = HashSet::new();
        temp.insert("legacy.example.org".to_string());
        assert_eq!(https_upgrade_target("http://www.legacy.example.org/login", true, &temp, &exceptions), None);

        // Permanent per-site exception bypasses.
        exceptions
            .insert("intranet.example.net".to_string(), SiteException { allow_http: true, ..SiteException::default() });
        assert_eq!(https_upgrade_target("http://www.intranet.example.net/", true, &HashSet::new(), &exceptions), None);
    }

    #[test]
    fn protection_script_is_empty_when_all_js_protections_are_disabled() {
        let mut s = all_off();
        // Non-JS flags do not inject any script.
        s.ad_blocker = true;
        s.https_only = true;
        s.strip_tracking_params = true;
        s.block_third_party_cookies = true;
        assert_eq!(build_protection_script(&s, Some("example.com"), 42), "");
    }

    #[test]
    fn protection_script_includes_only_enabled_blocks_and_respects_site_exceptions() {
        // Only GPC enabled -> tiny script, no canvas/audio/webrtc/webgl blocks.
        let mut s = all_off();
        s.global_privacy_control = true;
        let script = build_protection_script(&s, Some("example.com"), 123);
        assert!(script.starts_with("(function(){\"use strict\";"));
        assert!(script.ends_with("})();"));
        assert!(script.contains("globalPrivacyControl"));
        assert!(!script.contains("toDataURL"));
        assert!(!script.contains("RTCPeerConnection"));
        assert!(!script.contains("doNotTrack"));
        assert!(!script.contains("UNMASKED") && !script.contains("0x9245"));

        // Fingerprinting without WebGL block includes canvas/audio/hardware + WebGL vendor mask.
        let mut fp = all_off();
        fp.resist_fingerprinting = true;
        let fp_script = build_protection_script(&fp, Some("example.com"), 0x1234_5678_9abc_def0);
        assert!(fp_script.contains("toDataURL"));
        assert!(fp_script.contains("getChannelData"));
        assert!(fp_script.contains("hardwareConcurrency"));
        assert!(!fp_script.contains("plugins"), "an empty list looks like a program without a person");
        assert!(fp_script.contains("0x9245"));
        assert!(!fp_script.contains("/webgl/i"));
        assert!(!fp_script.contains("OffscreenCanvas"));

        // Site exception `allow_fingerprinting` suppresses the entire fingerprinting block -> 0 bytes.
        fp.set_site_exception(
            "www.example.com",
            SiteException { allow_fingerprinting: true, ..SiteException::default() },
        );
        assert_eq!(build_protection_script(&fp, Some("example.com"), 99), "");
        assert!(!build_protection_script(&fp, Some("other.com"), 99).is_empty());

        // Strict enables both fingerprinting and WebGL block -> WebGL getContext blocker is emitted,
        // while WebGL getParameter masking is omitted because WebGL is already blocked.
        let mut strict = PrivacySettings::strict();
        let strict_script = build_protection_script(&strict, Some("example.com"), 7);
        assert!(strict_script.contains("/webgl/i"));
        assert!(strict_script.contains("OffscreenCanvas"));
        assert!(!strict_script.contains("0x9245"));
        assert!(strict_script.contains("getBattery"));
        assert!(strict_script.contains("sendBeacon"));
        assert!(strict_script.contains("readText"));
        assert!(strict_script.contains("strict-origin-when-cross-origin"));

        // Allowing WebGL on a host in Strict removes getContext blocking and enables WebGL vendor mask.
        strict.set_site_exception("example.com", SiteException { allow_webgl: true, ..SiteException::default() });
        let relaxed_gl = build_protection_script(&strict, Some("www.example.com"), 7);
        assert!(!relaxed_gl.contains("/webgl/i"));
        assert!(!relaxed_gl.contains("OffscreenCanvas"));
        assert!(relaxed_gl.contains("0x9245"));
    }

    #[test]
    fn site_exceptions_sync_and_cap_cleanly() {
        let mut s = PrivacySettings::strict();
        s.set_site_exception(
            "WWW.Shop.Example.",
            SiteException { pause_adblock: true, allow_webgl: true, ..Default::default() },
        );
        assert!(s.is_adblock_paused("https://shop.example/cart"));
        assert!(!s.is_webgl_blocked(Some("www.shop.example")));
        assert!(s.is_fingerprinting_protected(Some("shop.example")));
        assert_eq!(s.paused_sites, vec!["shop.example".to_string()]);

        // Updating exception to turn off pause_adblock removes it from paused_sites too.
        s.set_site_exception("shop.example", SiteException { allow_webgl: true, ..Default::default() });
        assert!(!s.is_adblock_paused("https://shop.example/"));
        assert!(s.paused_sites.is_empty());
        assert!(!s.is_webgl_blocked(Some("shop.example")));

        // Setting an empty exception removes the entry completely.
        s.set_site_exception("www.shop.example", SiteException::default());
        assert!(s.site_exceptions.is_empty());
        assert!(s.is_webgl_blocked(Some("shop.example")));

        // Sanitize caps both lists at MAX_SITE_EXCEPTIONS.
        let mut capped = PrivacySettings::standard();
        for i in 0..(MAX_SITE_EXCEPTIONS + 50) {
            capped.paused_sites.push(format!("site{i}.example"));
        }
        capped.sanitize();
        assert_eq!(capped.paused_sites.len(), MAX_SITE_EXCEPTIONS);
        assert_eq!(capped.site_exceptions.len(), MAX_SITE_EXCEPTIONS);
    }

    #[test]
    fn presets_detection_apply_and_sanitize() {
        let std_cfg = PrivacySettings::standard();
        assert_eq!(std_cfg.profile, PrivacyProfile::Standard);
        assert_eq!(std_cfg.detect_profile(), PrivacyProfile::Standard);
        assert!(!std_cfg.resist_fingerprinting);
        assert!(!std_cfg.https_only);
        assert!(!std_cfg.clipboard_permissions_guard, "sites may ask");
        assert!(std_cfg.webrtc_ip_protection);
        assert!(!std_cfg.webrtc_relay_only, "calls connect");
        assert!(std_cfg.strip_tracking_params);

        let strict_cfg = PrivacySettings::strict();
        assert_eq!(strict_cfg.profile, PrivacyProfile::Strict);
        assert_eq!(strict_cfg.detect_profile(), PrivacyProfile::Strict);
        assert!(strict_cfg.resist_fingerprinting);
        assert!(strict_cfg.block_webgl);
        assert!(strict_cfg.block_webgpu);
        assert!(strict_cfg.https_only);
        assert!(strict_cfg.clipboard_permissions_guard);
        assert!(strict_cfg.do_not_track);
        assert!(strict_cfg.webrtc_relay_only);

        let priv_cfg = PrivacySettings::private_window_defaults();
        assert_eq!(priv_cfg.detect_profile(), PrivacyProfile::Custom);
        assert!(priv_cfg.ad_blocker);
        assert!(priv_cfg.resist_fingerprinting);
        assert!(priv_cfg.https_only);
        assert!(priv_cfg.clipboard_permissions_guard);
        assert!(priv_cfg.block_hardware_sensors);
        assert!(priv_cfg.do_not_track);
        assert!(priv_cfg.webrtc_relay_only);
        assert!(!priv_cfg.block_webgl);
        assert!(!priv_cfg.block_webgpu);

        // apply_profile preserves site exceptions and paused sites.
        let mut s = PrivacySettings::standard();
        s.set_site_exception(
            "www.Example.COM",
            SiteException { pause_adblock: true, allow_http: true, ..Default::default() },
        );
        s.apply_profile(PrivacyProfile::Strict);
        assert_eq!(s.profile, PrivacyProfile::Strict);
        assert!(s.https_only);
        assert!(s.is_adblock_paused("https://www.example.com/news"));
        assert!(s.is_http_allowed("example.com", &HashSet::new()));

        // Flipping one toggle switches detected profile to Custom on sanitize.
        s.block_webgl = false;
        s.sanitize();
        assert_eq!(s.profile, PrivacyProfile::Custom);

        // Phase 2 config.json backward compatibility + sanitization.
        let phase2_json = r#"{"adBlocker":true,"pausedSites":["WWW.News.Org.","news.org","bad host",""]}"#;
        let mut loaded: PrivacySettings = serde_json::from_str(phase2_json).unwrap();
        loaded.site_exceptions.insert("empty.example".into(), SiteException::default());
        loaded.sanitize();
        assert_eq!(loaded.profile, PrivacyProfile::Standard);
        assert_eq!(loaded.paused_sites, vec!["news.org".to_string()]);
        assert!(!loaded.site_exceptions.contains_key("empty.example"));
        assert!(loaded.exception_for("www.news.org").pause_adblock);
        assert!(loaded.is_adblock_paused("https://news.org/story"));
    }

    #[test]
    fn referrer_for_navigation_enforces_strict_origin_and_downgrade_rules() {
        // Same-origin keeps full path & query, strips fragment & credentials.
        assert_eq!(
            referrer_for_navigation("https://user:pass@example.com/a/b?k=1#frag", "https://example.com/c", true)
                .as_deref(),
            Some("https://example.com/a/b?k=1")
        );
        // Cross-origin strict trims to origin + trailing slash.
        assert_eq!(
            referrer_for_navigation("https://example.com/secret/page?token=123", "https://other.org/dest", true)
                .as_deref(),
            Some("https://example.com/")
        );
        assert_eq!(
            referrer_for_navigation("https://example.com:8443/path", "https://other.org/", true).as_deref(),
            Some("https://example.com:8443/")
        );
        // Cross-origin non-strict keeps full sanitised URL.
        assert_eq!(
            referrer_for_navigation("https://example.com/path?q=1#x", "https://other.org/", false).as_deref(),
            Some("https://example.com/path?q=1")
        );
        // HTTPS -> HTTP downgrade always sends no Referer.
        assert_eq!(referrer_for_navigation("https://example.com/secret", "http://other.org/", true), None);
        assert_eq!(referrer_for_navigation("https://example.com/secret", "http://other.org/", false), None);
        // Internal / non-HTTP schemes send no Referer.
        assert_eq!(referrer_for_navigation("gunwale://newtab", "https://example.com/", true), None);
        assert_eq!(referrer_for_navigation("https://example.com/", "gunwale://settings", true), None);
    }
}

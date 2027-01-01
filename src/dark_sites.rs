//! Websites in dark colours, also those that have none of their own. Off unless the person turns it on,
//! and then nothing of this is in any page.
//!
//! The engine does the work, because only it knows what is a picture: text, backgrounds and lines are
//! turned from light to dark, and photos, videos and drawings keep their colours.
//!
//! * WebView2 has it for a whole view and finds out by itself what is dark already
//!   (`platform::DARKENS_BY_ITSELF`): it is only told for which pages.
//! * WebKit has a style for it (`-apple-color-filter`) that turns *everything*, so a page that is dark
//!   would become light. The script here looks at the page first, and again when the page changes its
//!   looks. A frame of the page decides for itself: WebKit doesn't carry the style into it.
//!
//! No style of the site is read or written: what the script adds is one sheet, as
//! [`crate::page_scripts::style`] does for the rules of the person.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::privacy::normalize_host;

/// More would be read by every page.
const MOST_SITES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DarkSites {
    pub on: bool,
    /// The websites that stay as they are, without `www.`.
    pub except: Vec<String>,
}

impl DarkSites {
    pub fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.except = std::mem::take(&mut self.except)
            .iter()
            .filter_map(|host| normalize_host(host))
            .filter(|host| seen.insert(host.clone()))
            .take(MOST_SITES)
            .collect();
    }

    /// Whether the page at `url` is made dark, if it isn't.
    pub fn covers(&self, url: &str) -> bool {
        self.on && site_of(url).is_none_or(|site| !self.except.contains(&site))
    }

    /// The choice for the website at `url`, the other way round.
    pub fn toggle(&mut self, url: &str) {
        let Some(site) = site_of(url) else { return };
        let before = self.except.len();
        self.except.retain(|host| *host != site);
        if self.except.len() == before {
            self.except.push(site);
        }
    }

    /// For the start of every document and frame. Empty when it is off.
    pub fn script(&self) -> String {
        if self.on { self.call(false, false) } else { String::new() }
    }

    /// For a page that is open. `unaware`: its frames never had [`DarkSites::script`].
    pub fn change(&self, unaware: bool) -> String {
        self.call(!self.on, unaware)
    }

    fn call(&self, off: bool, unaware: bool) -> String {
        let except = serde_json::to_string(&self.except).unwrap_or_else(|_| "[]".into());
        format!("({DARKEN})({except},{off},{unaware});")
    }
}

/// The website that a choice counts for. Files of this computer have none.
pub fn site_of(url: &str) -> Option<String> {
    let url = Url::parse(url).ok().filter(|url| matches!(url.scheme(), "http" | "https"))?;
    normalize_host(url.host_str()?)
}

/// `tone` says whether a colour is light (1), dark (-1) or neither, as a green stripe or a thin shade (0), and `under` what is
/// behind an element. Twelve places of the window vote. What only lies over the page (a shade behind a
/// message) doesn't count.
///
/// A page that is open is told about a change, and tells its frames: the message goes to nobody else in them,
/// because this script listened first. Frames from before the first change (`unaware`) have nobody that
/// listens: they keep a light ground until they load something else, or dark text would stand on a dark one.
///
/// While the page still loads it looks before each picture of it, so that the first one is right, and
/// waits for the sheets that hold that picture back.
const DARKEN: &str = r#"function(except,off,unaware){"use strict";
var d=document,above=location.ancestorOrigins,frame=!!(above&&above.length),host=location.hostname;
if(frame)try{host=new URL(above[above.length-1]).hostname;}catch(_){}
function tell(say){for(var i=0;i<window.length;i++)try{window[i].postMessage(say,"*");}catch(_){}}
function all(){return [].slice.call(d.adoptedStyleSheets);}
function ours(){return all().filter(function(s){var r=s.cssRules[0];return r&&r.selectorText==="mb-dark";})[0];}
function stop(){var old=ours();if(!old)return;old.disabled=true;d.adoptedStyleSheets=all().filter(function(s){return s!==old;});}
function start(){
if(ours()||!/html|text\/plain/.test(d.contentType)||!CSS.supports("-apple-color-filter","apple-invert-lightness()"))return;
if(unaware)[].forEach.call(d.querySelectorAll("iframe"),function(e){e.setAttribute("data-mb-light","");
e.addEventListener("load",function(){e.removeAttribute("data-mb-light");},{once:true});});
var sheet=new CSSStyleSheet,on=null,waits=false,watch=null;
sheet.replaceSync("mb-dark{}");d.adoptedStyleSheets=all().concat([sheet]);
function tone(color){var n=(color.match(/[\d.]+/g)||[]).map(Number);if(n.length<3||n.length>3&&n[3]<.9)return 0;
var most=/^color/.test(color)?1:255;var light=(.2126*n[0]+.7152*n[1]+.0722*n[2])/most;return light>.6?1:light<.25?-1:0;}
function under(e){for(;e&&e!==d.documentElement;e=e.parentElement){var s=getComputedStyle(e),t=tone(s.backgroundColor);if(t)return t;
if(/url\(/.test(s.backgroundImage)||/^(IMG|VIDEO|CANVAS|IFRAME|EMBED|OBJECT)$/.test(e.tagName))return 0;}
var r=getComputedStyle(d.documentElement),b=getComputedStyle(d.body),c=tone(r.backgroundColor)||tone(b.backgroundColor);if(c)return c;
if(/url\(/.test(r.backgroundImage+b.backgroundImage))return 0;
if(frame)return-tone(b.color);
var m=d.querySelector('meta[name="color-scheme" i]'),has=r.colorScheme==="normal"?m&&m.content||"":r.colorScheme;
return/dark/.test(has)&&(!/light/.test(has)||matchMedia("(prefers-color-scheme:dark)").matches)?-1:1;}
function early(){return d.readyState==="loading"&&(!d.body||[].some.call(d.querySelectorAll('head link[rel~="stylesheet" i]'),function(l){return!l.sheet&&!l.disabled&&matchMedia(l.media||"all").matches;}));}
function look(){waits=false;if(sheet.disabled){if(watch)watch.disconnect();return;}
if(d.readyState==="loading")soon();
var root=d.documentElement,b=d.body;if(!b||!innerWidth||early())return;
if(all().indexOf(sheet)<0)d.adoptedStyleSheets=all().concat([sheet]);
var sum=0;for(var x=1;x<4;x++)for(var y=1;y<5;y++)sum+=under(d.elementFromPoint(innerWidth*x/4,innerHeight*y/5)||b);
if(!sum&&on!==null||on===sum>0)return;on=sum>0;
var bare=!frame&&[root,b].every(function(e){var s=getComputedStyle(e);return s.backgroundImage==="none"&&!tone(s.backgroundColor);});
sheet.replaceSync("mb-dark{}"+(on?"@media screen{:root{-apple-color-filter:apple-invert-lightness()!important}:where(input,textarea,select,button,progress,meter){color-scheme:dark}iframe[data-mb-light]{-apple-color-filter:none!important;background-color:#fff}@layer mb{:root{color:#000"+(bare?";background-color:#fff":"")+"}}}":""));}
function soon(){if(!waits){waits=true;requestAnimationFrame(look);}}
function begin(){soon();if(watch)return;watch=new MutationObserver(soon);[d.documentElement,d.body].forEach(function(e){if(e)watch.observe(e,{attributes:true});});}
function whole(){soon();setTimeout(soon,1000);setTimeout(soon,4000);}
if(d.readyState==="loading"){soon();d.addEventListener("DOMContentLoaded",begin,{once:true});}else begin();
if(d.readyState==="complete")whole();else window.addEventListener("load",whole,{once:true});}
if(frame)window.addEventListener("message",function(e){if(e.data!=="mb-dark"&&e.data!=="mb-light")return;
e.stopImmediatePropagation();tell(e.data);if(e.data==="mb-dark")start();else stop();});
off=off||except.indexOf(host.replace(/^www\./,""))>=0;
if(!frame)tell(off?"mb-light":"mb-dark");
if(off)stop();else start();}"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn on(except: &[&str]) -> DarkSites {
        DarkSites { on: true, except: except.iter().map(ToString::to_string).collect() }
    }

    #[test]
    fn nothing_goes_into_a_page_unless_it_is_on() {
        assert_eq!(DarkSites::default().script(), "");
        assert!(!DarkSites::default().covers("https://example.com/"));
        assert!(on(&[]).script().ends_with("([],false,false);"));
    }

    #[test]
    fn a_site_can_stay_as_it_is() {
        let mut sites = on(&[]);
        assert!(sites.covers("https://www.example.com/a"));
        sites.toggle("https://www.example.com/a");
        assert_eq!(sites.except, ["example.com"]);
        assert!(!sites.covers("http://example.com:8080/b"));
        assert!(sites.covers("https://mail.example.com/"), "another host, another choice");
        assert!(sites.covers("file:///home/me/example.com"));
        sites.toggle("https://example.com/");
        assert_eq!(sites, on(&[]));
        sites.toggle("file:///home/me/a.html");
        assert_eq!(sites, on(&[]));
    }

    #[test]
    fn the_list_is_repaired() {
        let mut sites = on(&["WWW.Example.com", "example.com", "", "a\"b", "sub.example.com."]);
        sites.sanitize();
        assert_eq!(sites.except, ["example.com", "sub.example.com"]);
    }
}

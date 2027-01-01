//! Takes the ads out of the videos of YouTube, with the ad blocker on.
//!
//! They come from the same servers as the videos, so no list of addresses can stop them. With each
//! video YouTube sends what tells its player which ads to show and when, and among the short videos
//! come some that are ads. The script takes both out of the answers before the page reads them.
//!
//! * It reads only what a page of YouTube gets, in the page itself. Elsewhere it ends at its first
//!   line, and it is in a player of YouTube on another site too.
//! * It sends nothing, and changes nothing that is sent.
//! * It is in the empty frames that a page of YouTube makes as well: one of them has functions of its own,
//!   and a page that reads an answer with those got its ads.
//! * It leaves alone whatever only looks alike: YouTube reads samples such as `{"adPlacements":true}`
//!   to see whether they arrive as they were, and holds the video back for longer when they don't.
//! * YouTube makes some videos wait for a few seconds when no ad ran. That is done by its servers and
//!   stays.
//!
//! A view keeps the scripts that it was made with, and a new view has no pages to go back to. So a
//! change of the blocker adds a [`change`] to the open ones, which tells the first script what to do.

use crate::adblock::AdBlockConfig;

/// What a view of websites gets when it is made, for the start of every document and frame. Empty when
/// ads aren't blocked. On `paused_sites`, and in a player inside one of them, it does nothing.
///
/// `mark` is a number that no page can guess, the same for [`change`].
pub fn script(mark: u64, blocker: &AdBlockConfig, paused_sites: &[String]) -> String {
    if blocks(blocker) { format!("({TAKE_OUT})(\"_{mark:x}\",{});", works_here(paused_sites)) } else { String::new() }
}

/// What an open view gets on top when the person changes the blocker, for its next pages.
pub fn change(mark: u64, blocker: &AdBlockConfig, paused_sites: &[String]) -> String {
    format!(
        "(function(on){{if(on!==undefined)Object.defineProperty(document,\"_{mark:x}\",{{configurable:true,value:on&&{}}});}})({});",
        blocks(blocker),
        works_here(paused_sites)
    )
}

fn blocks(blocker: &AdBlockConfig) -> bool {
    blocker.enabled && blocker.block_ads
}

/// Whether the blocker works on the page that a document of YouTube is in; nothing in other documents.
fn works_here(paused_sites: &[String]) -> String {
    // As `AdBlocker::is_inactive_on` compares them.
    let paused: Vec<_> = paused_sites.iter().map(|h| h.trim_start_matches("www.").to_ascii_lowercase()).collect();
    format!("({WORKS_HERE})({})", serde_json::to_string(&paused).unwrap_or_else(|_| "[]".into()))
}

/// An empty frame has no host, but the origin of the page that made it.
const WORKS_HERE: &str = r#"function(paused){function host(origin){return origin.replace(/^[a-z]+:\/\/|:\d+$/g,"");}
var here=location.hostname||host(String(self.origin)),above=location.ancestorOrigins;
if(!/^(www\.|m\.|music\.)?youtube(-nocookie)?\.com$/.test(here))return;
var top=above&&above.length?host(above[above.length-1]):here;
return paused.indexOf(top.replace(/^www\./,""))<0;}"#;

const TAKE_OUT: &str = r#"function(mark,on){"use strict";
if(on===undefined)return;
function works(){var said=document[mark];return said===undefined?on:said;}
function strip(video){if(!video||typeof video!=="object")return;
["adPlacements","adSlots","playerAds"].forEach(function(list){if(Array.isArray(video[list]))delete video[list];});
if(typeof video.adBreakHeartbeatParams==="string")delete video.adBreakHeartbeatParams;}
function ahead(way){["watchEndpoint","reelWatchEndpoint"].forEach(function(kind){var to=way&&way[kind];
if(to&&to.unserializedPrefetchData)strip(to.unserializedPrefetchData.playerResponse);});}
function isAd(entry){var reel=entry&&entry.command&&entry.command.reelWatchEndpoint;
return!!(reel&&reel.adClientParams&&reel.adClientParams.isAd===true);}
function clean(data){if(works())try{
if(Array.isArray(data))data.forEach(function(part){if(part&&part.playerResponse)clean(part);});
else if(data&&typeof data==="object"){strip(data);strip(data.playerResponse);ahead(data.endpoint);
if(Array.isArray(data.entries)){if(data.entries.some(isAd))data.entries=data.entries.filter(function(entry){return!isAd(entry);});
data.entries.forEach(function(entry){ahead(entry&&entry.command);});}}
}catch(_){}return data;}
["ytInitialPlayerResponse","ytInitialReelWatchSequenceResponse"].forEach(function(name){var value;
Object.defineProperty(window,name,{configurable:true,enumerable:true,get:function(){return value;},set:function(data){value=clean(data);}});});
JSON.parse=new Proxy(JSON.parse,{apply:function(parse,self,args){return clean(Reflect.apply(parse,self,args));}});
Response.prototype.json=new Proxy(Response.prototype.json,{apply:function(json,self,args){return Reflect.apply(json,self,args).then(clean);}});
var asked=XMLHttpRequest.prototype,answer=Object.getOwnPropertyDescriptor(asked,"response"),read=answer.get;
answer.get=function(){var data=read.call(this);return this.responseType==="json"?clean(data):data;};
Object.defineProperty(asked,"response",answer);}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_follows_the_blocker() {
        let on = AdBlockConfig::default();
        let off = AdBlockConfig { enabled: false, ..Default::default() };
        let only_trackers = AdBlockConfig { block_ads: false, ..Default::default() };
        assert_eq!(script(1, &off, &[]) + &script(1, &only_trackers, &[]), "", "nothing goes into the pages");
        assert!(script(0xab, &on, &[]).contains(r#")("_ab",(function(paused)"#));
        let paused = ["www.YouTube.com".to_string(), "a\"b.test".into()];
        assert!(script(1, &on, &paused).ends_with(r#"(["youtube.com","a\"b.test"]));"#));
        assert_ne!(script(1, &on, &[]), script(1, &on, &paused), "the open views have to be told");
        assert!(change(1, &on, &paused).contains("value:on&&true") && change(1, &off, &[]).contains("value:on&&false"));
    }
}

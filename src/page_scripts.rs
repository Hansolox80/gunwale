//! Small scripts Rust runs inside website tabs on demand (never preloaded):
//! find in page, the pre-sleep probe (scroll position + playing media),
//! scroll restoration after a sleeping tab wakes up and the blocked-resource
//! scan used to count blocked ads where the engine doesn't report them.
//!
//! They run only when the user asks for them (Ctrl+F) or when a tab is about
//! to sleep / has just woken, and results come back through the engine's
//! script callback, not through the page's IPC channel, so websites gain no
//! new way to talk to the browser.

use serde::Deserialize;

use crate::adblock::ResourceType;

/// Escape a string as a JavaScript string literal.
pub fn js_string(text: &str) -> String {
    // JSON string literals are valid JavaScript; `</script>`-style sequences
    // do not matter because this is never placed inside HTML.
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

/// Give the page a sheet of its own with `css`. With `replace` it takes the place of the one that has
/// the same name, else that one stays.
///
/// As in [`hide`] the sheet is no element: a site's security policy lets it in, and it comes after the
/// sheets of the site. Only an element can `@import`.
pub fn style(name: &str, css: &str, replace: bool) -> String {
    format!("({STYLE_BODY})({},{},{replace})", js_string(&format!("mb-{name}")), js_string(css))
}

const STYLE_BODY: &str = "function(mark,css,replace){var d=document,e=d.getElementById(mark);\
function put(){if(!e){e=d.createElement('style');e.id=mark;(d.head||d.documentElement).appendChild(e);}e.textContent=css;}\
if(e&&!replace)return;\
if(!/@import\\b/i.test(css))try{\
var s=[].slice.call(d.adoptedStyleSheets).filter(function(s){var r=s.cssRules[0];return r&&r.selectorText===mark;})[0],old=s;\
if(s&&!replace)return;\
s=s||new CSSStyleSheet;s.replaceSync(mark+'{}'+css);\
if(!old)d.adoptedStyleSheets=[].slice.call(d.adoptedStyleSheets).concat([s]);return;}catch(_){}\
if(d.readyState==='loading')d.addEventListener('DOMContentLoaded',put,{once:true});else put();}";

/// The font size that the person reads best (`size`, where sites expect 16) and the smallest one that
/// any text may have (`min`, 0 for none), in pixels. The same call with other numbers changes them.
///
/// The size of the page is multiplied, never replaced: many sites start from `62.5%`, and with 18 px
/// there instead of 10 everything was 80% larger. It is measured again when the sheets of the
/// site are there. Text that comes later is looked at when it comes. Frames keep their sizes.
pub fn font_sizes(size: u32, min: u32) -> String {
    format!("({FONT_SIZES_BODY})({size},{min})")
}

const FONT_SIZES_BODY: &str = r#"function(size,min){var d=document,w=window;
if(w.__mbFonts){w.__mbFonts(size,min);return;}
if(size===16&&!min)return;
var sheet=null,timer=0,fresh=[],seen=null,raised=[],full=2000,SKIP=/^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|TITLE|HEAD)$/,FIELD=/^(INPUT|TEXTAREA|SELECT|BUTTON)$/;
function px(e){return parseFloat(getComputedStyle(e).fontSize);}
function root(){try{
if(!sheet||[].indexOf.call(d.adoptedStyleSheets,sheet)<0){if(size===16&&!sheet)return;sheet=new CSSStyleSheet;d.adoptedStyleSheets=[].slice.call(d.adoptedStyleSheets).concat([sheet]);}
sheet.replaceSync("");
if(size!==16&&d.documentElement)sheet.replaceSync("html{font-size:"+px(d.documentElement)*size/16+"px!important}");}catch(_){}}
function set(e,value,strong){raised.push([new WeakRef(e),e.style.getPropertyValue("font-size"),e.style.getPropertyPriority("font-size")]);e.style.setProperty("font-size",value,strong);}
function has(e){if(FIELD.test(e.nodeName))return true;for(var n=e.firstChild;n;n=n.nextSibling)if(n.nodeType===3&&/\S/.test(n.data))return true;return false;}
function look(list){if(!min)return;var small=[],keep=[];
list.forEach(function(e){if(!(e instanceof HTMLElement)||SKIP.test(e.nodeName)||!has(e))return;var s=px(e);if(s>0&&s<min)small.push(e);});
var those=new Set(small);
small.forEach(function(e){[].forEach.call(e.children,function(c){if(c instanceof HTMLElement&&!those.has(c))keep.push([c,px(c)]);});});
keep.forEach(function(k){if(k[1]>=min)set(k[0],k[1]+"px","");});
small.forEach(function(e){set(e,min+"px","important");});
if(raised.length>full){raised=raised.filter(function(r){return r[0].deref();});full=2*raised.length+2000;}}
function all(e){return [e].concat([].slice.call(e.querySelectorAll?e.querySelectorAll("*"):[]));}
function start(){root();if(!d.body)return;look(all(d.body));
if(!seen&&min){seen=new MutationObserver(function(list){list.forEach(function(m){[].forEach.call(m.addedNodes,function(n){n=n.nodeType===3?n.parentElement:n;if(n)fresh.push(n);});});
if(fresh.length&&!timer)timer=setTimeout(function(){timer=0;var now=new Set;fresh.splice(0).forEach(function(n){if(n.isConnected)all(n).forEach(function(e){now.add(e);});});look(Array.from(now));},50);});
seen.observe(d.body,{childList:true,subtree:true});}}
w.__mbFonts=function(s,m){if(m!==min){raised.reverse().forEach(function(r){var e=r[0].deref();if(e)e.style.setProperty("font-size",r[1],r[2]);});raised=[];if(seen){seen.disconnect();seen=null;}}
var again=m!==min||!seen;size=s;min=m;if(again)start();else root();};
root();
if(d.readyState==="loading")d.addEventListener("DOMContentLoaded",start,{once:true});else start();
w.addEventListener("load",root,{once:true});
w.addEventListener("resize",function(){clearTimeout(w.__mbFonts.t);w.__mbFonts.t=setTimeout(root,200);});}"#;

/// Find in page. `step`: 0 = new search (first match), 1 = next, -1 = previous.
/// Returns `{"total": n, "current": i}` (1-based; 0 when nothing matches).
pub fn find(text: &str, step: i8) -> String {
    format!("({FIND_BODY})({}, {step})", js_string(text))
}

/// Remove find highlights.
pub const FIND_CLEAR: &str = "(function(){var s=window.__mbFindState;if(s&&s.clear)s.clear();return 0;})()";

const FIND_BODY: &str = r#"function (query, step) {
  "use strict";
  var MAX = 1000;
  var S = window.__mbFindState;
  if (!S) {
    S = window.__mbFindState = { q: "", ranges: [], i: -1, sheet: null };
    S.clear = function () {
      if (window.CSS && CSS.highlights) {
        // Empty the highlights before removing them: WebKit repaints the
        // ranges when a highlight changes, not always when it is deleted.
        ["mb-find", "mb-find-current"].forEach(function (name) {
          var h = CSS.highlights.get(name);
          if (h) h.clear();
          CSS.highlights.delete(name);
        });
      }
      S.ranges = [];
      S.i = -1;
      S.q = "";
    };
  }
  var hasHighlights = !!(window.CSS && CSS.highlights && window.Highlight);
  if (hasHighlights && !S.sheet && "adoptedStyleSheets" in document) {
    try {
      S.sheet = new CSSStyleSheet();
      S.sheet.replaceSync("::highlight(mb-find){background-color:rgba(255,213,79,.55);color:inherit}" +
        "::highlight(mb-find-current){background-color:#ff9632;color:#111}");
      document.adoptedStyleSheets = document.adoptedStyleSheets.concat([S.sheet]);
    } catch (e) { S.sheet = null; }
  }
  function collect(q) {
    var needle = q.toLowerCase();
    var nodes = [], text = "";
    var skip = { SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, TEMPLATE: 1, TEXTAREA: 1, SELECT: 1 };
    var walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT, {
      acceptNode: function (n) {
        var p = n.parentElement;
        if (!p || skip[p.tagName]) return NodeFilter.FILTER_REJECT;
        if (p.checkVisibility && !p.checkVisibility()) return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      }
    });
    var n;
    while ((n = walker.nextNode())) {
      nodes.push({ node: n, start: text.length });
      text += n.data;
      if (text.length > 4000000) break;
    }
    var hay = text.toLowerCase();
    var out = [];
    var from = 0, at;
    var ni = 0;
    while (out.length < MAX && (at = hay.indexOf(needle, from)) !== -1) {
      var end = at + needle.length;
      while (ni + 1 < nodes.length && nodes[ni + 1].start <= at) ni++;
      var nj = ni;
      while (nj + 1 < nodes.length && nodes[nj + 1].start < end) nj++;
      var r = document.createRange();
      r.setStart(nodes[ni].node, at - nodes[ni].start);
      r.setEnd(nodes[nj].node, end - nodes[nj].start);
      out.push(r);
      from = end;
    }
    return out;
  }
  if (query !== S.q || step === 0) {
    S.clear();
    S.q = query;
    if (query) S.ranges = collect(query);
    S.i = S.ranges.length ? 0 : -1;
    if (S.ranges.length && step === 0) {
      // Start from the first match below the current scroll position.
      var top = window.innerHeight * 0.1;
      for (var k = 0; k < S.ranges.length; k++) {
        if (S.ranges[k].getBoundingClientRect().bottom >= top) { S.i = k; break; }
      }
    }
  } else if (S.ranges.length) {
    S.i = (S.i + (step > 0 ? 1 : -1) + S.ranges.length) % S.ranges.length;
  }
  var cur = S.i >= 0 ? S.ranges[S.i] : null;
  if (hasHighlights) {
    if (S.ranges.length) {
      CSS.highlights.set("mb-find", new Highlight(...S.ranges));
      if (cur) CSS.highlights.set("mb-find-current", new Highlight(cur));
    }
  } else if (cur) {
    var sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(cur);
  }
  if (cur) {
    var rect = cur.getBoundingClientRect();
    if (rect.top < 60 || rect.bottom > window.innerHeight - 40 || rect.left < 0 || rect.right > window.innerWidth) {
      window.scrollBy({ top: rect.top - window.innerHeight / 2, left: rect.left < 0 || rect.right > window.innerWidth ? rect.left - window.innerWidth / 2 : 0 });
    }
  }
  return { total: S.ranges.length, current: S.i + 1 };
}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct FindResult {
    pub total: u32,
    pub current: u32,
}

pub fn parse_find(json: &str) -> Option<FindResult> {
    serde_json::from_str(json).ok()
}

/// Run just before a tab sleeps: scroll position, whether something plays, and whether what the person
/// wrote would be lost. `typed`: the person wrote something in this page ([`IpcMessage::PageTyped`]).
///
/// A call, the camera and a video in its own little window count as playing without any sound.
/// Sites fill fields by themselves and keep their own copy of what is written, so a field counts when
/// it is the one in use, or differs from what the page came with. A search can be typed again. What is
/// written in a frame isn't told: there, only the field in use of a frame of the same site counts.
///
/// [`IpcMessage::PageTyped`]: crate::ipc::IpcMessage::PageTyped
pub fn sleep_probe(typed: bool) -> String {
    format!("({SLEEP_PROBE_BODY})({typed})")
}

const SLEEP_PROBE_BODY: &str = r#"function(typed){var d=document,p=false,u=false;
try{p=!!d.pictureInPictureElement;var m=d.querySelectorAll('video,audio');
for(var i=0;i<m.length&&!p;i++){var e=m[i];if(!e.paused&&!e.ended)p=!!(e.srcObject&&e.srcObject.active)||(!e.muted&&e.volume>0&&e.readyState>2);}}catch(_){}
function own(a){while(a&&a.shadowRoot&&a.shadowRoot.activeElement)a=a.shadowRoot.activeElement;
if(a&&a.tagName==='IFRAME'){var f=null;try{f=a.contentDocument;}catch(_){}return f?own(f.activeElement):null;}return a;}
function written(e,used){if(!e||e.nodeType!==1)return false;
if(e.isContentEditable)return !!e.textContent.trim();
if(!/^(INPUT|TEXTAREA)$/.test(e.tagName)||/^(button|checkbox|color|file|hidden|image|radio|range|reset|submit)$/.test(e.type))return false;
if(e.type==='search'||/^(searchbox|combobox)$/.test(e.getAttribute('role')||'')||/^(q|query|search.*)$/i.test(e.name||'')||e.closest('search,[role=search]'))return false;
return !!e.value.trim()&&(used||e.value!==e.defaultValue);}
try{var a=d.activeElement;if(typed||(a&&a.tagName==='IFRAME'))u=written(own(a),true);
if(typed){var q=d.querySelectorAll('input,textarea,[contenteditable]');
for(var j=0;j<q.length&&j<2000&&!u;j++)u=written(q[j],false);}}catch(_){u=typed;}
return [window.scrollX||0,window.scrollY||0,p,u];}"#;

/// What to do with the small window of a page's video (picture in picture).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    /// The person asked: out with the video that plays, else the largest one, or back with it.
    Toggle,
    /// The page leaves the screen: out with a video that the person watches. One that plays without
    /// sound or is small is decoration.
    Out,
    Back,
    /// The menu of the engine is going to do it.
    Follow,
}

/// Also for videos in parts of the page that keep to themselves (`shadowRoot`) and in frames of the same
/// site: the page's own script (`PICTURE_SCRIPT`) learns about those here. A video that doesn't allow it
/// stays where it is.
pub fn picture_in_picture(what: Picture) -> String {
    let what = match what {
        Picture::Toggle => "toggle",
        Picture::Out => "out",
        Picture::Back => "back",
        Picture::Follow => "follow",
    };
    format!("({PICTURE_BODY})('{what}')")
}

const PICTURE_BODY: &str = r#"function(what){var all=[],out=null,d=document;
(function look(root,depth){try{if(root.pictureInPictureElement)out=root;
root.querySelectorAll('video').forEach(function(v){all.push(v);if(root!==d)d.dispatchEvent(new CustomEvent('gunwale-video',{detail:v}));});
if(depth<5)root.querySelectorAll('*').forEach(function(e){if(e.shadowRoot)look(e.shadowRoot,depth+1);
else if(e.tagName==='IFRAME'){try{if(e.contentDocument)look(e.contentDocument,depth+1);}catch(_){}}});}catch(_){}})(d,0);
function quiet(){}
if(what==='follow')return;
if(out){if(what!=='out')(out.exitPictureInPicture?out:out.ownerDocument).exitPictureInPicture().catch(quiet);return;}
if(what==='back')return;
var best=null,most=0;all.forEach(function(v){if(!v.videoWidth||v.disablePictureInPicture)return;
var r=v.getBoundingClientRect(),plays=!v.paused&&!v.ended;
if(what==='out'&&(!plays||v.muted||!v.volume||v.readyState<3||r.width<200||r.height<110))return;
var size=(1+r.width*r.height)*(plays?1e8:1);if(size>most){most=size;best=v;}});
if(best)best.requestPictureInPicture().catch(quiet);}"#;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SleepProbe {
    pub scroll: (f64, f64),
    pub playing_media: bool,
    /// Text would be lost.
    pub unsaved: bool,
}

/// Asks a page, before an automatic update, for what a restart would take from the person: text in a
/// form, or perhaps in a frame, which can't be looked into. Answers 0 when there is nothing.
///
/// `touched`: the person used the page, or may have. Sites fill fields by themselves too. The engines
/// count every script of ours as a gesture, so `navigator.userActivation` knows nothing about this.
/// A site can only delay its own visitor's update.
pub fn unsaved_probe(touched: bool) -> String {
    format!(
        "(function(){{try{{var d=document,a=d.activeElement;\
if(a&&/^(I?FRAME|EMBED|OBJECT)$/.test(a.tagName))return 1;\
if(!{touched})return 0;if(a&&a.isContentEditable)return 1;\
var q=d.querySelectorAll('input,textarea');for(var i=0;i<q.length&&i<2000;i++){{var e=q[i];\
if(/^(hidden|button|submit|reset|image)$/.test(e.type))continue;\
if(e.type==='checkbox'||e.type==='radio'?e.checked!==e.defaultChecked:e.value!==e.defaultValue)return 1;}}\
return 0;}}catch(_){{return 1;}}}})()"
    )
}

/// Read the answer of [`unsaved_probe`]. Anything unclear counts as something unsaved.
pub fn has_unsaved(json: &str) -> bool {
    json.trim() != "0"
}

/// Which of the two style sheets of hiding rules a page gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hiding {
    /// The rules for its address.
    Page,
    /// The rules for the classes and ids found in it.
    Names,
}

/// Hide what the rules in `css` name. The answer is for [`parse_hidden`]: how many elements both
/// sheets hide, and with `look` the classes and ids that the page has.
///
/// The sheets are no elements, so frameworks that take over the whole document don't stumble over
/// them, and a site's security policy lets them in. Old engines get a `<style>`.
pub fn hide(css: Option<&str>, which: Hiding, look: bool) -> String {
    let mark = match which {
        Hiding::Page => "mb-page",
        Hiding::Names => "mb-names",
    };
    let css = css.map_or_else(|| "null".to_string(), js_string);
    format!("({HIDE_BODY})({css},{},{look})", js_string(mark))
}

const HIDE_BODY: &str = "function(css,mark,look){var d=document,n=0,c=new Set,k=new Set;try{\
function ours(){var a=[].slice.call(d.adoptedStyleSheets||[]);\
d.querySelectorAll('style[data-mb]').forEach(function(s){a.push(s.sheet);});\
return a.filter(function(s){var r=s&&s.cssRules;return r&&r.length&&/^mb-(page|names)$/.test(r[0].selectorText);});}\
if(css!==null){css=mark+'{}'+css;\
var s=ours().filter(function(s){return s.cssRules[0].selectorText===mark;})[0];\
if(s&&s.ownerNode)s.ownerNode.textContent=css;else if(s)s.replaceSync(css);else try{\
s=new CSSStyleSheet;s.replaceSync(css);d.adoptedStyleSheets=[].slice.call(d.adoptedStyleSheets).concat([s]);\
}catch(_){s=d.createElement('style');s.setAttribute('data-mb','');s.textContent=css;(d.head||d.documentElement).appendChild(s);}}\
var q=[];ours().forEach(function(s){for(var r=s.cssRules,i=1;i<r.length;i++)q.push(r[i].selectorText);});\
if(q.length)n=d.querySelectorAll(q.join()).length;\
if(look){var w=d.querySelectorAll('[class],[id]');for(var i=0;i<w.length&&i<20000&&c.size+k.size<4000;i++){\
var l=w[i].classList,id=w[i].getAttribute('id');for(var j=0;j<l.length;j++)if(l[j].length<100)c.add(l[j]);\
if(id&&id.length<100)k.add(id);}}\
}catch(_){}return [n,Array.from(c),Array.from(k)];}";

/// Hide the pictures and frames of `addresses`, which the blocker stopped: a broken picture or an empty
/// frame is all that the engine leaves of them. The rules name the `src`, so what gets another one
/// is there again.
pub fn hide_boxes(addresses: &[String]) -> String {
    let addresses = serde_json::to_string(addresses).unwrap_or_else(|_| "[]".into());
    format!("({HIDE_BOXES_BODY})({addresses})")
}

const HIDE_BOXES_BODY: &str = "function(list){var d=document,gone=new Set(list),rules=new Set;try{\
function is(a){return gone.has((a||'').split('#')[0]);}\
d.querySelectorAll('img[src],iframe[src]').forEach(function(e){\
if((is(e.src)||is(e.currentSrc))&&!e.naturalWidth)rules.add(e.localName+'[src='+CSS.escape(e.getAttribute('src'))+']{display:none!important}');});\
if(!rules.size)return;\
var s=[].slice.call(d.adoptedStyleSheets).filter(function(s){var r=s.cssRules[0];return r&&r.selectorText==='mb-boxes';})[0],old=s;\
if(!s){s=new CSSStyleSheet;s.insertRule('mb-boxes{}');}\
rules.forEach(function(r){s.insertRule(r,s.cssRules.length);});\
if(!old)d.adoptedStyleSheets=[].slice.call(d.adoptedStyleSheets).concat([s]);}catch(_){}}";

/// The answer of [`hide`].
#[derive(Debug, Default, PartialEq)]
pub struct Hidden {
    pub elements: u32,
    pub classes: Vec<String>,
    pub ids: Vec<String>,
}

/// Read the answer of [`hide`]. The page can only affect its own counter and its own rules, so an
/// absurd number is capped instead of trusted, and so are the lists.
pub fn parse_hidden(json: &str) -> Hidden {
    let Ok((count, classes, ids)) = serde_json::from_str::<(f64, Vec<String>, Vec<String>)>(json) else {
        return Hidden::default();
    };
    let few = |mut names: Vec<String>| {
        names.truncate(5_000);
        names.retain(|name| name.len() <= 400);
        names
    };
    Hidden { elements: count.clamp(0.0, 9_999.0) as u32, classes: few(classes), ids: few(ids) }
}

/// Lists the resources the page references (scripts, images, frames, styles,
/// media) as `[url, kind]` pairs. Used where the engine blocks requests
/// natively without reporting them, to count what was blocked on the page.
/// The page can't gain anything by lying: the answer only feeds the
/// blocked counter of its own tab.
pub const BLOCK_PROBE: &str = "(function(){var out=[],seen={};\
function add(u,k){if(typeof u!=='string'||!/^https?:/i.test(u)||seen[u])return;seen[u]=1;if(out.length<800)out.push([u,k]);}\
try{var q=document.querySelectorAll('script[src],img,iframe[src],frame[src],link[href],source[src],video[src],audio[src],embed[src],object[data],input[type=image]');\
for(var i=0;i<q.length;i++){var e=q[i],t=e.tagName;\
if(t==='SCRIPT')add(e.src,'s');\
else if(t==='IMG'||t==='INPUT'){add(e.src,'i');add(e.currentSrc,'i');}\
else if(t==='IFRAME'||t==='FRAME')add(e.src,'f');\
else if(t==='LINK'){var r=(e.rel||'').toLowerCase(),a=(e.as||'').toLowerCase();\
if(r.indexOf('stylesheet')>=0)add(e.href,'c');\
else if(/preload|prefetch/.test(r))add(e.href,a==='script'?'s':a==='style'?'c':a==='image'?'i':a==='font'?'n':'o');}\
else if(t==='OBJECT'||t==='EMBED')add(t==='OBJECT'?e.data:e.src,'o');\
else add(e.src,'m');}}catch(_){}return out;})()";

/// Parse [`BLOCK_PROBE`]'s answer (malformed entries are skipped).
pub fn parse_block_probe(json: &str) -> Vec<(String, ResourceType)> {
    let Ok(list) = serde_json::from_str::<Vec<(String, String)>>(json) else { return Vec::new() };
    list.into_iter()
        .take(800)
        .filter(|(url, _)| url.len() <= 4096 && (url.starts_with("http://") || url.starts_with("https://")))
        .map(|(url, kind)| {
            let kind = match kind.as_str() {
                "s" => ResourceType::Script,
                "i" => ResourceType::Image,
                "f" => ResourceType::Subdocument,
                "c" => ResourceType::Stylesheet,
                "n" => ResourceType::Font,
                "m" => ResourceType::Media,
                _ => ResourceType::Other,
            };
            (url, kind)
        })
        .collect()
}

pub fn parse_sleep_probe(json: &str) -> Option<SleepProbe> {
    let (x, y, playing_media, unsaved): (f64, f64, bool, bool) = serde_json::from_str(json).ok()?;
    if !(x.is_finite() && y.is_finite()) {
        return None;
    }
    Some(SleepProbe { scroll: (x.max(0.0), y.max(0.0)), playing_media, unsaved })
}

/// No element fills the page any more. An older WebKit has its own name for it.
pub const LEAVE_FULL_SCREEN: &str = "(function(d){if(d.fullscreenElement)d.exitFullscreen().catch(function(){});\
else if(d.webkitFullscreenElement)d.webkitExitFullscreen()})(document)";

/// How far down the page is.
pub const SCROLL_TOP: &str = "window.scrollY||0";

pub fn parse_scroll_top(json: &str) -> Option<f64> {
    serde_json::from_str::<f64>(json).ok().filter(|y| y.is_finite())
}

/// At once, also where the site asks for a slow scroll: the next click reads where the page is.
pub fn scroll_to(y: f64) -> String {
    format!("window.scrollTo({{top:{:.1},behavior:'instant'}})", y.max(0.0))
}

/// Restore a saved scroll position once the page has loaded. Retries for a
/// second while late content (images, fonts) grows the page.
pub fn restore_scroll(x: f64, y: f64) -> String {
    let (x, y) = (x.max(0.0).round(), y.max(0.0).round());
    format!(
        "(function(x,y){{var n=0;function go(){{window.scrollTo(x,y);\
if((Math.abs(window.scrollY-y)>2||Math.abs(window.scrollX-x)>2)&&++n<10)setTimeout(go,100);}}go();}})({x},{y})"
    )
}

/// Parse a string returned by a script (JSON-encoded by the engine).
pub fn parse_string(json: &str) -> Option<String> {
    serde_json::from_str::<String>(json).ok()
}

/// Address of the image under a point given as shares of the page's width and height, or "".
pub fn image_address_at(x: f64, y: f64) -> String {
    format!(
        r#"(function(){{function find(root,x,y){{var all=root.elementsFromPoint(x,y);for(var i=0;i<all.length;i++){{var e=all[i],t=e.localName,r;if(e.shadowRoot&&e.shadowRoot!==root&&(r=find(e.shadowRoot,x,y)))return r;if(t==="iframe"&&e.contentDocument){{var b=e.getBoundingClientRect();if(r=find(e.contentDocument,x-b.left-e.clientLeft,y-b.top-e.clientTop))return r;}}if(t==="img"||t==="input"&&e.type==="image"){{if(r=e.currentSrc||e.src)return r;}}if(t==="image"&&e.href&&e.href.baseVal)return new URL(e.href.baseVal,e.baseURI).href;}}return"";}}try{{return find(document,{x}*innerWidth,{y}*innerHeight);}}catch(_){{return"";}}}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unclear_answer_about_a_page_counts_as_unsaved() {
        assert!(!has_unsaved("0") && !has_unsaved(" 0 "));
        for other in ["1", "", "null", "\"0\"", "-1", "{}"] {
            assert!(has_unsaved(other), "{other}");
        }
        assert!(unsaved_probe(true).contains("if(!true)return 0") && unsaved_probe(false).contains("if(!false)return 0"));
        assert!(!unsaved_probe(true).contains("userActivation"), "our own scripts count there");
    }

    #[test]
    fn hidden_elements_come_from_the_page_and_are_bounded() {
        let js = hide(Some("a[title=\"x\"] { display: none !important; }"), Hiding::Page, true);
        assert!(js.contains(r#"a[title=\"x\"] {"#) && js.ends_with(r#","mb-page",true)"#));
        assert!(hide(None, Hiding::Names, false).ends_with(r#"(null,"mb-names",false)"#));
        let read = parse_hidden(r#"[3,["ad","ad ão"],["top"]]"#);
        assert_eq!(read, Hidden { elements: 3, classes: vec!["ad".into(), "ad ão".into()], ids: vec!["top".into()] });
        for bad in ["", "null", "7", "[1]", "[\"7\",[],[]]", "{}", "[1,[2],[]]"] {
            assert_eq!(parse_hidden(bad), Hidden::default(), "{bad}");
        }
        assert_eq!(parse_hidden("[1e300,[],[]]").elements, 9_999);
        assert_eq!(parse_hidden("[-4,[],[]]").elements, 0);
        let long = format!("[1,[\"{}\",\"ok\"],[]]", "x".repeat(500));
        assert_eq!(parse_hidden(&long).classes, ["ok"]);
    }

    #[test]
    fn find_escapes_the_query() {
        let s = find("a\"); alert(1); (\"", 0);
        assert!(s.contains(r#""a\"); alert(1); (\"""#));
        assert!(s.ends_with(", 0)"));
        let s = find("</script>\n", -1);
        assert!(s.contains(r#""</script>\n""#));
    }

    #[test]
    fn parses_engine_results() {
        assert_eq!(parse_find(r#"{"total":12,"current":3}"#), Some(FindResult { total: 12, current: 3 }));
        assert_eq!(parse_find("null"), None);
        let p = parse_sleep_probe("[0,1840.5,true,false]").unwrap();
        assert_eq!((p.scroll, p.playing_media, p.unsaved), ((0.0, 1840.5), true, false));
        assert!(parse_sleep_probe("[0,0,false,true]").unwrap().unsaved);
        assert_eq!(parse_sleep_probe("[1,2]"), None);
        assert_eq!(parse_string(r#""https://a.com/i.png""#).as_deref(), Some("https://a.com/i.png"));
    }

    #[test]
    fn only_a_number_comes_back_from_the_page() {
        assert_eq!(parse_scroll_top("1840.5"), Some(1840.5));
        for wrong in ["null", "\"9\"", "[1]", "1e999", ""] {
            assert_eq!(parse_scroll_top(wrong), None, "{wrong}");
        }
        assert_eq!(scroll_to(1840.52), "window.scrollTo({top:1840.5,behavior:'instant'})");
        assert_eq!(scroll_to(-3.0), "window.scrollTo({top:0.0,behavior:'instant'})");
    }

    #[test]
    fn scroll_restore_is_numeric_only() {
        let s = restore_scroll(-5.0, 1200.4);
        assert!(s.ends_with("(0,1200)"));
    }

    #[test]
    fn block_probe_answers_are_parsed_defensively() {
        let list = parse_block_probe(
            r#"[["https://ads.example/a.js","s"],["https://x.example/p.gif","i"],["javascript:alert(1)","s"],["https://f.example/","f"],[1,2]]"#,
        );
        // A malformed entry makes the whole answer invalid: nothing is counted.
        assert!(list.is_empty());
        let list = parse_block_probe(
            r#"[["https://ads.example/a.js","s"],["https://x.example/p.gif","i"],["javascript:alert(1)","s"],["https://f.example/","zz"]]"#,
        );
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].1, ResourceType::Script);
        assert_eq!(list[1].1, ResourceType::Image);
        assert_eq!(list[2].1, ResourceType::Other);
        assert!(parse_block_probe("null").is_empty());
        assert!(parse_block_probe("not json").is_empty());
    }
}

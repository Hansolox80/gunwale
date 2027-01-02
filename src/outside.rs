//! Keeps the requests that we make ourselves (downloads, site icons, copied pictures) out of the local
//! network when a site on the Internet leads them there.
//!
//! The name in an address says little: any domain can point to `127.0.0.1` or to the router. So the
//! addresses that a name stands for are looked at, at the moment of the connection ([`Guard`]). A site
//! of the local network may go on using it, whatever its name is.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport};
use url::Url;

use crate::navigation::{is_local_host, is_local_ip};

/// Start of the error of a request that was led to an unsafe address.
pub const UNSAFE: &str = "unsafe address: ";

/// Where a redirect leads, unless a site on the Internet sends us into the local network, or from a
/// secure address to one that isn't.
pub fn redirect(from: &Url, location: &str) -> Option<Url> {
    let to = from.join(location.trim()).ok()?;
    let is_as_safe = to.scheme() == "https" || to.scheme() == "http" && from.scheme() == "http";
    (is_as_safe && (is_local(from) || !is_local(&to))).then_some(to)
}

pub fn is_local(url: &Url) -> bool {
    url.host_str().is_some_and(is_local_host)
}

/// A client for an address that this browser brings itself, as those of the public lists and of GitHub.
pub fn agent(config: Config) -> ureq::Agent {
    ureq::Agent::with_parts(config, EachAddress::default(), DefaultResolver::default())
}

/// A name often stands for several addresses. `ureq` goes on to the next one when an address is refused or
/// out of reach, but on Unix not when the system itself says no (a firewall or a route that lets only IPv4
/// out answers "permission denied"): the lists of the blocker never came on such a computer. And it asks all
/// of IPv6 before it asks IPv4: where nothing answers over IPv6, the time was over by then.
#[derive(Debug, Default)]
struct EachAddress(DefaultConnector);

impl Connector<()> for EachAddress {
    type Out = Box<dyn Transport>;

    fn connect(&self, details: &ConnectionDetails, chained: Option<()>) -> Result<Option<Self::Out>, ureq::Error> {
        both_families(&details.addrs, details.timeout, |addrs, timeout| {
            let details = ConnectionDetails {
                uri: details.uri,
                addrs,
                config: details.config,
                request_level: details.request_level,
                resolver: details.resolver,
                now: details.now,
                timeout,
                current_time: Arc::clone(&details.current_time),
                run_connector: Arc::clone(&details.run_connector),
                register_shutdown: Arc::clone(&details.register_shutdown),
            };
            self.0.connect(&details, chained)
        })
    }
}

fn list(addrs: impl IntoIterator<Item = SocketAddr>) -> ResolvedSocketAddrs {
    let mut list = DefaultResolver::default().empty();
    addrs.into_iter().for_each(|address| list.push(address));
    list
}

/// What the first address gets, with its handshake, when the name has addresses of the other family too.
const FIRST_FAMILY: Duration = Duration::from_secs(2);

/// Connect to one of `addrs`. When the first one doesn't answer soon, an address of the other family (IPv4
/// or IPv6) is next, and then one of each in turn. One that was only slow comes again at the end.
fn both_families<T>(
    addrs: &ResolvedSocketAddrs,
    timeout: NextTimeout,
    mut connect: impl FnMut(ResolvedSocketAddrs, NextTimeout) -> Result<T, ureq::Error>,
) -> Result<T, ureq::Error> {
    let (one, other): (Vec<SocketAddr>, Vec<_>) =
        addrs.iter().partition(|address| address.is_ipv6() == addrs[0].is_ipv6());
    if other.is_empty() {
        return past_refusals(addrs, |addrs| connect(addrs, timeout));
    }
    let (first, same) = (one[0], &one[1..]);
    let soon = timeout.not_zero().map_or(FIRST_FAMILY, |all| FIRST_FAMILY.min(*all / 2));
    let was_slow = match connect(list([first]), NextTimeout { after: soon.into(), ..timeout }) {
        Err(ureq::Error::Timeout(_)) => true,
        Err(ureq::Error::Io(_)) => false,
        result => return result,
    };
    tracing::debug!("the first address didn't answer: on to the other family");
    let turns = (0..addrs.len()).flat_map(|turn| [other.get(turn), same.get(turn)]).flatten().copied();
    let left = list(turns.chain(was_slow.then_some(first)));
    past_refusals(&left, |addrs| connect(addrs, timeout))
}

/// Connect to one of `addrs`, in their order. After each "permission denied" the first one is left out and
/// the rest is tried again.
fn past_refusals<T>(
    addrs: &ResolvedSocketAddrs,
    mut connect: impl FnMut(ResolvedSocketAddrs) -> Result<T, ureq::Error>,
) -> Result<T, ureq::Error> {
    let mut first = 0;
    loop {
        let left = list(addrs.iter().skip(first).copied());
        first += 1;
        match connect(left) {
            Err(ureq::Error::Io(e)) if e.kind() == ErrorKind::PermissionDenied && first < addrs.len() => {
                tracing::debug!("the system refused an address: {e}");
            }
            result => return result,
        }
    }
}

/// Refuses connections into the local network, unless the site that asks for them is there itself.
#[derive(Debug, Clone, Default)]
pub struct Guard {
    asking: Arc<Mutex<Option<Uri>>>,
}

impl Guard {
    /// `site`: the address of the page that asks, or where a download began.
    pub fn new(site: &str) -> Self {
        let guard = Self::default();
        guard.ask_for(site);
        guard
    }

    /// The next requests are for another site.
    pub fn ask_for(&self, site: &str) {
        if let Ok(mut asking) = self.asking.lock() {
            let site = Url::parse(site).ok().filter(|site| matches!(site.scheme(), "http" | "https"));
            *asking = site.and_then(|site| site.origin().ascii_serialization().parse().ok());
        }
    }

    /// A client that uses this guard. It has to follow redirects through [`redirect`] or none at all.
    pub fn agent(&self, config: Config) -> ureq::Agent {
        ureq::Agent::with_parts(config, EachAddress::default(), self.clone())
    }

    fn is_inside(&self, config: &Config, timeout: NextTimeout) -> bool {
        let Some(site) = self.asking.lock().ok().and_then(|asking| asking.clone()) else { return false };
        site.host().is_some_and(is_local_host)
            || DefaultResolver::default().resolve(&site, config, timeout).is_ok_and(|found| leads_inside(&found))
    }
}

impl Resolver for Guard {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = DefaultResolver::default().resolve(uri, config, timeout)?;
        // The proxy of the computer is often a program on it.
        let is_proxy = config.proxy().is_some_and(|proxy| proxy.uri().authority() == uri.authority());
        if !is_proxy && leads_inside(&found) && !self.is_inside(config, timeout) {
            return Err(ureq::Error::Other(format!("{UNSAFE}in the local network").into()));
        }
        Ok(found)
    }
}

fn leads_inside(found: &ResolvedSocketAddrs) -> bool {
    found.iter().any(|address| is_local_ip(address.ip()))
}

#[cfg(test)]
mod tests {
    use ureq::Timeout;

    use super::*;

    #[test]
    fn a_redirect_never_leads_into_the_local_network() {
        let next = |from: &str, to: &str| redirect(&Url::parse(from).unwrap(), to).map(String::from);
        let (site, lan) = ("https://example.com/i.png", "http://192.168.1.1/");
        assert_eq!(next(site, "/icons/i.png").as_deref(), Some("https://example.com/icons/i.png"));
        assert_eq!(next(site, "https://cdn.test/i.png").as_deref(), Some("https://cdn.test/i.png"));
        assert_eq!(next("http://example.com/i.png", site).as_deref(), Some(site));
        assert_eq!(next("http://example.com/", "http://example.com/i.png").as_deref(), Some("http://example.com/i.png"));
        assert_eq!(next(lan, "/i.png").as_deref(), Some("http://192.168.1.1/i.png"));
        for to in ["http://192.168.1.1/reboot", "https://localhost/", "http://[::1]/", "http://localhost./", "http://[::ffff:10.0.0.1]/", "file:///etc/passwd", "http://example.com/i.png"] {
            assert_eq!(next(site, to), None, "{to}");
        }
        assert_eq!(next("http://example.com/", "http://10.0.0.1/"), None);
    }

    #[test]
    fn an_address_that_the_system_refuses_is_not_the_last_one() {
        let addrs = list(["[2001:db8::1]:443", "[2001:db8::2]:443", "192.0.2.1:443"].map(|name| name.parse().unwrap()));
        let io = |kind: ErrorKind| ureq::Error::Io(kind.into());
        // As `ureq` does: the first address that the system refuses ends the try.
        let works = past_refusals(&addrs, |left| match left[0].ip() {
            ip if ip.is_ipv6() => Err(io(ErrorKind::PermissionDenied)),
            ip => Ok(ip.to_string()),
        });
        assert_eq!(works.unwrap(), "192.0.2.1");
        for (kind, times) in [(ErrorKind::PermissionDenied, 3), (ErrorKind::ConnectionRefused, 1)] {
            let mut asked = 0;
            let failed: Result<(), _> = past_refusals(&addrs, |_| {
                asked += 1;
                Err(io(kind))
            });
            assert!(matches!(failed, Err(ureq::Error::Io(e)) if e.kind() == kind));
            assert_eq!(asked, times, "{kind:?}");
        }
    }

    /// Many networks give a computer an IPv6 address and a route, and then nothing answers there.
    #[test]
    fn a_silent_family_leaves_time_for_the_other_one() {
        let of = |secs| NextTimeout { after: Duration::from_secs(secs).into(), reason: Timeout::Connect, ..Default::default() };
        let (a, b, c) = ("[2001:db8::a]:443", "[2001:db8::b]:443", "[2001:db8::c]:443");
        let (x, y) = ("192.0.2.1:443", "192.0.2.2:443");
        let asked = |names: &[&str], secs: u64, first: fn() -> ureq::Error| {
            let mut asked = Vec::new();
            let result = both_families(&list(names.iter().map(|name| name.parse().unwrap())), of(secs), |addrs, timeout| {
                asked.push((addrs.iter().map(ToString::to_string).collect::<Vec<_>>(), timeout.after.as_secs_f32()));
                if asked.len() == 1 { Err(first()) } else { Ok(()) }
            });
            (asked, result.is_ok())
        };
        let silent = || ureq::Error::Timeout(Timeout::Connect);
        let told = |names: &[&str], secs: f32| (names.iter().map(ToString::to_string).collect::<Vec<_>>(), secs);
        assert_eq!(asked(&[a, b, c, x, y], 10, silent), (vec![told(&[a], 2.0), told(&[x, b, y, c, a], 10.0)], true));
        assert_eq!(asked(&[x, a], 3, silent), (vec![told(&[x], 1.5), told(&[a, x], 3.0)], true), "a short limit");
        // One that said no isn't asked twice.
        let refused = || ureq::Error::Io(ErrorKind::PermissionDenied.into());
        assert_eq!(asked(&[a, b, x], 10, refused), (vec![told(&[a], 2.0), told(&[x, b], 10.0)], true));
        // Nothing changes with one family, and a server with a wrong certificate has answered.
        assert_eq!(asked(&[a, b], 10, silent), (vec![told(&[a, b], 10.0)], false));
        assert_eq!(asked(&[a, x], 10, || ureq::Error::Tls("wrong certificate")), (vec![told(&[a], 2.0)], false));
    }

    /// `localhost` stands for any name that leads to this computer: only the resolver sees it.
    #[test]
    fn a_name_is_judged_by_where_it_leads() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::Write;
            for mut stream in listener.incoming().flatten() {
                let _ = std::io::Read::read(&mut stream, &mut [0; 1024]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
        });
        let config = || ureq::Agent::config_builder().proxy(None).build();
        let ask = |site: &str| {
            Guard::new(site).agent(config()).get(format!("http://localhost:{port}/")).call().map(|res| res.status().as_u16())
        };
        // An address of the documentation: outside, and never asked itself.
        let refused = ask("https://203.0.113.1/").unwrap_err().to_string();
        assert!(refused.contains(UNSAFE), "{refused}");
        assert_eq!(ask(&format!("http://127.0.0.1:{port}/page")).unwrap(), 200, "a site of this computer");
        assert!(ask("").is_err());
        let guard = Guard::new("https://203.0.113.1/");
        guard.ask_for("http://localhost/");
        assert!(guard.agent(config()).get(format!("http://localhost:{port}/")).call().is_ok());
    }
}

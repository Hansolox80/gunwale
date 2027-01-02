//! Keeps the requests that we make ourselves (downloads, site icons, copied pictures) out of the local
//! network when a site on the Internet leads them there.
//!
//! The name in an address says little: any domain can point to `127.0.0.1` or to the router. So the
//! addresses that a name stands for are looked at, at the moment of the connection ([`Guard`]). A site
//! of the local network may go on using it, whatever its name is.

use std::io::ErrorKind;
use std::sync::{Arc, Mutex};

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
/// out answers "permission denied"): the lists of the blocker never came on such a computer.
#[derive(Debug, Default)]
struct EachAddress(DefaultConnector);

impl Connector<()> for EachAddress {
    type Out = Box<dyn Transport>;

    fn connect(&self, details: &ConnectionDetails, chained: Option<()>) -> Result<Option<Self::Out>, ureq::Error> {
        past_refusals(&details.addrs, |addrs| {
            let details = ConnectionDetails {
                uri: details.uri,
                addrs,
                config: details.config,
                request_level: details.request_level,
                resolver: details.resolver,
                now: details.now,
                timeout: details.timeout,
                current_time: Arc::clone(&details.current_time),
                run_connector: Arc::clone(&details.run_connector),
                register_shutdown: Arc::clone(&details.register_shutdown),
            };
            self.0.connect(&details, chained)
        })
    }
}

/// Connect to one of `addrs`, in their order. After each "permission denied" the first one is left out and
/// the rest is tried again.
fn past_refusals<T>(
    addrs: &ResolvedSocketAddrs,
    mut connect: impl FnMut(ResolvedSocketAddrs) -> Result<T, ureq::Error>,
) -> Result<T, ureq::Error> {
    let mut first = 0;
    loop {
        let mut left = DefaultResolver::default().empty();
        addrs.iter().skip(first).for_each(|address| left.push(*address));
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
        let mut addrs = DefaultResolver::default().empty();
        for address in ["[2001:db8::1]:443", "[2001:db8::2]:443", "192.0.2.1:443"] {
            addrs.push(address.parse().unwrap());
        }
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

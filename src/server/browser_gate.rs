//! The browser gate of a wallet served with no bearer token: a web page is
//! answered only from a host the operator lists in `ALLOWED_ORIGINS`.
//!
//! A program (the x402 skill, the MCP companion, an app's payer, `curl`)
//! sends none of a browser's marks and is answered. A browser
//! marks a call that leaves its page's own origin: a preflight (`OPTIONS`
//! with `Access-Control-Request-Method`) or `Sec-Fetch-Site: cross-site` or
//! `same-site`. Every `Sec-Fetch-Site` line is read: one whose value is not
//! `same-origin` or `none` (an unknown value, a list, a line that is not
//! text) marks the call too. With no bearer set:
//!
//! - a marked call whose `Origin` host is not listed is refused, 403
//!   `ORIGIN_NOT_ALLOWED`, before its body is read;
//! - on a loopback bind, a call addressed to a DNS name that is not
//!   `localhost` or a listed host is refused, 403 `HOST_NOT_ALLOWED` (an
//!   address literal passes). Every `Host` line and the request line's
//!   authority are judged, and each must pass; a `Host` line that is not
//!   text is refused;
//! - the cross-origin grant (every `access-control-*` header) goes to a
//!   listed `Origin` alone.
//!
//! With a bearer set the gate does nothing: the bearer is the guard.
//! `/arc-callback` carries its own token and is outside both refusals.
//!
//! The list's entry form is the 0.19 line's (`config/originator.rs` there):
//! comma-separated originators, a host with an optional port, no scheme,
//! lowercased; an entry grants its hostname (every port of that host). On
//! this line the list governs a browser's calls alone.

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// The variable the list is read from.
pub const VARIABLE: &str = "ALLOWED_ORIGINS";

/// The rule an entry carrying a scheme breaks (the 0.19 line's words).
pub const SCHEME: &str =
    "an originator: a domain name with an optional port, without a URL scheme \
                      (`localhost`, `app.example:8443`; the reference's prepareOriginator); \
                      this entry carries a scheme";
/// The rule an entry carrying credentials, a path, a query or a fragment
/// breaks.
pub const PARTS: &str = "an originator: a domain name with an optional port, without credentials, \
                     a path, a query parameter or a fragment (the reference's prepareOriginator)";
/// The rule an entry whose name is not a hostname, or whose port is not
/// one, breaks.
pub const NAME: &str =
    "an originator: a DNS hostname, `localhost` or an IP address, with an optional \
                    port (the reference's prepareOriginator)";

/// An `ALLOWED_ORIGINS` entry refused, and the rule it breaks. Its text is
/// the binary's refusal at start, in the 0.19 line's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginRefused {
    entry: String,
    rule: &'static str,
}

#[allow(dead_code)] // read by a crate that builds the server, and the tests
impl OriginRefused {
    /// The entry refused, trimmed, as given.
    #[must_use]
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The rule it breaks: [`SCHEME`], [`PARTS`] or [`NAME`].
    #[must_use]
    pub fn rule(&self) -> &'static str {
        self.rule
    }
}

impl std::fmt::Display for OriginRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{VARIABLE} is {:?}, which is not {}: set it so, or unset it for the default",
            self.entry, self.rule
        )
    }
}

impl std::error::Error for OriginRefused {}

/// The hosts the operator lists: a page of one of them is answered with
/// no bearer set. Empty (the default) lists none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedOrigins {
    /// Each entry as listed, lowercased (`app.example:8443`).
    entries: Vec<String>,
    /// Each entry's hostname, the grant's key (`app.example`, `[::1]`).
    hosts: Vec<String>,
}

impl AllowedOrigins {
    /// The list of `value`, as `ALLOWED_ORIGINS` holds it: comma-separated
    /// entries, blanks skipped; blank lists none.
    ///
    /// # Errors
    ///
    /// The leftmost entry that is not an originator, and the rule it breaks.
    pub fn parse(value: &str) -> Result<Self, OriginRefused> {
        let mut list = Self::default();
        for entry in value.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let checked = checked(entry).map_err(|rule| OriginRefused {
                entry: entry.to_string(),
                rule,
            })?;
            let host = hostname_of_entry(&checked).ok_or(OriginRefused {
                entry: entry.to_string(),
                rule: NAME,
            })?;
            list.entries.push(checked);
            if !list.hosts.contains(&host) {
                list.hosts.push(host);
            }
        }
        Ok(list)
    }

    /// The list from the environment's `ALLOWED_ORIGINS`; unset, or a value
    /// that is not Unicode, lists none.
    ///
    /// # Errors
    ///
    /// An entry that is not an originator, named with its rule.
    pub fn from_env() -> Result<Self, OriginRefused> {
        match std::env::var(VARIABLE) {
            Ok(value) => Self::parse(&value),
            Err(_) => Ok(Self::default()),
        }
    }

    /// The entries as listed, lowercased.
    #[allow(dead_code)] // read by a crate that builds the server, and the tests
    #[must_use]
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Whether `host` (a hostname, compared without its port, in any case,
    /// a trailing dot dropped) is a listed host.
    #[must_use]
    pub fn lists_host(&self, host: &str) -> bool {
        let host = normal_host(host);
        self.hosts.contains(&host)
    }

    /// Whether the `Origin` header value `origin` is a listed host's.
    #[must_use]
    pub fn admits_origin(&self, origin: &str) -> bool {
        origin_host(origin).is_some_and(|h| self.lists_host(&h))
    }
}

/// An entry checked as the 0.19 line checks an originator, lowercased; the
/// refusal names the rule.
///
/// # Errors
///
/// The rule the entry breaks: a scheme; credentials, a path, a query or a
/// fragment; a name that is not a hostname, or a port that is not one.
pub fn checked(entry: &str) -> Result<String, &'static str> {
    let entry = entry.trim().to_ascii_lowercase();
    if has_scheme(&entry) {
        return Err(SCHEME);
    }
    if entry
        .chars()
        .any(|c| matches!(c, '/' | '?' | '#' | '@' | '\\') || c.is_whitespace())
    {
        return Err(PARTS);
    }
    // A port, when named, is 1 to 5 digits up to 65535 (`localhost:` is
    // refused, not read as `localhost`).
    let port = match entry.rfind([':', ']']) {
        Some(at) if entry.as_bytes()[at] == b':' => Some(&entry[at + 1..]),
        _ => None,
    };
    if port.is_some_and(|p| !(1..=5).contains(&p.len()) || p.parse::<u16>().is_err()) {
        return Err(NAME);
    }
    let url = url::Url::parse(&format!("https://{entry}")).map_err(|_| NAME)?;
    let host = url.host().ok_or(NAME)?;
    let named = match host {
        url::Host::Domain(name) => {
            name == "localhost"
                || name.split('.').all(|label| {
                    let b = label.as_bytes();
                    (1..=63).contains(&b.len())
                        && b[0].is_ascii_alphanumeric()
                        && b[b.len() - 1].is_ascii_alphanumeric()
                        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
                })
        }
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => true,
    };
    if named {
        Ok(entry)
    } else {
        Err(NAME)
    }
}

/// `^[a-zA-Z][a-zA-Z\d+\-.]*:\/\/`, the reference's test for a scheme.
#[must_use]
pub fn has_scheme(name: &str) -> bool {
    let Some((scheme, _)) = name.split_once("://") else {
        return false;
    };
    scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// A checked entry's hostname (`app.example:8443` is `app.example`).
fn hostname_of_entry(entry: &str) -> Option<String> {
    let url = url::Url::parse(&format!("https://{entry}")).ok()?;
    url.host_str().map(normal_host)
}

/// A hostname compared: lowercased, a trailing dot dropped.
fn normal_host(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    host.strip_suffix('.').map(str::to_string).unwrap_or(host)
}

/// The hostname of an `Origin` header's value (`https://App.Example:8443`
/// is `app.example`); `null` or a value no URL parser reads is none.
#[must_use]
pub fn origin_host(origin: &str) -> Option<String> {
    let url = url::Url::parse(origin.trim()).ok()?;
    url.host_str().map(normal_host)
}

/// The hostname of a `Host` header or a request's authority, its port
/// dropped (`LOCALHOST.:3322` is `localhost`, `[::1]:3322` is `[::1]`).
/// After a bracketed literal's `]` only a port may follow (`:` and digits):
/// anything else leaves the whole value, lowercased, which is no address
/// (`[::1]evil.test` is not `[::1]`).
fn host_without_port(authority: &str) -> String {
    let a = authority.trim();
    let name = if a.starts_with('[') {
        match a.find(']') {
            Some(end) => {
                let rest = &a[end + 1..];
                let port_only = rest.is_empty()
                    || rest
                        .strip_prefix(':')
                        .is_some_and(|port| port.bytes().all(|b| b.is_ascii_digit()));
                if !port_only {
                    return a.to_ascii_lowercase();
                }
                &a[..=end]
            }
            None => a,
        }
    } else {
        match a.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
            _ => a,
        }
    };
    normal_host(name)
}

/// The host rule, for one name a request is addressed to (a `Host` line,
/// or the request line's authority; none passes): it passes when its name
/// is an address literal (IPv4, a bracketed IPv6), `localhost`, or a host
/// `listed` names. A name under `.localhost` is a DNS name like any other:
/// it passes only when listed. Compared without the port, in any case, a
/// trailing dot dropped.
#[must_use]
pub fn host_allowed(authority: Option<&str>, listed: &AllowedOrigins) -> bool {
    let Some(authority) = authority else {
        return true;
    };
    let name = host_without_port(authority);
    if name.is_empty() {
        return true;
    }
    let v6 = name
        .strip_prefix('[')
        .and_then(|n| n.strip_suffix(']'))
        .is_some_and(|n| n.parse::<std::net::Ipv6Addr>().is_ok());
    if v6 || name.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    name == "localhost" || listed.lists_host(&name)
}

/// Every name a request is addressed to: each `Host` line, in order, then
/// the request line's authority when it has one. A `Host` line that is
/// not text is `None`.
#[must_use]
pub fn request_hosts(headers: &HeaderMap, uri: &Uri) -> Vec<Option<String>> {
    headers
        .get_all(axum::http::header::HOST)
        .iter()
        .map(|v| v.to_str().ok().map(str::to_string))
        .chain(uri.authority().map(|a| Some(a.as_str().to_string())))
        .collect()
}

/// The host rule over a whole request: it passes only when each name it is
/// addressed to ([`request_hosts`]) passes [`host_allowed`]; a request with
/// no `Host` line and no authority passes.
///
/// # Errors
///
/// The leftmost name refused, without its port, or `None` for a `Host`
/// line that is not text.
pub fn request_host_allowed(
    headers: &HeaderMap,
    uri: &Uri,
    listed: &AllowedOrigins,
) -> Result<(), Option<String>> {
    for name in request_hosts(headers, uri) {
        match name {
            None => return Err(None),
            Some(name) if !host_allowed(Some(&name), listed) => {
                return Err(Some(host_without_port(&name)))
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The names a request is addressed to, as one log field (`-` for none,
/// `?` for a line that is not text).
#[must_use]
pub fn hosts_shown(headers: &HeaderMap, uri: &Uri) -> String {
    let names: Vec<String> = request_hosts(headers, uri)
        .into_iter()
        .map(|n| n.unwrap_or_else(|| "?".to_string()))
        .collect();
    if names.is_empty() {
        "-".to_string()
    } else {
        names.join(", ")
    }
}

/// The browser's mark on a call that leaves its page's own origin: a
/// preflight, or a `Sec-Fetch-Site` line whose value (trimmed, in any case)
/// is not `same-origin` or `none`. Every line is read: `cross-site` and
/// `same-site` are named as such; an unknown value, a list in one line and
/// a line that is not text are `other`. No such line is no mark.
fn mark_of(method: &Method, headers: &HeaderMap) -> Option<&'static str> {
    if method == Method::OPTIONS && headers.contains_key("access-control-request-method") {
        return Some("preflight");
    }
    headers.get_all("sec-fetch-site").iter().find_map(|v| {
        let value = v.to_str().ok().map(|v| v.trim().to_ascii_lowercase());
        match value.as_deref() {
            Some("same-origin" | "none") => None,
            Some("cross-site") => Some("cross-site"),
            Some("same-site") => Some("same-site"),
            _ => Some("other"),
        }
    })
}

/// The code a call that leaves its page's origin is refused with.
pub const ORIGIN_NOT_ALLOWED: &str = "ORIGIN_NOT_ALLOWED";
/// The code a call addressed to a name not allowed is refused with.
pub const HOST_NOT_ALLOWED: &str = "HOST_NOT_ALLOWED";

/// The refusal: 403, this line's error shape, no `access-control-*`
/// header, one line at warn (never a body).
fn refuse(
    code: &'static str,
    message: String,
    path: &str,
    host: &str,
    origin: Option<&str>,
    mark: &str,
) -> Response {
    tracing::warn!(
        path = %path,
        host = ?host,
        origin = origin.unwrap_or("-"),
        mark = %mark,
        code = code,
        "browser_call_refused"
    );
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "code": code, "message": message })),
    )
        .into_response()
}

/// Every `access-control-*` header of `response` removed: an origin the
/// list does not name is granted nothing.
fn strip_grant(response: &mut Response) {
    let names: Vec<_> = response
        .headers()
        .keys()
        .filter(|name| name.as_str().starts_with("access-control-"))
        .cloned()
        .collect();
    for name in names {
        response.headers_mut().remove(name);
    }
}

/// The gate's middleware: after the bearer, before the body is read, the
/// start's heal and the spending lock.
pub(crate) async fn gate(request: Request, next: Next) -> Response {
    let config = request.extensions().get::<super::ServerConfig>().cloned();
    let list = request
        .extensions()
        .get::<AllowedOrigins>()
        .cloned()
        .unwrap_or_default();
    // With a bearer set, the bearer is the guard: nothing of the gate runs.
    if config.as_ref().is_some_and(|c| c.auth_token.is_some()) {
        return next.run(request).await;
    }
    let origin: Option<String> = request
        .headers()
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let listed = origin.as_deref().is_some_and(|o| list.admits_origin(o));
    let path = request.uri().path().to_string();
    let host = hosts_shown(request.headers(), request.uri());

    // `/arc-callback` is called by a broadcaster's server under the
    // operator's public name and carries its own token.
    if path != "/arc-callback" {
        if let Some(mark) = mark_of(request.method(), request.headers()) {
            if !listed {
                let named = origin
                    .as_deref()
                    .and_then(origin_host)
                    .map(|h| format!("the page's host `{h}`"))
                    .unwrap_or_else(|| "the page's host".to_string());
                return refuse(
                    ORIGIN_NOT_ALLOWED,
                    format!(
                        "this wallet has no bearer token set and answers a web page only from a \
                         host listed in ALLOWED_ORIGINS: list {named} in ALLOWED_ORIGINS and \
                         restart the wallet, or set AUTH_TOKEN and send it as the bearer"
                    ),
                    &path,
                    &host,
                    origin.as_deref(),
                    mark,
                );
            }
        }
        let loopback = config
            .as_ref()
            .is_none_or(|c| c.bind_addr.to_canonical().is_loopback());
        let judged = if loopback {
            request_host_allowed(request.headers(), request.uri(), &list)
        } else {
            Ok(())
        };
        if let Err(refused) = judged {
            let name = refused.map_or_else(
                || "a Host line that is not text".to_string(),
                |n| format!("`{n}`"),
            );
            return refuse(
                HOST_NOT_ALLOWED,
                format!(
                    "this wallet has no bearer token set and answers a request addressed to \
                     {name} only when that name is listed in ALLOWED_ORIGINS: call it as \
                     localhost or by its address, list the name in ALLOWED_ORIGINS and restart \
                     the wallet, or set AUTH_TOKEN and send it as the bearer"
                ),
                &path,
                &host,
                origin.as_deref(),
                "host",
            );
        }
    }

    let mut response = next.run(request).await;
    if !listed {
        strip_grant(&mut response);
    }
    response
}

/// Whether a request declares a JSON body (`application/json`, or any
/// `+json` type): the rule axum's `Json` extractor reads.
pub(crate) fn declares_json(headers: &HeaderMap) -> bool {
    let Some(ct) = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v: &HeaderValue| v.to_str().ok())
    else {
        return false;
    };
    let essence = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match essence.split_once('/') {
        Some(("application", sub)) => sub == "json" || sub.ends_with("+json"),
        _ => false,
    }
}

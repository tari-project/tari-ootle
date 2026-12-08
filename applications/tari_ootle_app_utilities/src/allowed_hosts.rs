//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

//! The host names a request may address a local HTTP service by.
//!
//! A browser enforces the same-origin policy by host *name*, not by the address the name resolves
//! to. A page whose name resolves to the service's address is same-origin with itself, so its
//! requests reach the service with no CORS check, carrying that foreign name in `Host`. Serving only
//! names the operator recognises keeps such pages out, whatever the CORS or authentication setting.

use std::net::IpAddr;

use axum::{
    extract::{Request, State},
    http::{StatusCode, header::HOST, uri::Authority},
    middleware::Next,
    response::{IntoResponse, Response},
};
use log::*;

const LOG_TARGET: &str = "tari::ootle::app_utilities::allowed_hosts";

#[derive(Debug, Clone)]
pub struct AllowedHosts {
    any: bool,
    names: Vec<String>,
    setting: &'static str,
}

impl AllowedHosts {
    /// Allows `names` (`*` allows every name) beside the names [`Self::permits`] always accepts.
    /// `setting` is the configuration key that lists the names; a refusal logs it so the operator
    /// knows where to add a name.
    pub fn new<I, S>(setting: &'static str, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let names = names
            .into_iter()
            .map(|host| host.as_ref().trim().to_ascii_lowercase())
            .filter(|host| !host.is_empty())
            .collect::<Vec<_>>();
        let any = names.iter().any(|host| host == "*");
        Self { any, names, setting }
    }

    /// True if a request naming `host` (without a port) may be served.
    ///
    /// An IP literal is always accepted: it names no domain whose resolution someone else controls,
    /// so a page reaching the service by it is either served from that address or cross-origin and
    /// held to CORS. The same holds for `localhost` and its subdomains, which resolve to loopback by
    /// definition.
    pub fn permits(&self, host: &str) -> bool {
        if self.any {
            return true;
        }
        let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        if host.parse::<IpAddr>().is_ok() {
            return true;
        }
        let host = host.to_ascii_lowercase();
        let is_localhost_subdomain = host
            .strip_suffix(".localhost")
            .is_some_and(|sub| sub.split('.').all(|label| !label.is_empty()));
        host == "localhost" || is_localhost_subdomain || self.names.contains(&host)
    }
}

/// Refuses a request that names a host [`AllowedHosts`] does not permit. The host comes from the
/// request URI's authority (HTTP/2, absolute-form) or else the `Host` header. A request carrying
/// neither is served: every browser request carries one.
fn parse_host_authority(raw: &[u8]) -> Option<Authority> {
    let authority = Authority::try_from(raw).ok()?;
    if authority.as_str().contains('@') {
        return None;
    }
    Some(authority)
}

fn validate_request_host<B>(allowed: &AllowedHosts, request: &axum::http::Request<B>) -> Result<(), Option<String>> {
    let uri_authority = match request.uri().authority() {
        Some(authority) => {
            if authority.as_str().contains('@') {
                return Err(None);
            }
            if !allowed.permits(authority.host()) {
                return Err(Some(authority.host().to_string()));
            }
            Some(authority)
        },
        None => None,
    };

    let mut host_headers = request.headers().get_all(HOST).iter();
    if let Some(first) = host_headers.next() {
        if host_headers.next().is_some() {
            return Err(None);
        }
        let Some(host_authority) = parse_host_authority(first.as_bytes()) else {
            return Err(None);
        };
        if !allowed.permits(host_authority.host()) {
            return Err(Some(host_authority.host().to_string()));
        }
        if uri_authority.is_some_and(|u| !u.host().eq_ignore_ascii_case(host_authority.host())) {
            return Err(Some(host_authority.host().to_string()));
        }
    }

    Ok(())
}

pub async fn check_host(State(allowed): State<AllowedHosts>, request: Request, next: Next) -> Response {
    match validate_request_host(&allowed, &request) {
        Ok(()) => next.run(request).await,
        Err(Some(host)) => {
            warn!(
                target: LOG_TARGET,
                "🚫 Refused a request addressed to '{}'. Add the name to {} if this service is meant to be reached \
                 by it.",
                host,
                allowed.setting
            );
            misdirected()
        },
        Err(None) => misdirected(),
    }
}

fn misdirected() -> Response {
    (
        StatusCode::MISDIRECTED_REQUEST,
        "This server does not serve the requested host name",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(hosts: &[&str]) -> AllowedHosts {
        AllowedHosts::new("test.allowed_hosts", hosts)
    }

    #[test]
    fn local_names_and_ip_literals_are_permitted() {
        let allowed = allowed(&[]);
        for host in [
            "localhost",
            "LocalHost",
            "wallet.localhost",
            "127.0.0.1",
            "192.168.1.20",
            "[::1]",
            "::1",
        ] {
            assert!(allowed.permits(host), "{host}");
        }
    }

    #[test]
    fn other_names_are_refused() {
        let allowed = allowed(&[]);
        for host in [
            "wallet.example.com",
            "localhost.example.com",
            "127.0.0.1.example.com",
            "",
        ] {
            assert!(!allowed.permits(host), "{host}");
        }
    }

    #[test]
    fn configured_names_are_permitted() {
        let allowed = allowed(&["Wallet.Internal ", ""]);
        assert!(allowed.permits("wallet.internal"));
        assert!(!allowed.permits("other.example.com"));
    }

    #[test]
    fn a_wildcard_permits_every_name() {
        assert!(allowed(&["*"]).permits("wallet.example.com"));
    }

    #[test]
    fn empty_localhost_labels_are_refused() {
        let allowed = allowed(&[]);
        assert!(!allowed.permits(".localhost"));
        assert!(!allowed.permits("..localhost"));
        assert!(!allowed.permits("wallet..localhost"));
        assert!(allowed.permits("sub.wallet.localhost"));
    }

    #[test]
    fn request_host_validation_rejects_userinfo_duplicates_and_mismatches() {
        let allowed = allowed(&[]);

        let userinfo_req = axum::http::Request::builder()
            .uri("/json_rpc")
            .header(HOST, "evil.com@localhost")
            .body(())
            .unwrap();
        assert!(validate_request_host(&allowed, &userinfo_req).is_err());

        let mismatch_req = axum::http::Request::builder()
            .uri("http://localhost:18000/json_rpc")
            .header(HOST, "evil.com")
            .body(())
            .unwrap();
        assert!(validate_request_host(&allowed, &mismatch_req).is_err());

        let duplicate_req = axum::http::Request::builder()
            .uri("/json_rpc")
            .header(HOST, "localhost")
            .header(HOST, "evil.com")
            .body(())
            .unwrap();
        assert!(validate_request_host(&allowed, &duplicate_req).is_err());

        let matching_req = axum::http::Request::builder()
            .uri("http://localhost:18000/json_rpc")
            .header(HOST, "localhost:18000")
            .body(())
            .unwrap();
        assert!(validate_request_host(&allowed, &matching_req).is_ok());
    }
}

//! Where a request comes from. One type and one way to read it, for every limit there is.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};

/// What callers count as when nobody can say where they are.
const UNKNOWN: &str = "unknown";
/// Written by the function at the edge, `SayAddress` in `infra/lib/template.mjs`, and by nothing else.
pub const EDGE_SAW: &str = "x-harbor-address";
pub const EDGE_RAN: &str = "x-harbor-edge-ran";
/// Asked with an address, answered with yes or no. `infra/check-address.mjs` uses it.
pub const COUNTED_AS: &str = "x-harbor-counted-as";

/// The caller's address, as the code in front of the routes saw it. Only that code may put one on a request.
#[derive(Clone, Debug)]
pub struct Address(pub String);

impl Address {
    pub fn of(parts: &Parts) -> Self {
        let known = parts.extensions.get::<Address>().cloned();
        let direct = || parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|a| Address::at(a.0.ip()));
        known.or_else(direct).unwrap_or_else(|| Address(UNKNOWN.into()))
    }

    /// One machine has one form here, also when it is written as IPv4 inside IPv6.
    pub fn at(ip: IpAddr) -> Self {
        Address(ip.to_canonical().to_string())
    }

    /// On AWS. A function at the edge writes the caller's address over whatever the caller sent under
    /// that name, and beside it a key that only this install's edge has. Where it has not run on a
    /// request, as while an update spreads, the key is missing and a caller may have written the
    /// address. All such callers count as one, which is too strict and never too loose.
    pub fn from_the_edge(headers: &HeaderMap, key: &str) -> Self {
        let one = |name: &str| {
            let mut all = headers.get_all(name).iter();
            all.next().filter(|_| all.next().is_none()).and_then(|v| v.to_str().ok())
        };
        let ran = !key.is_empty() && one(EDGE_RAN) == Some(key);
        one(EDGE_SAW).filter(|_| ran).and_then(|v| v.parse::<IpAddr>().ok()).map_or_else(|| Address(UNKNOWN.into()), Self::at)
    }

    /// What a limit counts. A home or a building with long addresses is given a whole network of them, so there it is
    /// the network.
    pub fn network(&self) -> String {
        match self.0.parse() {
            Ok(IpAddr::V6(ip)) => {
                let [a, b, c, d, ..] = ip.segments();
                format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
            }
            _ => self.0.clone(),
        }
    }

    /// The address to write down beside what somebody signed or agreed to. Nothing when nobody knows it.
    pub fn known(&self) -> Option<&str> {
        Some(self.0.as_str()).filter(|a| *a != UNKNOWN)
    }

    /// Says yes or no to a caller who asks whether they are counted as the address they name.
    /// It never says which address it is instead.
    pub fn is_it(&self, asked: &HeaderMap) -> Option<HeaderValue> {
        let named = asked.get(COUNTED_AS)?.to_str().ok()?;
        let same = named == self.0 || named.parse::<IpAddr>().is_ok_and(|ip| Self::at(ip).0 == self.0);
        Some(HeaderValue::from_static(if same { "yes" } else { "no" }))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Address {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self::of(parts))
    }
}

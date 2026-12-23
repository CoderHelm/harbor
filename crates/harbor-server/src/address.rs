//! Where a request comes from. One type and one way to read it, for every limit there is.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};

/// What callers count as when nobody can say where they are.
const UNKNOWN: &str = "unknown";
/// Asked with an address, answered with yes or no. `infra/check-address.mjs` uses it.
pub const COUNTED_AS: &str = "x-harbor-counted-as";
const SAID_BY_THE_EDGE: &str = "x-harbor-address";

/// The caller's address, as the code in front of the routes saw it. Only that code may put one on a request.
#[derive(Clone, Debug)]
pub struct Address(pub String);

impl Address {
    pub fn of(parts: &Parts) -> Self {
        let known = parts.extensions.get::<Address>().cloned();
        let direct = || parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|a| Address(a.0.ip().to_string()));
        known.or_else(direct).unwrap_or_else(|| Address(UNKNOWN.into()))
    }

    /// On AWS. The edge writes the caller's address after anything the caller wrote, and the gateway
    /// writes the edge's after that, so the caller's is the last but one. `gateway_saw` is who the
    /// gateway says called it. When that is not the last entry, the order is not this one and any
    /// entry may be made up. All callers then count as one, which is too strict and never too loose.
    pub fn behind_the_edge(headers: &HeaderMap, gateway_saw: Option<&str>) -> Self {
        let all: Vec<&str> = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).map(str::trim).collect();
        let ip = |text: &str| text.parse::<IpAddr>().ok().map(|a| a.to_canonical());
        let caller = match all.as_slice() {
            [.., caller, edge] if ip(edge).is_some() && ip(edge) == gateway_saw.and_then(ip) => ip(caller),
            _ => None,
        };
        Address(caller.map_or_else(|| UNKNOWN.into(), |a| a.to_string()))
    }

    /// On AWS, where the edge runs a function that writes down who called it, over whatever the caller
    /// wrote. Only for an install that has this function, or a caller could name any address.
    pub fn the_edge_says(headers: &HeaderMap) -> Self {
        let caller = headers.get(SAID_BY_THE_EDGE).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<IpAddr>().ok());
        Address(caller.map_or_else(|| UNKNOWN.into(), |a| a.to_canonical().to_string()))
    }

    /// What it counts as wherever requests are counted. A home or an office has a whole range of the long kind, and
    /// could use another one every time, so they count as one.
    pub fn counted(&self) -> String {
        match self.0.parse::<IpAddr>().map(|a| a.to_canonical()) {
            Ok(IpAddr::V6(a)) => format!("{:x?}", &a.segments()[..4]),
            Ok(IpAddr::V4(a)) => a.to_string(),
            Err(_) => UNKNOWN.into(),
        }
    }

    /// Says yes or no to a caller who asks whether they are counted as the address they name.
    /// It never says which address it is instead.
    pub fn is_it(&self, asked: &HeaderMap) -> Option<HeaderValue> {
        let named = asked.get(COUNTED_AS)?.to_str().ok()?;
        Some(HeaderValue::from_static(if named == self.0 { "yes" } else { "no" }))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Address {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self::of(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::Address;

    #[test]
    fn an_address_counts_as_one_home() {
        let counted = |text: &str| Address(text.into()).counted();
        assert_eq!(counted("2001:db8:1:2::9"), counted("2001:db8:1:2:ffff::1"));
        assert_ne!(counted("2001:db8:1:2::9"), counted("2001:db8:1:3::9"));
        assert_eq!(counted("::ffff:192.0.2.7"), counted("192.0.2.7"));
        assert_ne!(counted("192.0.2.7"), counted("192.0.2.8"));
        assert_eq!(counted("nowhere"), "unknown");
    }
}

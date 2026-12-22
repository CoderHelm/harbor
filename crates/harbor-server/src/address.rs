//! Where a request comes from. One type and one way to read it, for every limit there is.

use std::convert::Infallible;
use std::net::SocketAddr;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;

/// The caller's address, as the code in front of the routes saw it. Only that code may put one on a request.
#[derive(Clone, Debug)]
pub struct Address(pub String);

impl Address {
    pub fn of(parts: &Parts) -> Self {
        let known = parts.extensions.get::<Address>().cloned();
        let direct = || parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|a| Address(a.0.ip().to_string()));
        known.or_else(direct).unwrap_or_else(|| Address("unknown".into()))
    }

    /// On AWS. The edge writes the caller's address after anything the caller wrote, and the gateway
    /// writes the edge's after that, so it is the last but one and cannot be made up.
    pub fn behind_the_edge(headers: &HeaderMap) -> Self {
        let all: Vec<&str> = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).map(str::trim).collect();
        Address(all.iter().rev().nth(1).map_or_else(|| "unknown".into(), |a| a.to_string()))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Address {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self::of(parts))
    }
}

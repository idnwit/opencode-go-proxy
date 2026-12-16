//! The inter-service credential type, re-exported from the shared wire
//! contract crate: both sides of the internal API need the same type —
//! the account service to verify the bearer, the proxy client to present it.

pub(crate) use ocp_internal_api::ServiceToken;

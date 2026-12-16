//! Shared fixtures for the adapter test modules.

use ocp_upstream_contract::{UpstreamCredential, UpstreamHeader, UpstreamRequest};

use crate::mock::MockServer;
use crate::{OpenCodeGoClient, OpenCodeGoConfig};

pub(crate) fn client_for(server: &MockServer) -> OpenCodeGoClient {
    let config = OpenCodeGoConfig::new(server.base_url(), "ocp-test/1.0".to_string())
        .expect("loopback config is valid");
    OpenCodeGoClient::new(config).expect("client construction succeeds on test platforms")
}

pub(crate) fn credential() -> UpstreamCredential {
    UpstreamCredential::new("oc_sk_test_fake".to_string())
}

pub(crate) fn request(path: &str) -> UpstreamRequest {
    UpstreamRequest::new(
        path.to_string(),
        vec![UpstreamHeader::new(
            "x-custom".to_string(),
            "yes".to_string(),
        )],
        br#"{"input":"hello"}"#.to_vec(),
        "sess-1".to_string(),
        "agent/2.0".to_string(),
    )
    .expect("test request is valid")
}

pub(crate) fn streamed_usage_response() -> String {
    "data: {\"choices\":[]}\n\n".to_string()
}

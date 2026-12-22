//! Everything the applications share: start-up, host services and the self-check.
pub mod app;
#[cfg(windows)]
pub mod bootstrap;
#[cfg(target_os = "linux")]
pub mod container_fs;
pub mod logging;
pub mod self_check;
pub mod shell_state;
#[cfg(target_os = "linux")]
pub mod video_tools;
#[cfg(any(target_os = "linux", windows))]
pub mod worker_broker;

/// Match the serialized authority of a WebView2 request to the broker's loopback origin.
/// WebView2 supplies absolute, canonical request URIs. Reject ambiguous authorities.
pub fn allows_webview_request(uri: &str, port: u16) -> bool {
    let Some(rest) = uri.strip_prefix("http://") else {
        return false;
    };
    if port == 0 || uri.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\') {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority == format!("127.0.0.1:{port}")
}

/// Source-kind mask for AddWebResourceRequestedFilterWithRequestSourceKinds("*", ALL, mask).
pub const COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL: u32 = u32::MAX;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn webview_authority_includes_scheme_host_and_port() {
        for suffix in ["", "/assets/app.js", "?x=1", "#section"] {
            assert!(allows_webview_request(
                &format!("http://127.0.0.1:8123{suffix}"),
                8123
            ));
        }
        for uri in [
            "https://127.0.0.1:8123",
            "http://localhost:8123",
            "http://127.0.0.1:8124",
            "http://127.0.0.1:8123.evil",
            "http://127.0.0.1:8123@other",
            "http://other@127.0.0.1:8123",
            "http://127.0.0.1:8123\\@other",
            "file:///tmp/a",
            "data:text/html,test",
            "//127.0.0.1:8123",
        ] {
            assert!(!allows_webview_request(uri, 8123), "{uri}");
        }
    }
}

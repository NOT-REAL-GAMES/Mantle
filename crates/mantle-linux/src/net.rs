//! Pure-Rust HTTPS fetching (ureq + rustls with the ring provider and the
//! Mozilla root store). Redirects are followed manually so every hop is
//! checked against the same policy as the Apple hosts' URLSession delegate.
use crate::policy::{self, Allow};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// A fetched resource, after redirects.
#[derive(Clone, Debug)]
pub struct Fetched {
    pub bytes: Vec<u8>,
    pub url: Url,
    pub content_type: Option<String>,
}

/// One request issued by a page. Jobs are plain data so hosts may run them
/// on a worker thread and hand the result back to the page's owner thread.
#[derive(Clone, Debug)]
pub struct FetchJob {
    /// Navigation generation; stale results are ignored by the page.
    pub token: u64,
    pub url: Url,
    pub limit: usize,
    pub allow: Allow,
    pub require_javascript_mime: bool,
}

/// Shared HTTPS client.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
}
impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}
impl Client {
    pub fn new() -> Self {
        // ring keeps the build pure Rust plus small C/asm (no cmake). rustls marks
        // it deprecated only because it lacks post-quantum key exchange.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .root_certs(ureq::tls::RootCerts::WebPki)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(concat!("Mantle/", env!("CARGO_PKG_VERSION"), " (Linux)"))
            .build()
            .new_agent();
        Self { agent }
    }

    /// Run a job: bundled fixtures are read from disk, everything else must
    /// be HTTPS. Policy is checked before the request and on every redirect.
    pub fn execute(&self, job: &FetchJob, fixtures: &Path) -> Result<Fetched, String> {
        if !job.allow.permits(&job.url) {
            return Err("Resource origin rejected".into());
        }
        if job.url.scheme() == "mantle" {
            let bytes = policy::read_fixture(fixtures, &job.url, job.limit)?;
            return Ok(Fetched {
                bytes,
                url: job.url.clone(),
                content_type: None,
            });
        }
        let mut url = job.url.clone();
        let mut redirects = 0;
        loop {
            if url.scheme() != "https" {
                return Err("Only HTTPS resources can be fetched".into());
            }
            let mut response = self
                .agent
                .get(url.as_str())
                .call()
                .map_err(|e| format!("Request failed: {e}"))?;
            let status = response.status().as_u16();
            if (300..400).contains(&status)
                && let Some(location) = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
            {
                url = policy::redirect_target(&url, location, redirects, &job.allow)?;
                redirects += 1;
                continue;
            }
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let declared = response
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok());
            if !(200..300).contains(&status) || declared.is_some_and(|n| n > job.limit as u64) {
                return Err(format!(
                    "Resource response rejected (status {status}, origin, or byte limit)"
                ));
            }
            if job.require_javascript_mime && !policy::is_javascript_mime(content_type.as_deref()) {
                return Err("Module response is not a JavaScript MIME type".into());
            }
            let mut bytes = Vec::new();
            response
                .body_mut()
                .as_reader()
                .take(job.limit as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("Response body failed: {e}"))?;
            if bytes.len() > job.limit {
                return Err("Resource exceeds its byte limit".into());
            }
            return Ok(Fetched {
                bytes,
                url,
                content_type,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/browser")
    }

    #[test]
    fn fixture_jobs_read_from_disk_with_limits() {
        let client = Client::new();
        let job = FetchJob {
            token: 1,
            url: Url::parse("mantle://fixture/counter/app.rts").unwrap(),
            limit: policy::MAX_CODE_BYTES,
            allow: Allow::Navigation,
            require_javascript_mime: false,
        };
        let fetched = client.execute(&job, &fixtures()).unwrap();
        assert!(
            String::from_utf8(fetched.bytes)
                .unwrap()
                .contains("ui.nextEvent")
        );
        let small = FetchJob { limit: 4, ..job };
        assert!(client.execute(&small, &fixtures()).is_err());
    }

    #[test]
    fn disallowed_urls_never_reach_the_network() {
        let client = Client::new();
        for (address, allow) in [
            ("http://127.0.0.1:9/", Allow::Navigation),
            ("file:///etc/passwd", Allow::Navigation),
            (
                "https://127.0.0.1:9/x.css",
                Allow::Subresource {
                    document: Url::parse("https://example.com/").unwrap(),
                    kind: "stylesheet".into(),
                },
            ),
        ] {
            let job = FetchJob {
                token: 1,
                url: Url::parse(address).unwrap(),
                limit: 16,
                allow,
                require_javascript_mime: false,
            };
            assert_eq!(
                client.execute(&job, &fixtures()).unwrap_err(),
                "Resource origin rejected"
            );
        }
    }
}

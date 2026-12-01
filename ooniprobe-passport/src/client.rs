use crate::errors::OoniError;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use ooniprobe_services::client::{Client, ClientOptions, Response};
use serde::{Deserialize, Serialize};

#[cfg(not(target_os = "ios"))]
use wreq::header::{HeaderMap, HeaderName, HeaderValue};

#[cfg(target_os = "ios")]
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

// Must match the UDL dictionary definitions.

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status_code: i32,
    pub version: String,
    pub headers_list_text: Vec<Vec<String>>,
    pub headers_list_b64_bytes: Vec<Vec<String>>,
    pub body_text: Option<String>,
    pub body_b64_bytes: Option<String>,
}

impl From<Response> for HttpResponse {
    fn from(resp: Response) -> Self {
        Self {
            status_code: resp.status_code as i32,
            version: resp.version,
            headers_list_text: resp
                .headers_list_text
                .into_iter()
                .map(|(k, v)| vec![k, v])
                .collect(),
            headers_list_b64_bytes: resp
                .headers_list_b64_bytes
                .into_iter()
                .map(|(k, v)| vec![k, v])
                .collect(),
            body_text: resp.body_text,
            body_b64_bytes: resp.body_b64_bytes,
        }
    }
}

const DEFAULT_TIMEOUT_SECS: f32 = 30.0;
const DEFAULT_USER_AGENT: &str = "ooniprobe";

// The connection pool lives inside the client, so clients are cached and reused.
// Keyed by the options baked in at build time;
type ClientKey = (Option<String>, String, u32);

fn client_cache() -> &'static Mutex<HashMap<ClientKey, Arc<Client>>> {
    static CACHE: OnceLock<Mutex<HashMap<ClientKey, Arc<Client>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn build_client(
    proxy: Option<&str>,
    timeout: Option<f32>,
    user_agent: Option<&str>,
) -> Result<Arc<Client>, OoniError> {
    let timeout = timeout.unwrap_or(DEFAULT_TIMEOUT_SECS);
    let user_agent = user_agent.unwrap_or(DEFAULT_USER_AGENT);
    let key = (
        proxy.map(String::from),
        user_agent.to_string(),
        timeout.to_bits(),
    );

    let mut cache = client_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(client) = cache.get(&key) {
        return Ok(Arc::clone(client));
    }

    let mut options = ClientOptions::new();
    options.set_proxy_url(proxy);
    options.set_timeout(Some(timeout));
    options.set_user_agent(Some(user_agent));

    let client = Arc::new(
        Client::builder()
            .set_options(options)
            .build()
            .map_err(OoniError::from)?,
    );
    cache.insert(key, Arc::clone(&client));

    Ok(client)
}

pub(crate) fn build_header_map(headers: Vec<KeyValue>) -> Result<HeaderMap, OoniError> {
    let mut header_map = HeaderMap::new();
    for kv in headers {
        let name = HeaderName::from_bytes(kv.key.as_bytes())
            .map_err(|e| OoniError::HttpClientError(format!("{:?}", e)))?;

        let value = HeaderValue::from_str(&kv.value)
            .map_err(|e| OoniError::HttpClientError(format!("{:?}", e)))?;

        header_map.insert(name, value);
    }
    Ok(header_map)
}

pub fn client_get(
    url: String,
    headers: Vec<KeyValue>,
    query: Vec<KeyValue>,
    proxy: Option<String>,
    timeout: Option<f32>,
    user_agent: Option<String>,
) -> Result<HttpResponse, OoniError> {
    let client = build_client(proxy.as_deref(), timeout, user_agent.as_deref())?;

    let header_map = build_header_map(headers)?;

    let query: Vec<(String, String)> = query.into_iter().map(|kv| (kv.key, kv.value)).collect();

    let request = client
        .request("GET", &url)
        .map(|b| b.headers(header_map).query(&query))
        .and_then(|b| b.build().map_err(Into::into))?;

    let response = client.execute(request).map(Into::into)?;

    Ok(response)
}

pub fn client_post(
    url: String,
    headers: Vec<KeyValue>,
    payload: String,
    proxy: Option<String>,
    timeout: Option<f32>,
    user_agent: Option<String>,
) -> Result<HttpResponse, OoniError> {
    let client = build_client(proxy.as_deref(), timeout, user_agent.as_deref())?;

    let header_map = build_header_map(headers)?;

    let request = client
        .request("POST", &url)
        .map(|b| b.headers(header_map).body(payload))
        .and_then(|b| b.build().map_err(Into::into))?;

    let response = client.execute(request).map(Into::into)?;

    Ok(response)
}

pub fn client_put(
    url: String,
    headers: Vec<KeyValue>,
    payload: String,
    proxy: Option<String>,
    timeout: Option<f32>,
    user_agent: Option<String>,
) -> Result<HttpResponse, OoniError> {
    let client = build_client(proxy.as_deref(), timeout, user_agent.as_deref())?;

    let header_map = build_header_map(headers)?;

    let request = client
        .request("PUT", &url)
        .map(|b| b.headers(header_map).body(payload))
        .and_then(|b| b.build().map_err(Into::into))?;

    let response = client.execute(request).map(Into::into)?;

    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE_URL: &str = "https://api.dev.ooni.io";

    #[test]
    fn get_manifest_returns_manifest_version_and_public_params() {
        let url = format!("{BASE_URL}/api/v1/manifest");
        let resp =
            client_get(url, vec![], vec![], None, None, None).expect("GET manifest should succeed");

        assert_eq!(resp.status_code, 200, "incorrect status_code: {:?}", resp);

        let body_text = resp.body_text.as_ref().expect("body_text missing");

        let parsed: serde_json::Value =
            serde_json::from_str(body_text).expect("response body should be valid JSON");

        assert!(
            parsed.get("meta").and_then(|m| m.get("version")).is_some(),
            "meta.version missing: {:?}",
            resp
        );
        assert!(
            parsed.get("manifest").is_some(),
            "manifest missing: {:?}",
            resp
        )
    }

    #[test]
    fn post_check_in_returns_urls() {
        let payload = serde_json::json!({
            "charging": true,
            "on_wifi": true,
            "platform": "android",
            "probe_asn": "AS3320",
            "probe_cc": "DE",
            "run_type": "manual",
            "software_name": "ooniprobe",
            "software_version": "1.0.0",
            "web_connectivity": {
                "category_codes": ["NEWS"]
            }
        })
        .to_string();

        let url = format!("{BASE_URL}/api/v1/check-in");
        let resp = client_post(
            url,
            vec![KeyValue {
                key: "Content-Type".to_string(),
                value: "application/json".to_string(),
            }],
            payload,
            None,
            None,
            None,
        )
        .expect("POST check-in should succeed");

        assert_eq!(resp.status_code, 200, "incorrect status_code: {:?}", resp);

        let body_text = resp.body_text.as_ref().expect("body_text missing");

        let parsed: serde_json::Value =
            serde_json::from_str(body_text).expect("response body should be valid JSON");

        assert!(
            parsed.get("tests").is_some(),
            "tests field missing: {}",
            body_text
        );
        assert!(
            parsed["tests"]["web_connectivity"].is_object(),
            "web_connectivity missing: {}",
            body_text
        );
        assert!(
            parsed["tests"]["web_connectivity"]["urls"].is_array(),
            "urls missing: {}",
            body_text
        );
    }

    #[test]
    fn post_report_returns_report_id() {
        let payload = serde_json::json!({
            "data_format_version": "0.2.0",
            "format": "json",
            "probe_asn": "AS117",
            "probe_cc": "IT",
            "software_name": "ooniprobe-engine",
            "software_version": "0.1.0",
            "test_name": "dummy",
            "test_start_time": "2019-10-28 12:51:06",
            "test_version": "0.1.0"
        })
        .to_string();

        let url = format!("{BASE_URL}/report");
        let resp = client_post(
            url,
            vec![KeyValue {
                key: "Content-Type".to_string(),
                value: "application/json".to_string(),
            }],
            payload,
            None,
            None,
            None,
        )
        .expect("POST check-in should succeed");

        assert_eq!(resp.status_code, 200, "incorrect status_code: {:?}", resp);

        let body_text = resp.body_text.as_ref().expect("body_text missing");

        let parsed: serde_json::Value =
            serde_json::from_str(body_text).expect("response body should be valid JSON");

        assert!(
            parsed.get("report_id").is_some(),
            "report_id field missing: {}",
            body_text
        );
        assert!(
            parsed.get("backend_version").is_some(),
            "backend_version missing: {}",
            body_text
        );
    }

    #[test]
    fn cache_same_key_returns_cached_client() {
        let a = build_client(None, None, Some("cache-same/1")).unwrap();
        let b = build_client(None, None, Some("cache-same/1")).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "same key must return the cached client");
    }

    #[test]
    fn cache_distinct_user_agent_distinct_client() {
        let a = build_client(None, None, Some("cache-ua-a/1")).unwrap();
        let b = build_client(None, None, Some("cache-ua-b/1")).unwrap();
        assert!(!Arc::ptr_eq(&a, &b), "different user agents must not share a client");
    }

    #[test]
    fn cache_distinct_timeout_distinct_client() {
        let a = build_client(None, Some(5.0), Some("cache-timeout/1")).unwrap();
        let b = build_client(None, Some(9.0), Some("cache-timeout/1")).unwrap();
        assert!(!Arc::ptr_eq(&a, &b), "different timeouts must not share a client");
    }

    #[test]
    fn cache_distinct_proxy_distinct_client() {
        let a = build_client(Some("http://127.0.0.1:8080"), None, Some("cache-proxy/1")).unwrap();
        let b = build_client(Some("http://127.0.0.1:9090"), None, Some("cache-proxy/1")).unwrap();
        assert!(!Arc::ptr_eq(&a, &b), "different proxies must not share a client");
    }

    #[test]
    fn cache_none_timeout_normalizes_to_default() {
        let a = build_client(None, None, Some("cache-norm-timeout/1")).unwrap();
        let b = build_client(None, Some(DEFAULT_TIMEOUT_SECS), Some("cache-norm-timeout/1")).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "None timeout must map to the same key as the default");
    }

    #[test]
    fn cache_none_user_agent_normalizes_to_default() {
        let a = build_client(None, None, None).unwrap();
        let b = build_client(None, None, Some(DEFAULT_USER_AGENT)).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "None user agent must map to the same key as the default");
    }

    fn kv(key: &str, value: &str) -> KeyValue {
        KeyValue {
            key: key.to_string(),
            value: value.to_string(),
        }
    }

    #[test]
    fn build_header_map_inserts_headers() {
        let map = build_header_map(vec![kv("X-A", "1"), kv("X-B", "2")]).unwrap();
        assert_eq!(map.get("x-a").unwrap(), "1");
        assert_eq!(map.get("x-b").unwrap(), "2");
    }

    #[test]
    fn build_header_map_last_duplicate_wins() {
        let map = build_header_map(vec![kv("X-Dup", "first"), kv("X-Dup", "second")]).unwrap();
        assert_eq!(map.get("x-dup").unwrap(), "second");
    }

    #[test]
    fn build_header_map_empty_is_empty() {
        let map = build_header_map(vec![]).unwrap();
        assert!(map.is_empty());
    }

    #[test]
    fn build_header_map_rejects_invalid_name() {
        let result = build_header_map(vec![kv("Bad Name", "v")]);
        assert!(result.is_err(), "invalid header name should error");
    }

    #[test]
    fn build_header_map_rejects_invalid_value() {
        let result = build_header_map(vec![kv("X-Bad", "line1\nline2")]);
        assert!(result.is_err(), "invalid header value should error");
    }

    #[test]
    fn http_response_from_response_keeps_text_fields() {
        let resp = HttpResponse::from(Response {
            status_code: 201,
            version: "HTTP/1.1".to_string(),
            headers_list_text: vec![
                ("content-type".to_string(), "text/plain".to_string()),
                ("x-a".to_string(), "1".to_string()),
            ],
            headers_list_b64_bytes: vec![],
            body_text: Some("hello".to_string()),
            body_b64_bytes: None,
        });

        assert_eq!(resp.status_code, 201);
        assert_eq!(resp.version, "HTTP/1.1");
        assert_eq!(
            resp.headers_list_text,
            vec![
                vec!["content-type".to_string(), "text/plain".to_string()],
                vec!["x-a".to_string(), "1".to_string()],
            ]
        );
        assert!(resp.headers_list_b64_bytes.is_empty());
        assert_eq!(resp.body_text.as_deref(), Some("hello"));
        assert!(resp.body_b64_bytes.is_none());
    }

    #[test]
    fn http_response_from_response_keeps_binary_fields() {
        let resp = HttpResponse::from(Response {
            status_code: 200,
            version: "HTTP/2.0".to_string(),
            headers_list_text: vec![],
            headers_list_b64_bytes: vec![("x-bin".to_string(), "/w==".to_string())],
            body_text: None,
            body_b64_bytes: Some("AP8=".to_string()),
        });

        assert!(resp.headers_list_text.is_empty());
        assert_eq!(
            resp.headers_list_b64_bytes,
            vec![vec!["x-bin".to_string(), "/w==".to_string()]]
        );
        assert!(resp.body_text.is_none());
        assert_eq!(resp.body_b64_bytes.as_deref(), Some("AP8="));
    }
}

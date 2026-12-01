use std::ffi::{c_char, CStr, CString};
use std::ptr;

use serde_json::json;

use crate::client::KeyValue;
use crate::userauth::{
    get_probe_id as get_probe_id_impl, protocol_version as protocol_version_impl,
    userauth_migrate_credential as userauth_migrate_credential_impl,
    userauth_register as userauth_register_impl, userauth_submit as userauth_submit_impl,
    CredentialConfig,
};

// A null `headers_json` means no headers; otherwise it must be a JSON array of
// `{"key": "...", "value": "..."}` objects.
unsafe fn parse_headers(headers_json: *const c_char) -> Result<Option<Vec<KeyValue>>, String> {
    match c_string_to_owned(headers_json) {
        Some(raw) => serde_json::from_str::<Vec<KeyValue>>(&raw)
            .map(Some)
            .map_err(|e| format!("invalid headers: {e}")),
        None => Ok(None),
    }
}

/// Flat C-ABI result carrying either a JSON payload or an error string.
///
/// Exactly one of `json` / `error` is non-null on return. Both pointers are
/// owned by the callee and must be freed via [`client_response_free`].
#[repr(C)]
pub struct ClientResponse {
    pub json: *mut c_char,
    pub error: *mut c_char,
}

impl ClientResponse {
    fn ok(payload: String) -> Self {
        ClientResponse {
            json: into_c_string(payload),
            error: ptr::null_mut(),
        }
    }

    fn err(message: String) -> Self {
        ClientResponse {
            json: ptr::null_mut(),
            error: into_c_string(message),
        }
    }
}

fn into_c_string(s: String) -> *mut c_char {
    let value = CString::new(s).unwrap_or_else(|e| {
        let mut bytes = e.into_vec();
        bytes.retain(|&b| b != 0);
        CString::new(bytes).expect("NUL bytes were removed")
    });
    value.into_raw()
}

unsafe fn c_string_to_owned(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().map(|s| s.to_owned())
}

fn timeout_from_secs(timeout: f32) -> Option<f32> {
    (timeout > 0.0).then_some(timeout)
}

/// Register and obtain an initial credential.
#[no_mangle]
pub unsafe extern "C" fn userauth_register(
    url: *const c_char,
    public_params: *const c_char,
    manifest_version: *const c_char,
    headers_json: *const c_char,
    proxy: *const c_char,
    timeout: f32,
    user_agent: *const c_char,
) -> ClientResponse {
    let (Some(url), Some(public_params), Some(manifest_version)) = (
        c_string_to_owned(url),
        c_string_to_owned(public_params),
        c_string_to_owned(manifest_version),
    ) else {
        return ClientResponse::err("null or invalid input".to_string());
    };

    let headers = match parse_headers(headers_json) {
        Ok(headers) => headers,
        Err(e) => return ClientResponse::err(e),
    };
    let proxy = c_string_to_owned(proxy);
    let user_agent = c_string_to_owned(user_agent);

    match userauth_register_impl(
        url,
        public_params,
        manifest_version,
        headers,
        proxy,
        timeout_from_secs(timeout),
        user_agent,
    ) {
        Ok(result) => {
            let payload = json!({
                "credential": result.credential,
                "status_code": result.response.status_code,
                "body": result.response.body_text,
            });
            ClientResponse::ok(payload.to_string())
        }
        Err(e) => ClientResponse::err(e.to_string()),
    }
}

/// Submit a measurement, optionally authenticated with a credential.
#[no_mangle]
pub unsafe extern "C" fn userauth_submit(
    url: *const c_char,
    content: *const c_char,
    probe_cc: *const c_char,
    probe_asn: *const c_char,
    headers_json: *const c_char,
    proxy: *const c_char,
    timeout: f32,
    user_agent: *const c_char,
    credential_config_json: *const c_char,
) -> ClientResponse {
    let (Some(url), Some(content), Some(probe_cc), Some(probe_asn)) = (
        c_string_to_owned(url),
        c_string_to_owned(content),
        c_string_to_owned(probe_cc),
        c_string_to_owned(probe_asn),
    ) else {
        return ClientResponse::err("null or invalid input".to_string());
    };

    let headers = match parse_headers(headers_json) {
        Ok(headers) => headers,
        Err(e) => return ClientResponse::err(e),
    };
    let proxy = c_string_to_owned(proxy);
    let user_agent = c_string_to_owned(user_agent);

    let credential_config = match c_string_to_owned(credential_config_json) {
        Some(raw) => match serde_json::from_str::<CredentialConfig>(&raw) {
            Ok(config) => Some(config),
            Err(e) => {
                return ClientResponse::err(format!("invalid credential config: {e}"));
            }
        },
        None => None,
    };

    match userauth_submit_impl(
        url,
        content,
        probe_cc,
        probe_asn,
        headers,
        proxy,
        timeout_from_secs(timeout),
        user_agent,
        credential_config,
    ) {
        Ok(result) => {
            let payload = json!({
                "credential": result.credential,
                "status_code": result.response.status_code,
                "body": result.response.body_text,
            });
            ClientResponse::ok(payload.to_string())
        }
        Err(e) => ClientResponse::err(e.to_string()),
    }
}

/// Derive the hex-encoded probe id from a credential.
#[no_mangle]
pub unsafe extern "C" fn get_probe_id(
    credential_b64: *const c_char,
    probe_asn: *const c_char,
    probe_cc: *const c_char,
) -> ClientResponse {
    let (Some(credential_b64), Some(probe_asn), Some(probe_cc)) = (
        c_string_to_owned(credential_b64),
        c_string_to_owned(probe_asn),
        c_string_to_owned(probe_cc),
    ) else {
        return ClientResponse::err("null or invalid input".to_string());
    };

    match get_probe_id_impl(credential_b64, probe_asn, probe_cc) {
        Ok(result) => {
            let payload = json!({ "probe_id": result.probe_id });
            ClientResponse::ok(payload.to_string())
        }
        Err(e) => ClientResponse::err(e.to_string()),
    }
}

/// Convert a stored credential to the current format.
#[no_mangle]
pub unsafe extern "C" fn userauth_migrate_credential(
    credential: *const c_char,
    public_params: *const c_char,
) -> ClientResponse {
    let (Some(credential), Some(public_params)) = (
        c_string_to_owned(credential),
        c_string_to_owned(public_params),
    ) else {
        return ClientResponse::err("null or invalid input".to_string());
    };

    match userauth_migrate_credential_impl(credential, public_params) {
        Ok(credential) => {
            let payload = json!({ "credential": credential });
            ClientResponse::ok(payload.to_string())
        }
        Err(e) => ClientResponse::err(e.to_string()),
    }
}

/// The ooniauth protocol version this client was built against.
#[no_mangle]
pub unsafe extern "C" fn protocol_version() -> ClientResponse {
    let payload = json!({ "protocol_version": protocol_version_impl() });
    ClientResponse::ok(payload.to_string())
}

/// Free the memory owned by a [`ClientResponse`].
#[no_mangle]
pub unsafe extern "C" fn client_response_free(response: ClientResponse) {
    if !response.json.is_null() {
        drop(CString::from_raw(response.json));
    }
    if !response.error.is_null() {
        drop(CString::from_raw(response.error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    unsafe fn read_field(ptr: *const c_char) -> Option<String> {
        if ptr.is_null() {
            None
        } else {
            Some(CStr::from_ptr(ptr).to_str().unwrap().to_owned())
        }
    }

    fn start_mock_proxy() -> (String, Arc<AtomicUsize>) {
        start_mock_server(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
    }

    fn start_mock_server(response: &'static [u8]) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().expect("local addr");
        let hits = Arc::new(AtomicUsize::new(0));

        let hits_thread = Arc::clone(&hits);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let mut data = Vec::new();
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            data.extend_from_slice(&buf[..n]);
                            if data.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                hits_thread.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(response);
                let _ = stream.flush();
            }
        });

        (format!("http://{addr}"), hits)
    }

    #[test]
    fn parse_headers_null_is_none() {
        let result = unsafe { parse_headers(ptr::null()) };
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn parse_headers_valid_json_parses() {
        let json =
            CString::new(r#"[{"key":"X-A","value":"1"},{"key":"X-B","value":"2"}]"#).unwrap();
        let headers = unsafe { parse_headers(json.as_ptr()) }
            .expect("valid headers should parse")
            .expect("non-null input should be Some");

        assert_eq!(headers.len(), 2);
        assert_eq!(headers[0].key, "X-A");
        assert_eq!(headers[0].value, "1");
        assert_eq!(headers[1].key, "X-B");
        assert_eq!(headers[1].value, "2");
    }

    #[test]
    fn parse_headers_empty_array_is_some_empty() {
        let json = CString::new("[]").unwrap();
        let headers = unsafe { parse_headers(json.as_ptr()) }.unwrap().unwrap();
        assert!(headers.is_empty());
    }

    #[test]
    fn parse_headers_invalid_json_errors() {
        let json = CString::new("{ not an array").unwrap();
        let err = unsafe { parse_headers(json.as_ptr()) }.unwrap_err();
        assert!(err.contains("invalid headers"), "got: {err}");
    }

    const PUBLIC_PARAMS: &str = "AdqzxWc0xFMFlXygX+KfKxRGy6EEOgukeGokXmfsBA0QAUiqSrbV636keUJkvV8SfGpuD3P1sqor6w6jlTZxUIN6AwAAAAAAAADK2ygnqfhicm2pXO8Tu73Pu4AhHrJExfG1rW8uLk1UfQzxKzdpwnhmUx7qsdD9yXoy3J1B4Bh4OXMan2VfTPJVvs7JmVFr3V6iSqgoV1+RJfgQZXq5WB9439tng+4bUWs=";
    const MANIFEST_VERSION: &str = "TjxIhQyJHRZsqmidU_coSEl2dZUiBGvL";

    #[test]
    fn userauth_register_routes_through_proxy() {
        let (proxy_url, hits) = start_mock_proxy();

        let url = CString::new("http://example.invalid/api/v1/sign_credential").unwrap();
        let public_params = CString::new(PUBLIC_PARAMS).unwrap();
        let manifest_version = CString::new(MANIFEST_VERSION).unwrap();
        let proxy = CString::new(proxy_url).unwrap();

        let response = unsafe {
            userauth_register(
                url.as_ptr(),
                public_params.as_ptr(),
                manifest_version.as_ptr(),
                ptr::null(),
                proxy.as_ptr(),
                0.0,
                ptr::null(),
            )
        };
        // We only assert routing; the mock's canned body isn't a valid registration
        // reply, so `response` may carry an error — either way it must be freed.
        unsafe { client_response_free(response) };

        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "request should route through the proxy"
        );
    }

    #[test]
    fn userauth_register_accepts_null_proxy() {
        let (_proxy_url, hits) = start_mock_proxy();

        let url = CString::new("http://example.invalid/api/v1/sign_credential").unwrap();
        let public_params = CString::new(PUBLIC_PARAMS).unwrap();
        let manifest_version = CString::new(MANIFEST_VERSION).unwrap();

        let response = unsafe {
            userauth_register(
                url.as_ptr(),
                public_params.as_ptr(),
                manifest_version.as_ptr(),
                ptr::null(),
                ptr::null(),
                0.0,
                ptr::null(),
            )
        };
        unsafe { client_response_free(response) };

        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "null proxy must not route through the mock"
        );
    }

    #[test]
    fn register_with_null_required_input_returns_error() {
        let public_params = CString::new(PUBLIC_PARAMS).unwrap();
        let manifest_version = CString::new(MANIFEST_VERSION).unwrap();

        // A null `url` (required) must yield an error response, never a panic.
        let response = unsafe {
            userauth_register(
                ptr::null(),
                public_params.as_ptr(),
                manifest_version.as_ptr(),
                ptr::null(),
                ptr::null(),
                0.0,
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert_eq!(error.as_deref(), Some("null or invalid input"));
    }

    #[test]
    fn register_with_invalid_public_params_returns_error() {
        let url = CString::new("http://example.invalid/api/v1/sign_credential").unwrap();
        let public_params = CString::new("not-valid-base64").unwrap();
        let manifest_version = CString::new(MANIFEST_VERSION).unwrap();

        let response = unsafe {
            userauth_register(
                url.as_ptr(),
                public_params.as_ptr(),
                manifest_version.as_ptr(),
                ptr::null(),
                ptr::null(),
                0.0,
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert!(
            error.is_some_and(|e| e.contains("decode")),
            "expected a decode error"
        );
    }

    #[test]
    fn register_with_invalid_headers_returns_error() {
        let url = CString::new("http://example.invalid/api/v1/sign_credential").unwrap();
        let public_params = CString::new(PUBLIC_PARAMS).unwrap();
        let manifest_version = CString::new(MANIFEST_VERSION).unwrap();
        let bad_headers = CString::new("{ not an array").unwrap();

        let response = unsafe {
            userauth_register(
                url.as_ptr(),
                public_params.as_ptr(),
                manifest_version.as_ptr(),
                bad_headers.as_ptr(),
                ptr::null(),
                0.0,
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert!(
            error.is_some_and(|e| e.contains("invalid headers")),
            "expected an invalid-headers error"
        );
    }

    #[test]
    fn submit_without_credential_routes_through_proxy() {
        let (proxy_url, hits) = start_mock_proxy();

        let url = CString::new("http://example.invalid/api/v1/submit_measurement").unwrap();
        let content = CString::new("{}").unwrap();
        let probe_cc = CString::new("IT").unwrap();
        let probe_asn = CString::new("AS117").unwrap();
        let proxy = CString::new(proxy_url).unwrap();

        let response = unsafe {
            userauth_submit(
                url.as_ptr(),
                content.as_ptr(),
                probe_cc.as_ptr(),
                probe_asn.as_ptr(),
                ptr::null(),
                proxy.as_ptr(),
                0.0,
                ptr::null(),
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "request should route through the proxy"
        );
        assert!(error.is_none(), "unexpected error: {error:?}");
        assert!(json.is_some(), "expected a JSON payload");
    }

    #[test]
    fn submit_with_invalid_credential_config_returns_error() {
        let url = CString::new("http://example.invalid/api/v1/submit_measurement").unwrap();
        let content = CString::new("{}").unwrap();
        let probe_cc = CString::new("IT").unwrap();
        let probe_asn = CString::new("AS117").unwrap();
        let bad_config = CString::new("{ not valid json").unwrap();

        let response = unsafe {
            userauth_submit(
                url.as_ptr(),
                content.as_ptr(),
                probe_cc.as_ptr(),
                probe_asn.as_ptr(),
                ptr::null(),
                ptr::null(),
                0.0,
                ptr::null(),
                bad_config.as_ptr(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert!(
            error.is_some_and(|e| e.contains("invalid credential config")),
            "expected an invalid-credential-config error"
        );
    }

    #[test]
    fn get_probe_id_with_null_input_returns_error() {
        let probe_asn = CString::new("AS117").unwrap();
        let probe_cc = CString::new("IT").unwrap();

        let response = unsafe { get_probe_id(ptr::null(), probe_asn.as_ptr(), probe_cc.as_ptr()) };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert_eq!(error.as_deref(), Some("null or invalid input"));
    }

    #[test]
    fn get_probe_id_with_invalid_credential_returns_error() {
        let credential = CString::new("not-valid-base64-!!!").unwrap();
        let probe_asn = CString::new("AS117").unwrap();
        let probe_cc = CString::new("IT").unwrap();

        let response =
            unsafe { get_probe_id(credential.as_ptr(), probe_asn.as_ptr(), probe_cc.as_ptr()) };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert!(
            error.is_some(),
            "expected an error for an invalid credential"
        );
    }

    #[test]
    fn timeout_from_secs_only_keeps_positive_values() {
        assert_eq!(timeout_from_secs(2.5), Some(2.5));
        assert_eq!(timeout_from_secs(0.0), None);
        assert_eq!(timeout_from_secs(-1.0), None);
    }

    #[test]
    fn c_string_to_owned_rejects_non_utf8() {
        let non_utf8 = CString::new(vec![b'f', 0xff]).unwrap();
        assert_eq!(unsafe { c_string_to_owned(non_utf8.as_ptr()) }, None);
    }

    #[test]
    fn into_c_string_round_trips() {
        let ptr = into_c_string("hello".to_string());
        assert_eq!(unsafe { read_field(ptr) }.as_deref(), Some("hello"));
        drop(unsafe { CString::from_raw(ptr) });
    }

    #[test]
    fn into_c_string_drops_nul_bytes() {
        let ptr = into_c_string("bad\0input".to_string());
        assert!(!ptr.is_null());
        assert_eq!(unsafe { read_field(ptr) }.as_deref(), Some("badinput"));
        drop(unsafe { CString::from_raw(ptr) });
    }

    #[test]
    fn client_response_err_with_nul_still_sets_error() {
        let response = ClientResponse::err("bad\0input".to_string());
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none());
        assert_eq!(error.as_deref(), Some("badinput"));
    }

    #[test]
    fn client_response_ok_sets_only_json() {
        let response = ClientResponse::ok("{}".to_string());
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(error.is_none());
        assert_eq!(json.as_deref(), Some("{}"));
    }

    #[test]
    fn register_with_server_error_returns_status_without_credential() {
        let (server_url, hits) = start_mock_server(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 6\r\nConnection: close\r\n\r\ndenied",
        );

        let url = CString::new(format!("{server_url}/api/v1/sign_credential")).unwrap();
        let public_params = CString::new(PUBLIC_PARAMS).unwrap();
        let manifest_version = CString::new(MANIFEST_VERSION).unwrap();

        let response = unsafe {
            userauth_register(
                url.as_ptr(),
                public_params.as_ptr(),
                manifest_version.as_ptr(),
                ptr::null(),
                ptr::null(),
                0.0,
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert!(error.is_none(), "unexpected error: {error:?}");

        let parsed: serde_json::Value = serde_json::from_str(&json.expect("json payload")).unwrap();
        assert_eq!(parsed["status_code"], 403);
        assert_eq!(parsed["body"], "denied");
        assert!(parsed["credential"].is_null());
    }

    #[test]
    fn submit_with_null_required_input_returns_error() {
        let content = CString::new("{}").unwrap();
        let probe_cc = CString::new("IT").unwrap();
        let probe_asn = CString::new("AS117").unwrap();

        let response = unsafe {
            userauth_submit(
                ptr::null(),
                content.as_ptr(),
                probe_cc.as_ptr(),
                probe_asn.as_ptr(),
                ptr::null(),
                ptr::null(),
                0.0,
                ptr::null(),
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert_eq!(error.as_deref(), Some("null or invalid input"));
    }

    #[test]
    fn submit_with_invalid_headers_returns_error() {
        let url = CString::new("http://example.invalid/api/v1/submit_measurement").unwrap();
        let content = CString::new("{}").unwrap();
        let probe_cc = CString::new("IT").unwrap();
        let probe_asn = CString::new("AS117").unwrap();
        let bad_headers = CString::new("{ not an array").unwrap();

        let response = unsafe {
            userauth_submit(
                url.as_ptr(),
                content.as_ptr(),
                probe_cc.as_ptr(),
                probe_asn.as_ptr(),
                bad_headers.as_ptr(),
                ptr::null(),
                0.0,
                ptr::null(),
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert!(
            error.is_some_and(|e| e.contains("invalid headers")),
            "expected an invalid-headers error"
        );
    }

    #[test]
    fn submit_http_failure_returns_error() {
        let url = CString::new("http://127.0.0.1:1/api/v1/submit_measurement").unwrap();
        let content = CString::new("{}").unwrap();
        let probe_cc = CString::new("IT").unwrap();
        let probe_asn = CString::new("AS117").unwrap();

        let response = unsafe {
            userauth_submit(
                url.as_ptr(),
                content.as_ptr(),
                probe_cc.as_ptr(),
                probe_asn.as_ptr(),
                ptr::null(),
                ptr::null(),
                0.0,
                ptr::null(),
                ptr::null(),
            )
        };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert!(
            error.is_some_and(|e| e.starts_with("Connection error")),
            "expected a connection error"
        );
    }

    #[test]
    fn get_probe_id_with_non_utf8_input_returns_error() {
        let credential = CString::new(vec![b'f', 0xff]).unwrap();
        let probe_asn = CString::new("AS117").unwrap();
        let probe_cc = CString::new("IT").unwrap();

        let response =
            unsafe { get_probe_id(credential.as_ptr(), probe_asn.as_ptr(), probe_cc.as_ptr()) };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert_eq!(error.as_deref(), Some("null or invalid input"));
    }

    #[test]
    fn migrate_credential_with_null_input_returns_error() {
        let public_params = CString::new(PUBLIC_PARAMS).unwrap();

        let response = unsafe { userauth_migrate_credential(ptr::null(), public_params.as_ptr()) };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert_eq!(error.as_deref(), Some("null or invalid input"));
    }

    #[test]
    fn migrate_credential_with_invalid_credential_returns_error() {
        let credential = CString::new("not-valid-base64-!!!").unwrap();
        let public_params = CString::new(PUBLIC_PARAMS).unwrap();

        let response =
            unsafe { userauth_migrate_credential(credential.as_ptr(), public_params.as_ptr()) };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(json.is_none(), "json should be null on error");
        assert!(
            error.is_some(),
            "expected an error for an invalid credential"
        );
    }

    #[test]
    fn migrate_credential_returns_json_with_credential() {
        use crate::legacy_fixtures::{LEGACY_CREDENTIAL, LEGACY_SERVER};
        use base64::prelude::{Engine, BASE64_STANDARD};
        use ooniauth_core::ServerState;

        let saved: ServerState =
            bincode::deserialize(&BASE64_STANDARD.decode(LEGACY_SERVER).unwrap()).unwrap();
        let pp = postcard::to_allocvec(&saved.public_parameters()).unwrap();
        let credential = CString::new(LEGACY_CREDENTIAL).unwrap();
        let public_params = CString::new(BASE64_STANDARD.encode(pp)).unwrap();

        let response =
            unsafe { userauth_migrate_credential(credential.as_ptr(), public_params.as_ptr()) };
        let error = unsafe { read_field(response.error) };
        let json = unsafe { read_field(response.json) };
        unsafe { client_response_free(response) };

        assert!(error.is_none(), "unexpected error: {error:?}");
        let value: serde_json::Value = serde_json::from_str(&json.unwrap()).unwrap();
        assert!(value["credential"].as_str().is_some_and(|c| !c.is_empty()));
    }

    #[test]
    fn client_response_free_handles_null_fields() {
        let response = ClientResponse {
            json: ptr::null_mut(),
            error: ptr::null_mut(),
        };
        unsafe { client_response_free(response) };
    }

    #[test]
    fn protocol_version_returns_json_payload() {
        let response = unsafe { protocol_version() };
        let json = unsafe { read_field(response.json) };
        let error = unsafe { read_field(response.error) };
        unsafe { client_response_free(response) };

        assert!(error.is_none(), "unexpected error: {error:?}");
        let json = json.expect("json payload");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let version = parsed
            .get("protocol_version")
            .and_then(|v| v.as_str())
            .expect("protocol_version field");
        assert!(!version.is_empty(), "protocol version must not be empty");
    }
}

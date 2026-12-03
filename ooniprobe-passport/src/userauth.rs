use std::ops::Range;

use base64::prelude::BASE64_STANDARD;
use base64::Engine;
use bincode::Options;
use cmz::{cmz_group_init_with, CMZCredential};
use curve25519_dalek::ristretto::RistrettoPoint as G;
use ooniauth_core::{
    registration::UserAuthCredential,
    submit::{digest_point, submit_measurement_hash},
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::Sha512;

use crate::client::{build_client, build_header_map, KeyValue};
use crate::errors::OoniError;
use crate::HttpResponse;
use ooniauth_core::{PublicParameters, VERSION};

const PROTOCOL_VERSION_HEADER: &str = "X-Protocol-Version";

// Force `X-Protocol-Version` to the client's protocol version
fn with_protocol_version(headers: Vec<KeyValue>) -> Vec<KeyValue> {
    let mut headers: Vec<KeyValue> = headers
        .into_iter()
        .filter(|kv| !kv.key.eq_ignore_ascii_case(PROTOCOL_VERSION_HEADER))
        .collect();
    headers.push(KeyValue {
        key: PROTOCOL_VERSION_HEADER.to_string(),
        value: VERSION.to_string(),
    });
    headers
}

#[derive(Clone, Debug, Deserialize)]
pub struct ParamRange {
    pub min: u32,
    pub max: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CredentialConfig {
    pub credential: String,
    pub public_params: String,
    pub manifest_version: String,
    pub age_range: ParamRange,
    pub measurement_count_range: ParamRange,
}

#[derive(Debug)]
pub struct ProbeIDResult {
    pub probe_id: String,
}

#[derive(Debug)]
pub struct CredentialResult {
    pub credential: Option<String>,
    pub response: HttpResponse,
}

#[derive(Serialize, Deserialize)]
struct RegistrationPayload {
    manifest_version: String,
    credential_sign_request: String,
}

#[derive(Serialize, Deserialize)]
struct RegistrationResponse {
    credential_sign_response: String,
    emission_day: u32,
}

#[derive(Serialize, Deserialize)]
struct SubmitMeasurementPayload {
    format: String,
    content: String,
    nym: Option<String>,
    zkp_request: Option<String>,
    manifest_version: Option<String>,
    protocol_version: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct SubmitMeasurementResponse {
    measurement_uid: Option<String>,
    verification_status: String,
    submit_response: Option<String>,
    protocol_version: String,
    error: Option<String>,
}

fn b64_encode(b: &[u8]) -> String {
    BASE64_STANDARD.encode(b)
}

fn b64_decode(s: &str) -> Result<Vec<u8>, OoniError> {
    BASE64_STANDARD.decode(s).map_err(Into::into)
}

fn init_cmz() {
    cmz_group_init_with(|| G::hash_from_bytes::<Sha512>(b"CMZ Generator A"));
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    let (value, rest) = postcard::take_from_bytes::<T>(bytes).map_err(|e| e.to_string())?;
    if !rest.is_empty() {
        return Err(format!("{} unexpected trailing bytes", rest.len()));
    }
    Ok(value)
}

fn decode_legacy<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(bytes.len() as u64)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|e| e.to_string())
}

fn decode_public_params(public_params: &str) -> Result<PublicParameters, OoniError> {
    init_cmz();
    let raw = b64_decode(public_params)?;
    decode(&raw).or_else(|postcard_err| {
        decode_legacy(&raw).map_err(|bincode_err| {
            OoniError::BinaryDecodeError(format!(
                "not valid postcard ({postcard_err}) or legacy bincode ({bincode_err})"
            ))
        })
    })
}

fn decode_credential_bytes(bytes: &[u8]) -> Result<UserAuthCredential, OoniError> {
    decode(bytes).map_err(OoniError::BinaryDecodeError)
}

fn encode_credential(credential: &UserAuthCredential) -> Result<String, OoniError> {
    Ok(b64_encode(&postcard::to_allocvec(credential)?))
}

fn decode_credential(credential: &str) -> Result<UserAuthCredential, OoniError> {
    init_cmz();
    let cred_bytes = b64_decode(credential)?;
    decode_credential_bytes(&cred_bytes)
}

pub fn userauth_migrate_credential(
    credential: String,
    public_params: String,
) -> Result<String, OoniError> {
    let pp = decode_public_params(&public_params)?;
    let bytes = b64_decode(&credential)?;

    if let Ok(current) = decode_credential_bytes(&bytes) {
        if current.get_pubkey() == &pp {
            return Ok(credential);
        }
    }

    let mut user_state = ooniauth_core::UserState::new(pp);
    user_state
        .load_legacy_credential(&bytes)
        .map_err(|e| OoniError::InvalidCredential(e.to_string()))?;
    let migrated = user_state
        .get_credential()
        .ok_or(OoniError::InvalidCredential(String::from(
            "invalid credential",
        )))?;
    encode_credential(migrated)
}

pub fn get_probe_id(
    credential_b64: String,
    probe_asn: String,
    probe_cc: String,
) -> Result<ProbeIDResult, OoniError> {
    let credential = decode_credential(&credential_b64)?;
    let domain_str = format!("ooni.org/{}/{}", probe_cc, probe_asn);
    let domain = G::hash_from_bytes::<Sha512>(domain_str.as_bytes());

    let nym = credential
        .nym_id
        .ok_or(OoniError::InvalidCredential(String::from(
            "invalid credential",
        )))?
        * domain;
    let raw_id = digest_point(nym);

    Ok(ProbeIDResult {
        probe_id: hex::encode(raw_id),
    })
}

pub fn protocol_version() -> String {
    VERSION.to_string()
}

pub fn userauth_register(
    url: String,
    public_params: String,
    manifest_version: String,
    headers: Option<Vec<KeyValue>>,
    proxy: Option<String>,
    timeout: Option<f32>,
    user_agent: Option<String>,
) -> Result<CredentialResult, OoniError> {
    // initialize user state with public params
    let pp = decode_public_params(&public_params)?;
    let mut user_state = ooniauth_core::UserState::new(pp);

    // prepare registration request
    let mut rng = rand::rng();
    let (reg_request, reg_state) = user_state.request(&mut rng)?;
    let raw_bytes = reg_request.as_bytes();
    let request_payload = b64_encode(&raw_bytes);

    // prepare payload for POST to register endpoint
    let payload = RegistrationPayload {
        manifest_version: manifest_version,
        credential_sign_request: request_payload,
    };
    let json_payload = serde_json::to_string(&payload)?;

    // make the API call
    let client = build_client(proxy.as_deref(), timeout, user_agent.as_deref())?;
    let header_map = build_header_map(with_protocol_version(headers.unwrap_or_default()))?;
    let request = client
        .request("POST", &url)
        .map(|b| b.headers(header_map).body(json_payload))
        .and_then(|b| b.build().map_err(Into::into))?;

    let response: HttpResponse = client.execute(request).map(Into::into)?;

    // return early in case of failure
    if response.status_code < 200 || response.status_code >= 300 {
        return Ok(CredentialResult {
            credential: None,
            response: response,
        });
    }

    let body_text = response.body_text.as_ref().ok_or_else(|| {
        OoniError::HttpClientError(String::from("Empty response body from server"))
    })?;

    let resp: RegistrationResponse = serde_json::from_str(body_text)?;

    let reply_bytes = b64_decode(&resp.credential_sign_response)?;
    let reply = ooniauth_core::registration::open_registration::Reply::try_from(&reply_bytes[..])?;

    // handle API response in user state
    user_state.handle_response(reg_state, reply)?;

    let credential = user_state
        .get_credential()
        .ok_or(OoniError::InvalidCredential(String::from(
            "invalid credential",
        )))?;

    // serialize the full credential object so the caller can store it
    Ok(CredentialResult {
        credential: Some(encode_credential(credential)?),
        response,
    })
}

pub fn userauth_submit(
    url: String,
    content: String,
    probe_cc: String,
    probe_asn: String,
    headers: Option<Vec<KeyValue>>,
    proxy: Option<String>,
    timeout: Option<f32>,
    user_agent: Option<String>,
    credential_config: Option<CredentialConfig>,
) -> Result<CredentialResult, OoniError> {
    let (submit_payload, auth_state) = match credential_config {
        Some(config) => {
            // Initialize user state
            let pp = decode_public_params(&config.public_params)?;
            let mut user_state = ooniauth_core::UserState::new(pp);

            let credential = decode_credential(&config.credential)?;
            user_state.set_credential(credential);

            let measurement_hash = submit_measurement_hash(content.as_bytes());

            // Create submit request
            let mut rng = rand::rng();
            let ((submit_request, submit_state), probe_id) = user_state.submit_request(
                &mut rng,
                probe_cc.clone(),
                probe_asn.clone(),
                &measurement_hash,
                Range {
                    start: config.age_range.min,
                    end: config.age_range.max,
                },
                Range {
                    start: config.measurement_count_range.min,
                    end: u32::MAX,
                },
            )?;

            let request_bytes = submit_request.as_bytes();

            let payload = SubmitMeasurementPayload {
                format: "json".to_string(),
                content: content,
                nym: Some(b64_encode(&probe_id)),
                zkp_request: Some(b64_encode(&request_bytes)),
                manifest_version: Some(config.manifest_version),
                protocol_version: Some(VERSION.to_string()),
            };

            (payload, Some((user_state, submit_state)))
        }
        None => {
            let payload = SubmitMeasurementPayload {
                format: "json".to_string(),
                content: content,
                nym: None,
                zkp_request: None,
                manifest_version: None,
                protocol_version: None,
            };

            (payload, None)
        }
    };

    let json_payload = serde_json::to_string(&submit_payload)?;

    // make the API call
    let client = build_client(proxy.as_deref(), timeout, user_agent.as_deref())?;
    let header_map = build_header_map(with_protocol_version(headers.unwrap_or_default()))?;
    let request = client
        .request("POST", &url)
        .map(|b| b.headers(header_map).body(json_payload))
        .and_then(|b| b.build().map_err(Into::into))?;

    let response: HttpResponse = client.execute(request).map(Into::into)?;

    // return early in case of failure
    if response.status_code < 200 || response.status_code >= 300 {
        return Ok(CredentialResult {
            credential: None,
            response: response,
        });
    }

    // return early if the submission path was without credentials
    let Some((mut user_state, submit_state)) = auth_state else {
        return Ok(CredentialResult {
            credential: None,
            response,
        });
    };

    let body_text = response.body_text.as_ref().ok_or_else(|| {
        OoniError::HttpClientError(String::from("Empty response body from server"))
    })?;

    let resp: SubmitMeasurementResponse = serde_json::from_str(&body_text)?;
    let Some(submit_b64) = resp.submit_response else {
        return Ok(CredentialResult {
            credential: None,
            response: response,
        });
    };

    let reply_bytes = b64_decode(&submit_b64)?;
    let reply = ooniauth_core::submit::submit::Reply::try_from(&reply_bytes[..])?;

    // handle API response in user state
    user_state.handle_submit_response(submit_state, reply)?;

    let credential = user_state
        .get_credential()
        .ok_or(OoniError::InvalidCredential(String::from(
            "invalid credential",
        )))?;

    // serialize the full credential object so the caller can store it
    Ok(CredentialResult {
        credential: Some(encode_credential(credential)?),
        response,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        b64_decode, b64_encode, decode, decode_credential, decode_credential_bytes, decode_legacy,
        decode_public_params, init_cmz, protocol_version, userauth_migrate_credential,
        with_protocol_version, KeyValue, PublicParameters, G, PROTOCOL_VERSION_HEADER, VERSION,
    };

    use crate::errors::OoniError;
    use crate::get_probe_id;
    use crate::legacy_fixtures::{LEGACY_CREDENTIAL, LEGACY_SERVER};
    use crate::userauth::{userauth_register, userauth_submit, CredentialConfig, ParamRange};
    use cmz::CMZCredential;
    use ooniauth_core::submit::submit_measurement_hash;
    use ooniauth_core::{scalar_u32, ServerState, UserState};
    use sha2::Sha512;

    const BASE_URL: &str = "https://api.dev.ooni.io";

    fn kv(key: &str, value: &str) -> KeyValue {
        KeyValue {
            key: key.to_string(),
            value: value.to_string(),
        }
    }

    // Values of every header whose name matches X-Protocol-Version (case-insensitive).
    fn protocol_values(headers: &[KeyValue]) -> Vec<String> {
        headers
            .iter()
            .filter(|h| h.key.eq_ignore_ascii_case(PROTOCOL_VERSION_HEADER))
            .map(|h| h.value.clone())
            .collect()
    }

    fn server() -> ServerState {
        init_cmz();
        let saved: ServerState = bincode::deserialize(&b64_decode(LEGACY_SERVER).unwrap()).unwrap();
        ServerState::from_creds(saved.secret_key_ref().clone(), saved.public_parameters())
    }

    fn public_params(server: &ServerState) -> String {
        b64_encode(&postcard::to_allocvec(&server.public_parameters()).unwrap())
    }

    fn legacy_public_params(server: &ServerState) -> String {
        b64_encode(&bincode::serialize(&server.public_parameters()).unwrap())
    }

    fn migrated_credential_bytes() -> Vec<u8> {
        let migrated =
            userauth_migrate_credential(LEGACY_CREDENTIAL.to_string(), public_params(&server()))
                .unwrap();
        b64_decode(&migrated).unwrap()
    }

    #[test]
    fn protocol_version_added_when_absent() {
        let out = with_protocol_version(vec![kv("X-Other", "keep")]);
        assert!(
            out.iter().any(|h| h.key == "X-Other" && h.value == "keep"),
            "unrelated headers must be preserved"
        );
        assert_eq!(protocol_values(&out), vec![VERSION.to_string()]);
    }

    #[test]
    fn protocol_version_overwrites_caller() {
        let out = with_protocol_version(vec![kv(PROTOCOL_VERSION_HEADER, "bogus")]);
        assert_eq!(
            protocol_values(&out),
            vec![VERSION.to_string()],
            "caller value must be replaced, with exactly one entry"
        );
        assert!(!out.iter().any(|h| h.value == "bogus"));
    }

    #[test]
    fn protocol_version_overwrites_case_insensitive() {
        let out = with_protocol_version(vec![kv("x-protocol-version", "bogus")]);
        assert_eq!(protocol_values(&out), vec![VERSION.to_string()]);
        assert!(!out.iter().any(|h| h.value == "bogus"));
    }

    #[test]
    fn b64_round_trips() {
        let bytes = b"\x00\x01passport\xff";
        assert_eq!(b64_decode(&b64_encode(bytes)).unwrap(), bytes);
    }

    #[test]
    fn b64_decode_rejects_invalid_base64() {
        assert!(matches!(
            b64_decode("not base64!"),
            Err(OoniError::Base64DecodeError(_))
        ));
    }

    #[test]
    fn init_cmz_uses_userauth_generator() {
        init_cmz();
        assert_eq!(
            cmz::cmz_basepoints::<G>().A(),
            G::hash_from_bytes::<Sha512>(b"CMZ Generator A")
        );
    }

    #[test]
    fn decode_public_params_reads_server_params() {
        let server = server();
        let pp = decode_public_params(&public_params(&server)).unwrap();
        assert!(pp == server.public_parameters());
    }

    #[test]
    fn decode_public_params_rejects_garbage() {
        assert!(matches!(
            decode_public_params(&b64_encode(b"garbage")),
            Err(OoniError::BinaryDecodeError(_))
        ));
    }

    #[test]
    fn decode_public_params_accepts_legacy_bincode() {
        let server = server();
        let pp = decode_public_params(&legacy_public_params(&server)).unwrap();
        assert!(pp == server.public_parameters());
    }

    #[test]
    fn decode_public_params_reports_both_errors() {
        match decode_public_params(&b64_encode(b"garbage")) {
            Err(OoniError::BinaryDecodeError(msg)) => {
                assert!(msg.contains("postcard") && msg.contains("bincode"), "{msg}")
            }
            other => panic!("expected a decode error, got {other:?}"),
        }
    }

    #[test]
    fn decode_legacy_rejects_extra_bytes() {
        let mut bytes = bincode::serialize(&7u32).unwrap();
        assert_eq!(decode_legacy::<u32>(&bytes), Ok(7));
        bytes.push(0);
        assert!(decode_legacy::<u32>(&bytes).is_err());
    }

    #[test]
    fn decode_legacy_rejects_huge_length() {
        // Bincode public parameters store their list of points with a u64
        // length prefix of 3.
        let mut bytes = b64_decode(&legacy_public_params(&server())).unwrap();
        let prefix = 3u64.to_le_bytes();
        let at = bytes
            .windows(prefix.len())
            .position(|w| w == prefix)
            .expect("public parameters should contain the length prefix");
        bytes[at..at + prefix.len()].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(decode_legacy::<PublicParameters>(&bytes).is_err());
    }

    #[test]
    fn migrate_credential_accepts_legacy_public_params() {
        let server = server();
        let migrated = userauth_migrate_credential(
            LEGACY_CREDENTIAL.to_string(),
            legacy_public_params(&server),
        )
        .expect("old-format public parameters should still work");
        assert!(decode_credential(&migrated).is_ok());
    }

    #[test]
    fn decode_rejects_extra_bytes() {
        let mut bytes = postcard::to_allocvec(&7u32).unwrap();
        assert_eq!(decode::<u32>(&bytes), Ok(7));
        bytes.push(0);
        assert!(decode::<u32>(&bytes).is_err());
    }

    #[test]
    fn decode_credential_bytes_round_trips() {
        let bytes = migrated_credential_bytes();
        let credential = decode_credential_bytes(&bytes).unwrap();
        assert_eq!(postcard::to_allocvec(&credential).unwrap(), bytes);
    }

    #[test]
    fn decode_credential_bytes_rejects_extra_bytes() {
        let mut bytes = migrated_credential_bytes();
        bytes.push(0);
        assert!(matches!(
            decode_credential_bytes(&bytes),
            Err(OoniError::BinaryDecodeError(_))
        ));
    }

    #[test]
    fn decode_credential_bytes_rejects_truncated_input() {
        let bytes = migrated_credential_bytes();
        assert!(decode_credential_bytes(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn decode_credential_rejects_invalid_input() {
        assert!(matches!(
            decode_credential("not base64!"),
            Err(OoniError::Base64DecodeError(_))
        ));
        assert!(matches!(
            decode_credential(&b64_encode(b"garbage")),
            Err(OoniError::BinaryDecodeError(_))
        ));
    }

    #[test]
    fn decode_credential_rejects_legacy_format() {
        server();
        assert!(decode_credential(&LEGACY_CREDENTIAL.to_string()).is_err());
    }

    #[test]
    fn decode_credential_rejects_bincode_encoding() {
        let credential = decode_credential_bytes(&migrated_credential_bytes()).unwrap();
        let bincode = b64_encode(&bincode::serialize(&credential).unwrap());
        assert!(decode_credential(&bincode).is_err());
    }

    #[test]
    fn migrate_credential_converts_legacy_credential() {
        let server = server();
        let migrated =
            userauth_migrate_credential(LEGACY_CREDENTIAL.to_string(), public_params(&server))
                .expect("legacy credential should migrate");

        assert_ne!(migrated, LEGACY_CREDENTIAL.to_string());
        let credential = decode_credential(&migrated).expect("migrated credential should decode");
        credential
            .verify_MAC(server.secret_key_ref())
            .expect("migrated credential should still be valid for the issuer");
    }

    #[test]
    fn migrate_credential_returns_current_credential_unchanged() {
        let server = server();
        let pp = public_params(&server);
        let once = userauth_migrate_credential(LEGACY_CREDENTIAL.to_string(), pp.clone()).unwrap();
        let twice = userauth_migrate_credential(once.clone(), pp).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn migrate_credential_rejects_wrong_public_params() {
        init_cmz();
        let other = ServerState::new(&mut rand::rng());
        let result =
            userauth_migrate_credential(LEGACY_CREDENTIAL.to_string(), public_params(&other));
        assert!(matches!(result, Err(OoniError::InvalidCredential(_))));
    }

    #[test]
    fn migrate_credential_rejects_invalid_input() {
        let pp = public_params(&server());
        assert!(matches!(
            userauth_migrate_credential("not base64!".into(), pp.clone()),
            Err(OoniError::Base64DecodeError(_))
        ));
        assert!(matches!(
            userauth_migrate_credential(b64_encode(b"garbage"), pp),
            Err(OoniError::InvalidCredential(_))
        ));
    }

    #[test]
    fn get_probe_id_matches_upstream() {
        let server = server();
        let migrated =
            userauth_migrate_credential(LEGACY_CREDENTIAL.to_string(), public_params(&server))
                .unwrap();
        let credential = decode_credential(&migrated).unwrap();
        let age = scalar_u32(credential.age.as_ref().unwrap()).unwrap();
        let count = scalar_u32(credential.measurement_count.as_ref().unwrap()).unwrap();

        let mut user = UserState::new(server.public_parameters());
        user.set_credential(credential);
        let hash = submit_measurement_hash(b"probe id test");
        let (_, upstream_id) = user
            .submit_request(
                &mut rand::rng(),
                "US".into(),
                "AS1234".into(),
                &hash,
                age - 30..age + 1,
                count..count + 100,
            )
            .unwrap();

        let ours = get_probe_id(migrated, "AS1234".into(), "US".into()).unwrap();
        assert_eq!(ours.probe_id, hex::encode(upstream_id));
    }

    #[test]
    fn protocol_version_matches_ooniauth_core() {
        let version = protocol_version();
        assert!(!version.is_empty(), "protocol version must not be empty");
        assert_eq!(version, VERSION.to_string());
    }

    #[test]
    fn userauth_register_works_with_public_params() {
        let url = format!("{BASE_URL}/api/v1/sign_credential");

        let public_params = "AdqzxWc0xFMFlXygX+KfKxRGy6EEOgukeGokXmfsBA0QAUiqSrbV636keUJkvV8SfGpuD3P1sqor6w6jlTZxUIN6AwAAAAAAAADK2ygnqfhicm2pXO8Tu73Pu4AhHrJExfG1rW8uLk1UfQzxKzdpwnhmUx7qsdD9yXoy3J1B4Bh4OXMan2VfTPJVvs7JmVFr3V6iSqgoV1+RJfgQZXq5WB9439tng+4bUWs=";
        let manifest_version = "TjxIhQyJHRZsqmidU_coSEl2dZUiBGvL";

        let result = userauth_register(
            url,
            public_params.to_string(),
            manifest_version.to_string(),
            None,
            None,
            None,
            None,
        )
        .expect("The FFI call itself should not throw an OoniError");

        assert_eq!(
            result.response.status_code, 200,
            "Server should return 200 OK. Body: {:?}",
            result.response.body_text
        );

        let credential_b64 = result
            .credential
            .expect("Credential should be present on 200 OK");

        assert!(
            !credential_b64.is_empty(),
            "Encoded credential string should not be empty"
        );
    }

    #[test]
    fn userauth_submit_works_with_mock_measurement() {
        let public_params = "AdqzxWc0xFMFlXygX+KfKxRGy6EEOgukeGokXmfsBA0QAUiqSrbV636keUJkvV8SfGpuD3P1sqor6w6jlTZxUIN6AwAAAAAAAADK2ygnqfhicm2pXO8Tu73Pu4AhHrJExfG1rW8uLk1UfQzxKzdpwnhmUx7qsdD9yXoy3J1B4Bh4OXMan2VfTPJVvs7JmVFr3V6iSqgoV1+RJfgQZXq5WB9439tng+4bUWs=".to_string();
        let manifest_version = "TjxIhQyJHRZsqmidU_coSEl2dZUiBGvL".to_string();

        let reg_result = userauth_register(
            format!("{BASE_URL}/api/v1/sign_credential"),
            public_params.clone(),
            manifest_version.clone(),
            None,
            None,
            None,
            None,
        )
        .expect("Registration failed");

        let credential = reg_result.credential.expect("No credential returned");

        let probe_cc = "IT".to_string();
        let probe_asn = "AS117".to_string();
        let probe_id = get_probe_id(credential.clone(), probe_cc.clone(), probe_asn.clone())
            .expect("No probe id returned");

        let measurement_content = serde_json::json!({
            "id": "bdd20d7a-bba5-40dd-a111-9863d7908572",
            "measurement_start_time": "2026-03-31 23:59:58",
            "probe_id": probe_id.probe_id,
            "probe_asn": probe_asn,
            "probe_cc": probe_cc,
            "software_name": "ooniprobe-engine",
            "software_version": "0.1.0",
            "test_name": "dummy",
            "test_start_time": "2019-10-28 12:51:06",
            "test_version": "0.1.0",
            "test_keys": {"failure": null}
        })
        .to_string();

        let submit_url = format!("{BASE_URL}/api/v1/submit_measurement");
        let credential_config = Some(CredentialConfig {
            credential: credential,
            public_params: public_params,
            manifest_version: manifest_version,
            age_range: ParamRange {
                min: 2461110,
                max: 2826140,
            },
            measurement_count_range: ParamRange {
                min: 0,
                max: 10000000,
            },
        });
        let submit_result = userauth_submit(
            submit_url,
            measurement_content,
            probe_cc.clone(),
            probe_asn.clone(),
            None,
            None,
            None,
            None,
            credential_config,
        )
        .expect("Submission call failed");

        assert_eq!(
            submit_result.response.status_code, 200,
            "Submission rejected by collector"
        );
        assert!(
            submit_result.credential.is_some(),
            "Should have received an updated credential"
        );
    }
}

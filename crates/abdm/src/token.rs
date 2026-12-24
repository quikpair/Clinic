//! The signed token ABDM puts on its calls to us: RS256, checked with the gateway's published keys (JWKS).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::Value;

fn part(s: &str) -> Option<Vec<u8>> {
    B64.decode(s.trim_end_matches('=')).ok()
}

/// The id of the key that signed it.
pub fn key_id(jwt: &str) -> Option<String> {
    let head: Value = serde_json::from_slice(&part(jwt.split('.').next()?)?).ok()?;
    head["kid"].as_str().map(String::from)
}

/// Signed by one of these keys and not expired (`now` in Unix seconds).
pub fn valid(jwt: &str, keys: &[Value], now: i64) -> bool {
    let check = || -> Option<bool> {
        let (signed, signature) = jwt.rsplit_once('.')?;
        let (head, claims) = signed.split_once('.')?;
        let head: Value = serde_json::from_slice(&part(head)?).ok()?;
        let claims: Value = serde_json::from_slice(&part(claims)?).ok()?;
        // A token without an end would work for ever: refused.
        if head["alg"] != "RS256" || claims["exp"].as_f64()? as i64 <= now {
            return None;
        }
        let kid = head["kid"].as_str();
        let signature = part(signature)?;
        Some(keys.iter().filter(|k| k["kty"] == "RSA" && (kid.is_none() || k["kid"].as_str() == kid)).any(|k| {
            let (Some(n), Some(e)) = (k["n"].as_str().and_then(part), k["e"].as_str().and_then(part)) else { return false };
            RsaPublicKeyComponents { n, e }.verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature).is_ok()
        }))
    };
    check().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The worked example of RFC 7515, appendix A.2.
    #[test]
    fn rfc_7515_example() {
        let jwt = "eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.\
            cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4\
            BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqv\
            hJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw";
        let n = "ofgWCuLjybRlzo0tZWJjNiuSfb4p4fAkd_wWJcyQoTbji9k0l8W26mPddxHmfHQp-Vaw-4qPCJrcS2mJPMEzP1Pt0Bm4d4QlL-yRT-SFd2lZS-pCgNMsD1W_YpRPEwOWvG6b\
            32690r2jZ47soMZo9wGzjb_7OMg0LOL-bSf63kpaSHSXndS5z5rexMdbBYUsLA9e-KXBdQOS-UTo7WTBEMa2R2CapHg665xsmtdVMTBQY4uDZlxvb3qCo5ZwKh9kG4LT6_I5\
            IhlJH7aGhyxXFvUK-DWNmoudF8NAco9_h9iaGNj8q2ethFkMLs91kzk2PAcDTW9gb54h4FRWyuXpoQ";
        let keys = [json!({"kty": "RSA", "n": n, "e": "AQAB"})];
        assert!(valid(jwt, &keys, 1_300_819_000));
        assert!(!valid(jwt, &keys, 1_300_819_380), "expired");
        assert!(!valid(jwt, &[], 1_300_819_000));
        let changed = jwt.replace("eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAs", "eyJpc3MiOiJqb2UiLA0KICJleHAiOjk5MDA4MTkzODAs");
        assert!(!valid(&changed, &keys, 1_300_819_000), "a changed end date");
        let unsigned = format!("{}.{}.", B64.encode(r#"{"alg":"none"}"#), B64.encode(r#"{"exp":9999999999}"#));
        assert!(!valid(&unsigned, &keys, 0));
        assert!(!valid("not a token", &keys, 0));
    }
}

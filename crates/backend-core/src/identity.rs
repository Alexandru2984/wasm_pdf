//! Access-token policy and active-session lookup shared by both adapters.

use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const ME_QUERY: &str = r"SELECT u.id, u.email, u.email_verified_at IS NOT NULL AS email_verified,
           u.display_name, u.mfa_required
    FROM sessions s JOIN users u ON u.id = s.user_id
    WHERE s.id = $1 AND u.id = $2 AND s.revoked_at IS NULL
      AND s.expires_at > now() AND s.idle_expires_at > now()
      AND u.status = 'active' AND u.token_version = $3";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AccessClaims {
    pub sub: Uuid,
    pub sid: Uuid,
    pub ver: i32,
    pub iss: String,
    pub aud: String,
    pub iat: i64,
    pub exp: i64,
    pub jti: Uuid,
}

#[derive(Clone, Debug, Serialize)]
pub struct PublicUser {
    pub id: Uuid,
    pub email: String,
    pub email_verified: bool,
    pub display_name: String,
    pub mfa_required: bool,
}

#[derive(Debug, Serialize)]
pub struct MeResponse {
    pub user: PublicUser,
}

pub fn bearer_token(value: &str) -> Option<&str> {
    value
        .strip_prefix("Bearer ")
        .filter(|value| !value.is_empty() && value.len() <= 4096)
}

#[derive(Clone)]
pub struct AccessTokenValidator {
    key: DecodingKey,
    validation: Validation,
}

impl AccessTokenValidator {
    pub fn new(secret: &[u8], issuer: &str, audience: &str) -> Self {
        #[cfg(target_os = "wasi")]
        wasi_crypto::install();
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_issuer(&[issuer]);
        validation.set_audience(&[audience]);
        validation.leeway = 5;
        Self {
            key: DecodingKey::from_secret(secret),
            validation,
        }
    }

    /// # Errors
    /// Returns an error for an invalid signature, claim or token format.
    pub fn decode(&self, token: &str) -> jsonwebtoken::errors::Result<AccessClaims> {
        decode::<AccessClaims>(token, &self.key, &self.validation).map(|data| data.claims)
    }
}

// jsonwebtoken performs identical JOSE and claim validation on both runtimes.
// On WASI only, supply its documented crypto-provider interface using the
// existing RustCrypto HMAC primitive for verification and session issuance.
#[cfg(target_os = "wasi")]
pub(crate) mod wasi_crypto {
    use hmac::{Hmac, KeyInit, Mac};
    use jsonwebtoken::{
        Algorithm,
        crypto::{CryptoProvider, JwkUtils, JwtSigner, JwtVerifier},
        errors::ErrorKind,
    };
    use sha2::Sha256;
    use signature::{Error, Signer, Verifier};

    struct Hs256Verifier(Hmac<Sha256>);

    impl Verifier<Vec<u8>> for Hs256Verifier {
        fn verify(&self, message: &[u8], signature: &Vec<u8>) -> Result<(), Error> {
            let mut mac = self.0.clone();
            mac.update(message);
            mac.verify_slice(signature).map_err(|_| Error::new())
        }
    }

    impl JwtVerifier for Hs256Verifier {
        fn algorithm(&self) -> Algorithm {
            Algorithm::HS256
        }
    }

    struct Hs256Signer(Hmac<Sha256>);

    impl Signer<Vec<u8>> for Hs256Signer {
        fn try_sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
            let mut mac = self.0.clone();
            mac.update(message);
            Ok(mac.finalize().into_bytes().to_vec())
        }
    }

    impl JwtSigner for Hs256Signer {
        fn algorithm(&self) -> Algorithm {
            Algorithm::HS256
        }
    }

    static PROVIDER: CryptoProvider = CryptoProvider {
        signer_factory: |algorithm, key| {
            if *algorithm != Algorithm::HS256 {
                return Err(ErrorKind::InvalidAlgorithm.into());
            }
            let mac = Hmac::<Sha256>::new_from_slice(key.try_get_hmac_secret()?)
                .map_err(|_| ErrorKind::InvalidKeyFormat)?;
            Ok(Box::new(Hs256Signer(mac)))
        },
        verifier_factory: |algorithm, key| {
            if *algorithm != Algorithm::HS256 {
                return Err(ErrorKind::InvalidAlgorithm.into());
            }
            let mac = Hmac::<Sha256>::new_from_slice(key.try_get_hmac_secret()?)
                .map_err(|_| ErrorKind::InvalidKeyFormat)?;
            Ok(Box::new(Hs256Verifier(mac)))
        },
        jwk_utils: JwkUtils::new_unimplemented(),
    };

    pub(crate) fn install() {
        // A component instance can resolve multiple access tokens. The provider
        // is process-local and immutable after the first installation.
        let _ = PROVIDER.install_default();
    }
}

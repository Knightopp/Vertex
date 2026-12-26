use base64::{engine::general_purpose::STANDARD as B64, Engine};
use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{DerSignature, SigningKey, VerifyingKey};
use p256::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use rand_core::OsRng;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid public key: {0}")]
    InvalidPublicKey(String),
    #[error("invalid private key: {0}")]
    InvalidPrivateKey(String),
    #[error("invalid signature encoding: {0}")]
    InvalidSignature(String),
    #[error("signature verification failed")]
    VerificationFailed,
}

/// Generate a new ECDSA P-256 signing keypair.
pub fn generate_p256_keypair() -> SigningKey {
    SigningKey::random(&mut OsRng)
}

/// Export private key as PKCS#8 DER bytes (for DPAPI-protected storage).
pub fn export_private_key_pkcs8_der(key: &SigningKey) -> Result<Vec<u8>, CryptoError> {
    key.to_pkcs8_der()
        .map(|d| d.as_bytes().to_vec())
        .map_err(|e| CryptoError::InvalidPrivateKey(e.to_string()))
}

/// Import private key from PKCS#8 DER bytes.
pub fn import_private_key_pkcs8_der(der: &[u8]) -> Result<SigningKey, CryptoError> {
    SigningKey::from_pkcs8_der(der).map_err(|e| CryptoError::InvalidPrivateKey(e.to_string()))
}

/// Export public key as base64-encoded SPKI DER (matches Android Keystore `PublicKey.encoded`).
pub fn export_public_key_spki_b64(key: &VerifyingKey) -> Result<String, CryptoError> {
    let spki = key
        .to_public_key_der()
        .map_err(|e| CryptoError::InvalidPublicKey(e.to_string()))?;
    Ok(B64.encode(spki.as_bytes()))
}

/// Import public key from base64-encoded SPKI DER.
pub fn import_public_key_spki_b64(b64: &str) -> Result<VerifyingKey, CryptoError> {
    let der = B64
        .decode(b64.trim())
        .map_err(|e| CryptoError::InvalidPublicKey(e.to_string()))?;
    VerifyingKey::from_public_key_der(&der).map_err(|e| CryptoError::InvalidPublicKey(e.to_string()))
}

/// Sign bytes using ECDSA P-256 SHA-256, returning base64 ASN.1 DER signature.
pub fn sign_der_b64(key: &SigningKey, message: &[u8]) -> String {
    let sig: DerSignature = key.sign(message);
    B64.encode(sig.as_bytes())
}

/// Verify base64 ASN.1 DER ECDSA P-256 SHA-256 signature against SPKI base64 public key.
pub fn verify_der_b64(
    pubkey_spki_b64: &str,
    message: &[u8],
    sig_b64: &str,
) -> Result<(), CryptoError> {
    let vk = import_public_key_spki_b64(pubkey_spki_b64)?;
    let sig_bytes = B64
        .decode(sig_b64.trim())
        .map_err(|e| CryptoError::InvalidSignature(e.to_string()))?;
    let sig = DerSignature::from_bytes(&sig_bytes)
        .map_err(|e| CryptoError::InvalidSignature(e.to_string()))?;
    vk.verify(message, &sig)
        .map_err(|_| CryptoError::VerificationFailed)
}

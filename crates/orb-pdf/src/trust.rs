use der::{Decode, DecodePem, Encode};
use p256::ecdsa::{Signature as P256Sig, VerifyingKey as P256Key};
use p384::ecdsa::{Signature as P384Sig, VerifyingKey as P384Key};
use rsa::PublicKey as RsaPublicKey;
use rsa::pkcs1v15::{Signature as RsaSig, VerifyingKey as RsaVerifyingKey};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};
use signature::Verifier;
use spki::DecodePublicKey;
use x509_cert::Certificate;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrustStatus {
    TrustedByUserRoot,
    SelfSigned,
    UnverifiedIssuer,
    InvalidCertificate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustEvaluation {
    pub status: TrustStatus,
    pub detail: String,
    pub matched_root_subject: Option<String>,
}

/// Platform-portable certificate trust evaluation boundary.
///
/// Web builds use `WebTrustProvider` (explicit identity warnings + optional user-imported PEM roots).
/// Future native Windows/macOS apps plug in OS trust stores (CryptoAPI / Security.framework).
pub trait CertificateTrustProvider {
    fn evaluate_chain(&self, chain_der: &[Vec<u8>]) -> TrustEvaluation;
}

#[derive(Debug, Default)]
pub struct WebTrustProvider {
    roots: Vec<Certificate>,
}

impl WebTrustProvider {
    pub fn from_pem_list(pems: &[String]) -> Self {
        let mut roots = Vec::new();
        for pem in pems {
            let trimmed = pem.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Support multiple concatenated PEM blocks
            for chunk in trimmed.split("-----END CERTIFICATE-----") {
                if let Some(start) = chunk.find("-----BEGIN CERTIFICATE-----") {
                    let block = format!("{}-----END CERTIFICATE-----", &chunk[start..]);
                    if let Ok(cert) = Certificate::from_pem(&block) {
                        roots.push(cert);
                    }
                }
            }
        }
        Self { roots }
    }
}

impl CertificateTrustProvider for WebTrustProvider {
    fn evaluate_chain(&self, chain_der: &[Vec<u8>]) -> TrustEvaluation {
        let Some(leaf_der) = chain_der.first() else {
            return TrustEvaluation {
                status: TrustStatus::InvalidCertificate,
                detail: "No X.509 certificate embedded in signature.".into(),
                matched_root_subject: None,
            };
        };

        let Ok(leaf) = Certificate::from_der(leaf_der) else {
            return TrustEvaluation {
                status: TrustStatus::InvalidCertificate,
                detail: "Embedded signer certificate could not be parsed as X.509 DER.".into(),
                matched_root_subject: None,
            };
        };

        // Check against user-imported trusted root certificates
        for root in &self.roots {
            if let Ok(root_der) = root.to_der() {
                if &root_der == leaf_der {
                    return TrustEvaluation {
                        status: TrustStatus::TrustedByUserRoot,
                        detail: "Signer certificate directly matches a user-imported trusted root certificate.".into(),
                        matched_root_subject: Some(root.tbs_certificate().subject().to_string()),
                    };
                }
            }
            if leaf.tbs_certificate().issuer() == root.tbs_certificate().subject()
                && verify_cert_signed_by(&leaf, root)
            {
                return TrustEvaluation {
                    status: TrustStatus::TrustedByUserRoot,
                    detail: "Certificate chain verified against a user-imported trusted root CA."
                        .into(),
                    matched_root_subject: Some(root.tbs_certificate().subject().to_string()),
                };
            }
            // Check intermediate certificates in chain
            for cert_der in chain_der.iter().skip(1) {
                if let Ok(inter) = Certificate::from_der(cert_der) {
                    if inter.tbs_certificate().issuer() == root.tbs_certificate().subject()
                        && verify_cert_signed_by(&inter, root)
                        && verify_cert_signed_by(&leaf, &inter)
                    {
                        return TrustEvaluation {
                            status: TrustStatus::TrustedByUserRoot,
                            detail: "Certificate chain (via intermediate) verified against a user-imported trusted root CA.".into(),
                            matched_root_subject: Some(root.tbs_certificate().subject().to_string()),
                        };
                    }
                }
            }
        }

        if leaf.tbs_certificate().issuer() == leaf.tbs_certificate().subject() {
            TrustEvaluation {
                status: TrustStatus::SelfSigned,
                detail: "Certificate is self-signed and not in the trusted root list. Import its PEM certificate to mark it trusted.".into(),
                matched_root_subject: None,
            }
        } else {
            TrustEvaluation {
                status: TrustStatus::UnverifiedIssuer,
                detail: "Browser sandbox has no OS trust-store access; import the issuing root CA PEM to verify chain trust.".into(),
                matched_root_subject: None,
            }
        }
    }
}

pub(crate) fn verify_cert_signed_by(subject: &Certificate, issuer: &Certificate) -> bool {
    let Ok(tbs_der) = subject.tbs_certificate().to_der() else {
        return false;
    };
    let sig_bytes = subject.signature().raw_bytes();
    let spki_der = match issuer.tbs_certificate().subject_public_key_info().to_der() {
        Ok(b) => b,
        Err(_) => return false,
    };
    let oid = subject.signature_algorithm().oid;
    verify_raw_signature(&spki_der, &oid.to_string(), &tbs_der, sig_bytes)
}

pub(crate) fn verify_raw_signature(
    spki_der: &[u8],
    sig_alg_oid: &str,
    message: &[u8],
    sig_bytes: &[u8],
) -> bool {
    match sig_alg_oid {
        // sha256WithRSAEncryption
        "1.2.840.113549.1.1.11" => {
            let Ok(pub_key) = RsaPublicKey::from_public_key_der(spki_der) else {
                return false;
            };
            let vk = RsaVerifyingKey::<Sha256>::new(pub_key);
            let Ok(sig) = RsaSig::try_from(sig_bytes) else {
                return false;
            };
            vk.verify(message, &sig).is_ok()
        }
        // sha384WithRSAEncryption
        "1.2.840.113549.1.1.12" => {
            let Ok(pub_key) = RsaPublicKey::from_public_key_der(spki_der) else {
                return false;
            };
            let vk = RsaVerifyingKey::<Sha384>::new(pub_key);
            let Ok(sig) = RsaSig::try_from(sig_bytes) else {
                return false;
            };
            vk.verify(message, &sig).is_ok()
        }
        // sha512WithRSAEncryption
        "1.2.840.113549.1.1.13" => {
            let Ok(pub_key) = RsaPublicKey::from_public_key_der(spki_der) else {
                return false;
            };
            let vk = RsaVerifyingKey::<Sha512>::new(pub_key);
            let Ok(sig) = RsaSig::try_from(sig_bytes) else {
                return false;
            };
            vk.verify(message, &sig).is_ok()
        }
        // sha1WithRSAEncryption
        "1.2.840.113549.1.1.5" => {
            let Ok(pub_key) = RsaPublicKey::from_public_key_der(spki_der) else {
                return false;
            };
            let vk = RsaVerifyingKey::<Sha1>::new(pub_key);
            let Ok(sig) = RsaSig::try_from(sig_bytes) else {
                return false;
            };
            vk.verify(message, &sig).is_ok()
        }
        // ecdsa-with-SHA256
        "1.2.840.10045.4.3.2" => {
            let Ok(vk) = P256Key::from_public_key_der(spki_der) else {
                return false;
            };
            if let Ok(sig) = P256Sig::from_der(sig_bytes) {
                if vk.verify(message, &sig).is_ok() {
                    return true;
                }
            }
            if let Ok(sig) = P256Sig::from_slice(sig_bytes) {
                return vk.verify(message, &sig).is_ok();
            }
            false
        }
        // ecdsa-with-SHA384
        "1.2.840.10045.4.3.3" => {
            let Ok(vk) = P384Key::from_public_key_der(spki_der) else {
                return false;
            };
            if let Ok(sig) = P384Sig::from_der(sig_bytes) {
                if vk.verify(message, &sig).is_ok() {
                    return true;
                }
            }
            if let Ok(sig) = P384Sig::from_slice(sig_bytes) {
                return vk.verify(message, &sig).is_ok();
            }
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use der::asn1::UtcTime;
    use p256::ecdsa::{DerSignature as P256DerSig, SigningKey as P256SigningKey};
    use spki::{EncodePublicKey, SubjectPublicKeyInfoOwned};
    use x509_cert::builder::{Builder, CertificateBuilder, profile::BuilderProfile};
    use x509_cert::name::Name;
    use x509_cert::serial_number::SerialNumber;
    use x509_cert::time::{Time, Validity};

    use super::*;

    struct TestCertProfile {
        issuer: Name,
        subject: Name,
    }

    impl BuilderProfile for TestCertProfile {
        fn get_issuer(&self, _subject: &Name) -> Name {
            self.issuer.clone()
        }

        fn get_subject(&self) -> Name {
            self.subject.clone()
        }

        fn build_extensions(
            &self,
            _spk: spki::SubjectPublicKeyInfoRef<'_>,
            _issuer_spk: spki::SubjectPublicKeyInfoRef<'_>,
            _tbs: &x509_cert::TbsCertificate,
        ) -> x509_cert::builder::Result<Vec<x509_cert::ext::Extension>> {
            Ok(Vec::new())
        }
    }

    fn test_validity() -> Validity {
        Validity::new(
            Time::UtcTime(
                UtcTime::from_unix_duration(std::time::Duration::from_secs(1_735_689_600)).unwrap(),
            ),
            Time::UtcTime(
                UtcTime::from_unix_duration(std::time::Duration::from_secs(1_893_456_000)).unwrap(),
            ),
        )
    }

    fn build_p256_cert(
        issuer_dn: &str,
        subject_dn: &str,
        serial: &[u8],
        subject_key: &P256SigningKey,
        issuer_key: &P256SigningKey,
    ) -> Certificate {
        let spki_doc = p256::PublicKey::from(subject_key.verifying_key())
            .to_public_key_der()
            .unwrap();
        let spki = SubjectPublicKeyInfoOwned::try_from(spki_doc.as_bytes()).unwrap();
        let builder = CertificateBuilder::new(
            TestCertProfile {
                issuer: Name::from_str(issuer_dn).unwrap(),
                subject: Name::from_str(subject_dn).unwrap(),
            },
            SerialNumber::new(serial).unwrap(),
            test_validity(),
            spki,
        )
        .unwrap();
        builder.build::<_, P256DerSig>(issuer_key).unwrap()
    }

    #[test]
    fn verifies_ca_issued_leaf_chain_and_rejects_wrong_issuer_key() {
        let root_key = P256SigningKey::from_bytes(&[0x11u8; 32].into()).unwrap();
        let wrong_root_key = P256SigningKey::from_bytes(&[0x22u8; 32].into()).unwrap();
        let leaf_key = P256SigningKey::from_bytes(&[0x33u8; 32].into()).unwrap();

        let root_dn = "CN=Orb Test Root CA,O=Orb";
        let leaf_dn = "CN=Orb Leaf Signer,O=Orb";

        let root_cert = build_p256_cert(root_dn, root_dn, &[0x01], &root_key, &root_key);
        let wrong_root_cert =
            build_p256_cert(root_dn, root_dn, &[0x02], &wrong_root_key, &wrong_root_key);
        let leaf_cert = build_p256_cert(root_dn, leaf_dn, &[0x03], &leaf_key, &root_key);

        let leaf_der = leaf_cert.to_der().unwrap();
        let root_pem = der::pem::encode_string(
            "CERTIFICATE",
            der::pem::LineEnding::LF,
            &root_cert.to_der().unwrap(),
        )
        .unwrap();
        let wrong_root_pem = der::pem::encode_string(
            "CERTIFICATE",
            der::pem::LineEnding::LF,
            &wrong_root_cert.to_der().unwrap(),
        )
        .unwrap();

        let empty_trust = WebTrustProvider::default();
        assert_eq!(
            empty_trust
                .evaluate_chain(std::slice::from_ref(&leaf_der))
                .status,
            TrustStatus::UnverifiedIssuer
        );

        let valid_trust = WebTrustProvider::from_pem_list(&[root_pem]);
        let eval = valid_trust.evaluate_chain(std::slice::from_ref(&leaf_der));
        assert_eq!(eval.status, TrustStatus::TrustedByUserRoot);
        assert_eq!(eval.matched_root_subject.as_deref(), Some(root_dn));

        let wrong_trust = WebTrustProvider::from_pem_list(&[wrong_root_pem]);
        assert_eq!(
            wrong_trust.evaluate_chain(&[leaf_der]).status,
            TrustStatus::UnverifiedIssuer
        );
    }
}

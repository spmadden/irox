// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

use crate::{invalid, load_authenticode_hash, read_pe_exact, PEFile};
use cms::cert::x509::der::{self, AnyRef, Decode, Encode, Reader, SliceReader, Tag, Tagged};
use cms::cert::x509::spki::{AlgorithmIdentifierOwned, ObjectIdentifier};
use cms::cert::CertificateChoices;
use cms::content_info::ContentInfo;
use cms::signed_data::{SignedData, SignerIdentifier, SignerInfo};
use core::fmt::{Debug, Formatter};
use irox_bits::{Error, Seek};
use irox_tools::hash::{Hasher, SHA1, SHA256};
use irox_tools::hex;
use p384::ecdsa::signature::hazmat::PrehashVerifier;
use rsa::pkcs8::DecodePublicKey;
use rsa::traits::PublicKeyParts;
use rsa::Pkcs1v15Sign;
use std::fs::File;
use std::path::Path;

const SIGNED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2");
const PE_IMAGE: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.4.1.311.2.1.15");
const INDIRECT_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.4.1.311.2.1.4");
const SHA256_OID: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");
const MESSAGE_DIGEST: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.4");
const CONTENT_TYPE: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.3");
const RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const RSA_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11");
const EC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const EC_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.2");
const P384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.34");

fn decoded<T>(result: der::Result<T>) -> Result<T, Error> {
    result.map_err(|_| invalid("Invalid Authenticode DER"))
}

// Apply structural limits before CMS decodes and sorts nested sets.
fn bound_der(input: &[u8], depth: u8, budget: &mut usize) -> Result<(), Error> {
    if depth > 32 {
        return Err(invalid("Excessive Authenticode nesting"));
    }
    let mut reader = decoded(SliceReader::new(input))?;
    let mut children = 0;
    while !reader.is_finished() {
        children += 1;
        if children > 128 || *budget == 0 {
            return Err(invalid("Excessive Authenticode elements"));
        }
        *budget -= 1;
        let item = decoded(AnyRef::decode(&mut reader))?;
        if item.tag().is_constructed() {
            bound_der(item.value(), depth + 1, budget)?;
        }
    }
    Ok(())
}

/// Read one embedded PKCS#7 WIN_CERTIFICATE. Multiple entries are unsupported.
pub fn read_certificate_data(file: &mut File, pe: &PEFile) -> Result<SignedData, Error> {
    decoded(read_content_info(file, pe)?.content.decode_as())
}

fn read_content_info(file: &mut File, pe: &PEFile) -> Result<ContentInfo, Error> {
    let (_, _, _, table) = pe.certificate_layout()?;
    let offset = u64::from(table.virtual_address);
    if !(8..=1024 * 1024).contains(&table.size)
        || offset + u64::from(table.size) != file.metadata()?.len()
        || offset % 8 != 0
    {
        return Err(invalid("Invalid PE certificate table"));
    }
    let mut header = [0u8; 8];
    read_pe_exact(file, &mut header, offset)?;
    let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    if length < 8
        || length > table.size
        || (length + 7) & !7 != table.size
        || header[4..] != [0, 2, 2, 0]
    {
        return Err(invalid(
            "Unsupported WIN_CERTIFICATE header or multiple entries",
        ));
    }
    let mut buffer = vec![0u8; table.size as usize - 8];
    read_pe_exact(file, &mut buffer, offset + 8)?;
    let (declared, _) = buffer
        .split_at_checked(length as usize - 8)
        .ok_or_else(|| invalid("Invalid Authenticode certificate length"))?;
    let mut reader = decoded(SliceReader::new(declared))?;
    let _ = decoded(AnyRef::decode(&mut reader))?;
    let end = u32::from(reader.position()) as usize;
    let (encoded, padding) = buffer
        .split_at_checked(end)
        .ok_or_else(|| invalid("Invalid Authenticode DER length"))?;
    if padding.len() > 7 || padding.iter().any(|&b| b != 0) {
        return Err(invalid("Invalid Authenticode padding"));
    }
    let mut remaining_elements = 8192;
    bound_der(encoded, 0, &mut remaining_elements)?;
    let content = decoded(ContentInfo::from_der(encoded))?;
    if content.content_type != SIGNED_DATA {
        return Err(invalid("Expected PKCS#7 signed-data"));
    }
    Ok(content)
}

fn read_field<'a>(reader: &mut SliceReader<'a>, expected: Tag) -> Result<AnyRef<'a>, Error> {
    let field = decoded(AnyRef::decode(reader))?;
    decoded(field.tag().assert_eq(expected))?;
    Ok(field)
}

// RFC 5652 section 5.4 substitutes the SET OF tag for the implicit [0] tag.
// Hash the original length octets and contents, including nested value order.
fn signed_attributes_hash(signer: AnyRef<'_>) -> Result<Option<[u8; 32]>, Error> {
    let mut fields = decoded(SliceReader::new(signer.value()))?;
    read_field(&mut fields, Tag::Integer)?;
    let sid = decoded(AnyRef::decode(&mut fields))?;
    if sid.tag() != Tag::Sequence && sid.tag() != der::TagNumber::N0.context_specific(false) {
        return Err(invalid("Invalid SignerInfo identifier"));
    }
    read_field(&mut fields, Tag::Sequence)?; // digestAlgorithm
    let hash = if fields.peek_byte() == Some(0xa0) {
        let encoded = decoded(fields.tlv_bytes())?;
        let (_, length_and_contents) = encoded
            .split_first()
            .ok_or_else(|| invalid("Empty signedAttrs"))?;
        let mut hash = SHA256::new();
        hash.write(&[0x31]);
        hash.write(length_and_contents);
        Some(hash.finish())
    } else {
        None
    };
    read_field(&mut fields, Tag::Sequence)?; // signatureAlgorithm
    read_field(&mut fields, Tag::OctetString)?; // signature
    if !fields.is_finished() {
        read_field(&mut fields, der::TagNumber::N1.context_specific(true))?; // unsignedAttrs
    }
    decoded(fields.finish(()))?;
    Ok(hash)
}

struct EmbeddedSigner {
    info: SignerInfo,
    signed_hash: Option<[u8; 32]>,
}

// ContentInfo retains the original SignedData bytes in its ANY field. Decode each
// SignerInfo from the very same record whose signedAttrs are hashed. The typed
// CMS decoder can reorder both sets. Each original TLV supplies one signer/hash pair.
fn embedded_signers(
    content: &ContentInfo,
    signer_count: usize,
) -> Result<Vec<EmbeddedSigner>, Error> {
    let mut fields = decoded(SliceReader::new(content.content.value()))?;
    read_field(&mut fields, Tag::Integer)?;
    read_field(&mut fields, Tag::Set)?; // digestAlgorithms
    read_field(&mut fields, Tag::Sequence)?; // encapContentInfo
    if fields.peek_byte() == Some(0xa0) {
        read_field(&mut fields, der::TagNumber::N0.context_specific(true))?; // certificates
    }
    if fields.peek_byte() == Some(0xa1) {
        read_field(&mut fields, der::TagNumber::N1.context_specific(true))?; // crls
    }
    let set = read_field(&mut fields, Tag::Set)?;
    decoded(fields.finish(()))?;
    let mut records = decoded(SliceReader::new(set.value()))?;
    let mut result = Vec::with_capacity(signer_count);
    while !records.is_finished() {
        if result.len() == signer_count {
            return Err(invalid("Unexpected or duplicate SignerInfo"));
        }
        let record = read_field(&mut records, Tag::Sequence)?;
        let info: SignerInfo = decoded(record.decode_as())?;
        let signed_hash = signed_attributes_hash(record)?;
        if signed_hash.is_some() != info.signed_attrs.is_some() {
            return Err(invalid("Inconsistent signedAttrs"));
        }
        result.push(EmbeddedSigner { info, signed_hash });
    }
    if result.len() != signer_count {
        return Err(invalid("Missing SignerInfo"));
    }
    Ok(result)
}

fn default_parameters(alg: &AlgorithmIdentifierOwned) -> bool {
    alg.parameters
        .as_ref()
        .is_none_or(|p| p.tag() == Tag::Null && p.value().is_empty())
}

fn sha256_algorithm(alg: &AlgorithmIdentifierOwned) -> bool {
    alg.oid == SHA256_OID && default_parameters(alg)
}

// Authenticate the DigestInfo inside SpcIndirectDataContent. Under Authenticode's
// PKCS#7 convention the signed message digest covers its SEQUENCE contents.
fn check_image_digest(body: &[u8], hash: &[u8]) -> Result<(), Error> {
    let mut outer = decoded(SliceReader::new(body))?;
    let image = decoded(AnyRef::decode(&mut outer))?;
    let digest = decoded(AnyRef::decode(&mut outer))?;
    decoded(outer.finish(()))?;
    if image.tag() != Tag::Sequence || digest.tag() != Tag::Sequence {
        return Err(invalid("Invalid Authenticode image data"));
    }
    let mut fields = decoded(SliceReader::new(image.value()))?;
    if decoded(ObjectIdentifier::decode(&mut fields))? != PE_IMAGE {
        return Err(invalid("Expected PE image data"));
    }
    if !fields.is_finished() {
        let value = decoded(AnyRef::decode(&mut fields))?;
        if value.tag() != Tag::Sequence {
            return Err(invalid("Unsupported PE image data"));
        }
    }
    decoded(fields.finish(()))?;
    let mut info = decoded(SliceReader::new(digest.value()))?;
    let algorithm = decoded(AlgorithmIdentifierOwned::decode(&mut info))?;
    let value = decoded(AnyRef::decode(&mut info))?;
    decoded(info.finish(()))?;
    if !sha256_algorithm(&algorithm) || value.tag() != Tag::OctetString || value.value() != hash {
        return Err(invalid("PE image digest mismatch or unsupported algorithm"));
    }
    Ok(())
}

/// Return the leaf certificate fingerprints for valid embedded signatures.
/// The caller supplies publisher authorization. Chain validation and countersignatures
/// are outside this API.
pub fn verify_authenticode_signatures<T: AsRef<Path>>(
    path: T,
) -> Result<Vec<ValidSignature>, Error> {
    verify_authenticode_file(&mut File::open(path)?)
}

/// Require a valid embedded signature by an explicitly authorized leaf certificate.
/// Each pin is a SHA-256 digest of the DER-encoded certificate.
pub fn verify_pinned_authenticode_file(file: &mut File, pins: &[[u8; 32]]) -> Result<(), Error> {
    if pins.is_empty() {
        return Err(invalid("No trusted PE publisher certificates configured"));
    }
    let signatures = verify_authenticode_file(file)?;
    if signatures
        .iter()
        .any(|s| pins.contains(&s.signer_sha256_fingerprint))
    {
        return Ok(());
    }
    Err(invalid(
        "No verified PE signature from an authorized publisher",
    ))
}

/// Verify the bytes of an already open PE file.
pub fn verify_authenticode_file(file: &mut File) -> Result<Vec<ValidSignature>, Error> {
    file.rewind()?;
    let pe = PEFile::parse_from(file)?;
    let envelope = read_content_info(file, &pe)?;
    let signed: SignedData = decoded(envelope.content.decode_as())?;
    if signed.encap_content_info.econtent_type != INDIRECT_DATA
        || signed.digest_algorithms.len() != 1
        || !signed
            .digest_algorithms
            .get(0)
            .is_some_and(sha256_algorithm)
    {
        return Err(invalid("Unsupported Authenticode content or digest"));
    }
    let content = signed
        .encap_content_info
        .econtent
        .ok_or_else(|| invalid("Missing Authenticode content"))?;
    if content.tag() != Tag::Sequence {
        return Err(invalid("Expected Authenticode content sequence"));
    }
    let mut hasher = Hasher::SHA256(SHA256::new());
    load_authenticode_hash(file, &pe, &mut hasher)?;
    check_image_digest(content.value(), hasher.finish().as_ref())?;
    let body_digest = SHA256::new().hash(content.value());
    let certificates = signed
        .certificates
        .ok_or_else(|| invalid("Missing Authenticode certificates"))?;
    if signed.signer_infos.0.is_empty()
        || signed.signer_infos.0.len() > 8
        || certificates.0.len() > 32
    {
        return Err(invalid("Invalid Authenticode signer or certificate count"));
    }
    let mut out = Vec::new();
    for signer in embedded_signers(&envelope, signed.signer_infos.0.len())? {
        let info = signer.info;
        if !sha256_algorithm(&info.digest_alg) || !default_parameters(&info.signature_algorithm) {
            continue;
        }
        let attrs = info
            .signed_attrs
            .as_ref()
            .ok_or_else(|| invalid("Missing authenticated attributes"))?;
        let mut content_type = false;
        let mut digest = false;
        for a in attrs.iter() {
            if a.oid == CONTENT_TYPE || a.oid == MESSAGE_DIGEST {
                let value = a
                    .values
                    .get(0)
                    .ok_or_else(|| invalid("Missing signed attribute value"))?;
                if a.values.len() != 1 {
                    return Err(invalid("Ambiguous signed attribute"));
                }
                if a.oid == CONTENT_TYPE {
                    if content_type
                        || decoded(value.decode_as::<ObjectIdentifier>())? != INDIRECT_DATA
                    {
                        return Err(invalid("Invalid signed content type"));
                    }
                    content_type = true;
                } else {
                    if digest || value.tag() != Tag::OctetString || value.value() != body_digest {
                        return Err(invalid("Invalid signed Authenticode content digest"));
                    }
                    digest = true;
                }
            }
        }
        if !content_type || !digest {
            return Err(invalid("Missing signed content type or digest"));
        }
        let signed_hash = signer
            .signed_hash
            .ok_or_else(|| invalid("Missing original signedAttrs"))?;
        let cert = certificates
            .0
            .iter()
            .find_map(|choice| {
                let CertificateChoices::Certificate(cert) = choice else {
                    return None;
                };
                let matches = match &info.sid {
                    SignerIdentifier::IssuerAndSerialNumber(s) => {
                        s.serial_number == cert.tbs_certificate.serial_number
                            && s.issuer == cert.tbs_certificate.issuer
                    }
                    SignerIdentifier::SubjectKeyIdentifier(s) => {
                        cert.tbs_certificate.extensions.iter().flatten().any(|ext| {
                            ext.extn_id.as_bytes() == hex!("551D0E")
                                && der::asn1::OctetStringRef::from_der(ext.extn_value.as_bytes())
                                    .is_ok_and(|v| v.as_bytes() == s.0.as_bytes())
                        })
                    }
                };
                matches.then_some(cert)
            })
            .ok_or_else(|| invalid("Missing Authenticode signer certificate"))?;
        let key = &cert.tbs_certificate.subject_public_key_info;
        let sig_oid = info.signature_algorithm.oid;
        let verified = if key.algorithm.oid == RSA && (sig_oid == RSA || sig_oid == RSA_SHA256) {
            if !default_parameters(&key.algorithm)
                || key.subject_public_key.raw_bytes().len() > 2048
            {
                continue;
            }
            let key = rsa::RsaPublicKey::from_public_key_der(&decoded(key.to_der())?)
                .map_err(|_| invalid("Invalid RSA Authenticode key"))?;
            key.size() >= 256
                && key.size() <= 1024
                && key
                    .verify(
                        Pkcs1v15Sign::new::<rsa::sha2::Sha256>(),
                        &signed_hash,
                        info.signature.as_bytes(),
                    )
                    .is_ok()
        } else if key.algorithm.oid == EC && (sig_oid == EC || sig_oid == EC_SHA256) {
            let params = key
                .algorithm
                .parameters
                .as_ref()
                .ok_or_else(|| invalid("Missing EC curve"))?;
            if decoded(params.decode_as::<ObjectIdentifier>())? != P384 {
                continue;
            }
            let point = key
                .subject_public_key
                .as_bytes()
                .ok_or_else(|| invalid("Invalid EC key"))?;
            let key = p384::ecdsa::VerifyingKey::from_sec1_bytes(point)
                .map_err(|_| invalid("Invalid P-384 key"))?;
            let signature = p384::ecdsa::Signature::from_der(info.signature.as_bytes())
                .map_err(|_| invalid("Invalid ECDSA signature"))?;
            key.verify_prehash(&signed_hash, &signature).is_ok()
        } else {
            false
        };
        if verified {
            let bytes = decoded(cert.to_der())?;
            out.push(ValidSignature {
                signer_sha1_fingerprint: SHA1::new().hash(&bytes),
                signer_sha256_fingerprint: SHA256::new().hash(&bytes),
            });
        }
    }
    Ok(out)
}

#[derive(Clone, Eq, PartialEq)]
pub struct ValidSignature {
    pub signer_sha1_fingerprint: [u8; 20],
    pub signer_sha256_fingerprint: [u8; 32],
}
impl Debug for ValidSignature {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ValidSignature")
            .field(
                "signer_sha1_fingerprint",
                &hex::to_hex_str_upper(&self.signer_sha1_fingerprint),
            )
            .field(
                "signer_sha256_fingerprint",
                &hex::to_hex_str_upper(&self.signer_sha256_fingerprint),
            )
            .finish()
    }
}

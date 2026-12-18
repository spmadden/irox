# Authenticode signed attribute order fixtures

These three data-only PE32+ images share one image digest, two disposable RSA-2048
publisher certificates, and two RSA PKCS#1 v1.5 SHA-256 signatures. They contain
four attributes per signer. B precedes A in the encoded signer set. B signed
DER-sorted attributes. A signed the exact attributes in a different order.

| Fixture | Bytes changed after signing | Valid publisher pins |
| --- | --- | --- |
| `wire-signed.bin` | Original | A, B |
| `a-reordered.bin` | Sorted A's attributes | B |
| `b-reordered.bin` | Reordered B's attributes | A |

To reproduce the independent OpenSSL check, extract the following byte ranges
with zero-based offsets. The fields have identical extents in all three images.
Replace the first byte of each extracted signed-attributes field with `31` hex
(the SET tag), preserving its length octets and content. Extract each
certificate's public key with `openssl x509 -inform DER -in cert.der -pubkey -noout`,
then run `openssl dgst -sha256 -verify public.pem -signature sig.bin attrs.bin`.
The tests use the SHA-256 fingerprint of the corresponding DER certificate.

| Signer | Certificate offset / length | Signed attributes offset / length | RSA signature offset / length |
| --- | --- | --- | --- |
| A | 1173 / 788 | 3338 / 186 | 3543 / 256 |
| B | 1961 / 788 | 2815 / 186 | 3020 / 256 |

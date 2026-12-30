//! Private digest primitive shared by future verified credential readers.
//! Maintained SHA-256, exact UTF-8 bytes, no normalization, logging or storage.
use sha2::{Digest, Sha256};

pub(crate) fn credential_digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_standard_sha256_bytes() {
        // Public standard hash test vector, never a credential.
        assert_eq!(
            credential_digest("abc"),
            [
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
                0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
                0xf2, 0x00, 0x15, 0xad
            ]
        );
        assert_ne!(credential_digest("abc"), credential_digest("abc "));
    }
}

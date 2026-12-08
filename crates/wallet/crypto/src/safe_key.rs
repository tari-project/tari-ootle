//   Copyright 2026 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::fmt;

use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SafeAeadKey<const N: usize>(Box<[u8; N]>);

impl<const N: usize> fmt::Debug for SafeAeadKey<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SafeAeadKey(<redacted>)")
    }
}

impl<const N: usize> AsRef<[u8]> for SafeAeadKey<N> {
    fn as_ref(&self) -> &[u8] {
        &self.0[..]
    }
}

impl<const N: usize> AsMut<[u8]> for SafeAeadKey<N> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0[..]
    }
}

impl<const N: usize> Default for SafeAeadKey<N> {
    fn default() -> Self {
        Self(Box::new([0u8; N]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_secret_key_bytes() {
        let mut key = SafeAeadKey::<32>::default();
        key.as_mut().fill(0xAB);

        let rendered = format!("{key:?}");
        assert_eq!(rendered, "SafeAeadKey(<redacted>)");
        assert!(!rendered.contains("171"));
    }
}

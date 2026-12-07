//! Hash the exact bytes copied, using the workspace's already locked SHA-256
//! implementation. A missing historical digest is never replaced with this hash.

use std::io::{self, Read, Write};

use prismlab_application::ContentDigest;
use ring::digest::{Context, Digest, SHA256};

fn encoded(digest: Digest) -> ContentDigest {
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(digest.as_ref());
    ContentDigest::from_sha256(bytes)
}

pub(crate) fn digest(bytes: &[u8]) -> ContentDigest {
    encoded(ring::digest::digest(&SHA256, bytes))
}

struct DigestReader<R> {
    source: R,
    context: Context,
}

impl<R: Read> Read for DigestReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.source.read(buffer)?;
        self.context.update(&buffer[..read]);
        Ok(read)
    }
}

pub(crate) fn copy<R: Read, W: Write>(
    source: &mut R,
    target: &mut W,
) -> io::Result<(u64, ContentDigest)> {
    let mut source = DigestReader {
        source,
        context: Context::new(&SHA256),
    };
    let length = io::copy(&mut source, target)?;
    Ok((length, encoded(source.context.finish())))
}

pub(crate) fn verify(
    expected: Option<&ContentDigest>,
    actual: &ContentDigest,
) -> Result<(), crate::CollaborationError> {
    if expected.is_some_and(|expected| expected != actual) {
        Err(crate::CollaborationError::MaterialSourceChanged)
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/material_integrity.rs"]
mod tests;

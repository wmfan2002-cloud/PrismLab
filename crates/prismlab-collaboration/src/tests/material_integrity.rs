use super::*;

#[test]
fn evidence_copy_failure_never_returns_a_successful_digest() {
    struct FailingRead(bool);
    impl Read for FailingRead {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.0 {
                return Err(io::Error::other("synthetic read failure"));
            }
            self.0 = true;
            buffer[0] = b'x';
            Ok(1)
        }
    }
    struct FailingWrite(bool);
    impl Write for FailingWrite {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0 {
                return Err(io::Error::other("synthetic write failure"));
            }
            self.0 = true;
            Ok(bytes.len().min(1))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut output = Vec::new();
    assert!(copy(&mut FailingRead(false), &mut output).is_err());
    assert_eq!(output, b"x");
    assert!(copy(&mut b"abcdef".as_slice(), &mut FailingWrite(false)).is_err());
}

#[test]
fn evidence_streaming_hash_matches_exact_copied_bytes_and_known_vector() {
    assert_eq!(
        digest(b"abc").as_str(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let data = "\u{feff}中文\r\n🧪".repeat(20_000).into_bytes();
    let mut output = Vec::new();
    let (length, copied) = copy(&mut data.as_slice(), &mut output).unwrap();
    assert_eq!(length, data.len() as u64);
    assert_eq!(output, data);
    assert_eq!(copied, digest(&data));
    assert!(verify(Some(&copied), &digest(b"different")).is_err());
    assert!(verify(None, &copied).is_ok());
}

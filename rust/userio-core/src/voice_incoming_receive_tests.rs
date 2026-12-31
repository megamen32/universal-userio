use super::*;
use std::io::{self, BufReader, Cursor, Read};

#[test]
fn reads_one_physical_line_with_fragmentation_and_keeps_following_bytes() {
    let source = b"first\r\nsecond\n";
    for capacity in [1, 2, 7, 16] {
        let mut reader = BufReader::with_capacity(capacity, Cursor::new(source));
        assert_eq!(
            read_incoming_frame(&mut reader),
            Ok(IncomingFrame {
                bytes: b"first\r\n".to_vec(),
                end: FrameEnd::Newline
            })
        );
        assert_eq!(
            read_incoming_frame(&mut reader),
            Ok(IncomingFrame {
                bytes: b"second\n".to_vec(),
                end: FrameEnd::Newline
            })
        );
        assert_eq!(
            read_incoming_frame(&mut reader),
            Ok(IncomingFrame {
                bytes: vec![],
                end: FrameEnd::Eof
            })
        );
    }
}

#[test]
fn exact_bound_allows_newline_or_eof_but_refuses_an_extra_payload_byte() {
    let payload = vec![b'x'; MAX_LINE];
    for capacity in [1, 8192, MAX_LINE + 2] {
        let mut newline = payload.clone();
        newline.push(b'\n');
        assert_eq!(
            read_incoming_frame(&mut BufReader::with_capacity(
                capacity,
                Cursor::new(&newline)
            )),
            Ok(IncomingFrame {
                bytes: newline.clone(),
                end: FrameEnd::Newline
            })
        );
        assert_eq!(
            read_incoming_frame(&mut BufReader::with_capacity(
                capacity,
                Cursor::new(&payload)
            )),
            Ok(IncomingFrame {
                bytes: payload.clone(),
                end: FrameEnd::Eof
            })
        );
        let mut oversized = payload.clone();
        oversized.extend_from_slice(b"x\n");
        assert_eq!(
            read_incoming_frame(&mut BufReader::with_capacity(
                capacity,
                Cursor::new(&oversized)
            )),
            Err(FrameReadError::TooLarge)
        );
        oversized.pop();
        assert_eq!(
            read_incoming_frame(&mut BufReader::with_capacity(
                capacity,
                Cursor::new(&oversized)
            )),
            Err(FrameReadError::TooLarge)
        );
    }
}

struct FailingRead {
    first: Option<&'static [u8]>,
}
impl Read for FailingRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(first) = self.first.take() {
            buf[..first.len()].copy_from_slice(first);
            return Ok(first.len());
        }
        Err(io::Error::from(io::ErrorKind::ConnectionReset))
    }
}

#[test]
fn io_failure_does_not_turn_partial_bytes_into_an_eof_frame() {
    let source = FailingRead {
        first: Some(b"partial"),
    };
    assert_eq!(
        read_incoming_frame(&mut BufReader::with_capacity(16, source)),
        Err(FrameReadError::Io)
    );
}

struct InterruptedOnce {
    interrupted: bool,
    remaining: Cursor<&'static [u8]>,
}
impl Read for InterruptedOnce {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.interrupted {
            self.interrupted = true;
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        self.remaining.read(buf)
    }
}

#[test]
fn an_interrupted_read_is_retried_without_duplication() {
    let source = InterruptedOnce {
        interrupted: false,
        remaining: Cursor::new(b"ok\n"),
    };
    assert_eq!(
        read_incoming_frame(&mut BufReader::new(source)),
        Ok(IncomingFrame {
            bytes: b"ok\n".to_vec(),
            end: FrameEnd::Newline
        })
    );
}

//! Reading and writing the pipes the Clipboard portal hands over, with a deadline, so an app
//! that never sends or never reads can't hold the clipboard thread.

use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// Reads `fd` to its end, failing past `limit` bytes or once `timeout` has passed.
///
/// # Errors
/// [`io::ErrorKind::TimedOut`] past the deadline, [`io::ErrorKind::InvalidData`] past the
/// limit, or the pipe's own error.
pub fn read_all(fd: OwnedFd, limit: usize, timeout: Duration) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    rustix::io::ioctl_fionbio(&fd, true)?;
    let mut file = File::from(fd);
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(n) => {
                if bytes.len() + n > limit {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("the clipboard holds more than {limit} bytes"),
                    ));
                }
                bytes.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                wait(&file, PollFlags::IN, deadline)?;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Writes all of `bytes` to `fd` and closes it, failing once `timeout` has passed.
///
/// # Errors
/// [`io::ErrorKind::TimedOut`] past the deadline, or the pipe's own error, such as
/// [`io::ErrorKind::BrokenPipe`] when the reader went away.
pub fn write_all(fd: OwnedFd, mut bytes: &[u8], timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    rustix::io::ioctl_fionbio(&fd, true)?;
    let mut file = File::from(fd);
    while !bytes.is_empty() {
        match file.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                wait(&file, PollFlags::OUT, deadline)?;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Waits until `fd` is ready for `flags`, or fails once `deadline` has passed.
fn wait(fd: &impl AsFd, flags: PollFlags, deadline: Instant) -> io::Result<()> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the other app took too long",
            ));
        }
        let timeout = Timespec {
            tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(left.subsec_nanos()),
        };
        let mut fds = [PollFd::new(fd, flags)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => {}
            Ok(_) => return Ok(()),
            Err(errno) => return Err(errno.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::thread;

    use super::*;

    const SHORT: Duration = Duration::from_millis(50);
    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn reads_what_the_writer_sends_until_it_closes() {
        let (reader, mut writer) = io::pipe().expect("pipe");
        let sender = thread::spawn(move || {
            writer.write_all(b"hello ").expect("writes");
            thread::sleep(Duration::from_millis(10));
            writer.write_all(b"world").expect("writes");
        });
        let bytes = read_all(reader.into(), 1024, LONG).expect("reads");
        sender.join().expect("sender");
        assert_eq!(bytes, b"hello world");
    }

    #[test]
    fn reading_more_than_the_limit_fails() {
        let (reader, mut writer) = io::pipe().expect("pipe");
        writer.write_all(&[7; 100]).expect("writes");
        drop(writer);
        let error = read_all(reader.into(), 99, LONG).expect_err("too big");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_writer_that_never_closes_times_out() {
        let (reader, _writer) = io::pipe().expect("pipe");
        let error = read_all(reader.into(), 1024, SHORT).expect_err("times out");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn writes_more_than_a_pipe_buffer_to_a_slow_reader() {
        let (mut reader, writer) = io::pipe().expect("pipe");
        let data: Vec<u8> = (0..1_000_000_u32).map(|i| (i % 251) as u8).collect();
        let expected = data.clone();
        let receiver = thread::spawn(move || {
            let mut got = Vec::new();
            reader.read_to_end(&mut got).expect("reads");
            got
        });
        write_all(writer.into(), &data, LONG).expect("writes");
        assert_eq!(receiver.join().expect("receiver"), expected);
    }

    #[test]
    fn a_reader_that_never_reads_times_out() {
        let (_reader, writer) = io::pipe().expect("pipe");
        let error = write_all(writer.into(), &[0; 1_000_000], SHORT).expect_err("times out");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn a_reader_that_went_away_is_a_broken_pipe() {
        let (reader, writer) = io::pipe().expect("pipe");
        drop(reader);
        let error = write_all(writer.into(), b"x", LONG).expect_err("broken");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
}

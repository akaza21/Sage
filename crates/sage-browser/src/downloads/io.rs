use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug)]
pub struct Deadline(Instant);

impl Deadline {
    pub fn after(duration: Duration) -> Self {
        Self(Instant::now() + duration)
    }

    pub fn check(self) -> io::Result<()> {
        if Instant::now() >= self.0 {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "download destination I/O timed out",
            ))
        } else {
            Ok(())
        }
    }
}

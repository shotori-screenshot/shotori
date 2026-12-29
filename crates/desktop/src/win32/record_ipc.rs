//! A session-local event elects the recorder atomically. Only the owner keeps
//! the handle after a stop request, so its release also acknowledges export.
use crate::record::stop::COMMAND;
use anyhow::{Result, ensure};
use platform::ipc::{Channel, Listener, Stream};
use std::{
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, System::Threading::*};

#[cfg(test)]
const NAME: *const u16 = windows_sys::w!("Local\\Shotori.Record.Stop.test");
#[cfg(not(test))]
const NAME: *const u16 = windows_sys::w!("Local\\Shotori.Record.Stop.v1");
struct Owner(OwnedHandle);
struct Peer(Option<OwnedHandle>, Duration);

fn existing() -> io::Result<Option<OwnedHandle>> {
    unsafe {
        let handle = OpenEventW(EVENT_MODIFY_STATE, 0, NAME);
        if !handle.is_null() {
            return Ok(Some(OwnedHandle::from_raw_handle(handle)));
        }
        if GetLastError() == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        Err(io::Error::last_os_error())
    }
}

pub(super) fn connect(timeout: Duration) -> Result<Option<Box<dyn Stream>>> {
    Ok(existing()?.map(|h| Box::new(Peer(Some(h), timeout)) as Box<dyn Stream>))
}

pub(super) fn bind(timeout: Duration) -> Result<Channel> {
    unsafe {
        let raw = CreateEventW(std::ptr::null(), 0, 0, NAME);
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let peer = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(raw);
        Ok(if peer {
            Channel::Peer(Box::new(Peer(Some(handle), timeout)))
        } else {
            Channel::Owner(Box::new(Owner(handle)))
        })
    }
}

impl Listener for Owner {
    fn try_accept(&self) -> Result<Option<Box<dyn Stream>>> {
        let status = unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) };
        ensure!(
            status != WAIT_FAILED,
            "record event wait failed: {}",
            io::Error::last_os_error()
        );
        Ok((status == WAIT_OBJECT_0)
            .then(|| Box::new(io::Cursor::new(COMMAND.to_vec())) as Box<dyn Stream>))
    }

    fn try_accept_nonblocking(&self) -> Result<Option<Box<dyn Stream>>> {
        // A signalled event supplies the entire command in memory.
        self.try_accept()
    }
}
impl Write for Peer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes != COMMAND {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let handle = self.0.take().ok_or(io::ErrorKind::BrokenPipe)?;
        if unsafe { SetEvent(handle.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Read for Peer {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        let start = Instant::now();
        while existing()?.is_some() {
            if start.elapsed() >= self.1 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_waits_for_owner_and_releases_the_session() -> Result<()> {
        let timeout = Duration::ZERO;
        assert!(connect(timeout)?.is_none());
        let Channel::Owner(owner) = bind(timeout)? else {
            panic!("missing owner")
        };
        let Channel::Peer(mut peer) = bind(timeout)? else {
            panic!("second owner")
        };
        assert!(peer.write_all(b"unexpected").is_err());
        assert!(owner.try_accept()?.is_none());
        peer.write_all(b"stop\n")?;
        let mut command = [0; 5];
        owner.try_accept()?.unwrap().read_exact(&mut command)?;
        assert_eq!(&command, b"stop\n");
        assert!(owner.try_accept()?.is_none());
        assert_eq!(
            peer.read(&mut command).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        drop(owner);
        assert_eq!(peer.read(&mut command)?, 0);
        assert!(connect(timeout)?.is_none());
        Ok(())
    }
}

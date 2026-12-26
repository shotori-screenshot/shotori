//! A launcher can request the next capture without owning any pixels.
//! Keep the endpoint through editing and export, but arm only a visible strip.
use super::Action;
use anyhow::{Result, ensure};
use async_channel::{Receiver, Sender, WeakSender};
use platform::{
    driver::Platform,
    ipc::{Channel, Listener, Stream},
};
use std::{thread, time::Duration};

const CHANNEL: &str = "collage";
const NEXT: &[u8; 8] = b"SHTRNXT1";
const TIMEOUT: Duration = Duration::from_millis(500);
const IDLE: Duration = Duration::from_millis(20);

/// A shortcut uses the current draft. Explicit CLI selections and tools
/// have their own setup that a plain Capture next would silently discard.
pub fn forward_capture(args: &cli::GuiArgs) -> Result<bool> {
    if args.target().is_some() || args.tool.is_some() || args.delay != 0. {
        return Ok(false);
    }
    let mut peer = match desktop::backend().connect(CHANNEL, TIMEOUT) {
        Ok(Some(peer)) => peer,
        Ok(None) => return Ok(false),
        Err(error) => {
            // An unavailable runtime directory also prevents a strip from
            // binding. Keep ordinary captures usable in that environment.
            eprintln!("[shotori] collage lookup unavailable: {error:#}");
            return Ok(false);
        }
    };
    peer.write_all(NEXT)?;
    let mut ack = [0];
    peer.read_exact(&mut ack)?;
    // Busy also consumes the shortcut. Falling through here would freeze
    // an active editor, possibly including the draft's own controls.
    ensure!(matches!(ack, [0] | [1]), "invalid collage acknowledgement");
    Ok(true)
}

pub(super) struct Shortcut {
    mounted: Sender<WeakSender<Action>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Shortcut {
    pub(super) fn start() -> Result<Option<Self>> {
        let Channel::Owner(listener) = desktop::backend().connect_or_bind(CHANNEL, TIMEOUT)? else {
            // An explicit capture in a second process can still own its
            // own local draft, but cannot steal the first draft's shortcut.
            return Ok(None);
        };
        let (mounted, rx) = async_channel::bounded(1);
        let thread = thread::Builder::new()
            .name("collage-shortcut".into())
            .spawn(move || listen(listener.as_ref(), rx))?;
        Ok(Some(Self {
            mounted,
            thread: Some(thread),
        }))
    }

    pub(super) fn arm(&self, target: WeakSender<Action>) {
        if self.mounted.force_send(target).is_err() {
            eprintln!("[shotori] collage shortcut listener stopped");
        }
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        // A pin may keep this process running after delivery. Release the
        // listener with the collection, including its socket and lock.
        self.mounted.close();
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            if thread.join().is_err() {
                eprintln!("[shotori] collage shortcut listener failed");
            }
        }
    }
}

fn listen(listener: &dyn Listener, mounted: Receiver<WeakSender<Action>>) {
    while !mounted.is_closed() {
        match listener.try_accept() {
            Ok(Some(mut peer)) => {
                if let Err(error) = receive(peer.as_mut(), &mounted) {
                    eprintln!("[shotori] collage shortcut: {error:#}");
                }
            }
            Ok(None) => thread::park_timeout(IDLE),
            Err(error) => {
                eprintln!("[shotori] collage listener: {error:#}");
                break;
            }
        }
    }
}

fn receive(peer: &mut dyn Stream, mounted: &Receiver<WeakSender<Action>>) -> Result<()> {
    let mut command = [0; NEXT.len()];
    peer.read_exact(&mut command)?;
    ensure!(&command == NEXT, "unknown collage command");
    // Consume the route once. Consecutive launchers cannot queue extra
    // rounds. A weak sender dies when its own GTK surface goes away.
    let queued = mounted
        .try_recv()
        .ok()
        .and_then(|route| route.upgrade())
        .is_some_and(|tx| tx.try_send(Action::Next).is_ok());
    peer.write_all(&[u8::from(queued)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn targeted_delayed_and_prearmed_captures_bypass_shortcut_discovery() -> Result<()> {
        for args in [
            cli::GuiArgs {
                full: true,
                ..Default::default()
            },
            cli::GuiArgs {
                delay: 0.2,
                ..Default::default()
            },
            cli::GuiArgs {
                tool: Some(cli::ToolArg::Pencil),
                ..Default::default()
            },
        ] {
            assert!(!forward_capture(&args)?);
        }
        Ok(())
    }

    #[test]
    fn shortcuts_are_consumed_once_and_never_cross_rounds() -> Result<()> {
        let (mounted, rx) = async_channel::bounded(1);
        let request = || -> Result<u8> {
            let mut peer = Cursor::new(NEXT.to_vec());
            receive(&mut peer, &rx)?;
            Ok(peer.into_inner()[NEXT.len()])
        };
        let (tx, actions) = async_channel::unbounded();
        mounted.try_send(tx.downgrade())?;
        assert!(receive(&mut Cursor::new(*b"bad data"), &rx).is_err());
        assert!(receive(&mut Cursor::new(vec![0]), &rx).is_err());
        assert_eq!(request()?, 1);
        assert_eq!(request()?, 0);
        assert!(matches!(actions.try_recv(), Ok(Action::Next)));
        assert!(actions.is_empty());
        mounted.try_send(tx.downgrade())?;
        drop(actions);
        assert_eq!(request()?, 0);
        let (new, fresh) = async_channel::unbounded();
        mounted.try_send(new.downgrade())?;
        assert!(fresh.is_empty());
        assert_eq!(request()?, 1);
        assert!(matches!(fresh.try_recv(), Ok(Action::Next)));
        Ok(())
    }
}

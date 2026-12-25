//! Start the console executable without creating a console over the capture.
#![windows_subsystem = "windows"]

use std::os::windows::process::CommandExt;
use std::{env, io, process::Command};

fn main() -> io::Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let executable = env::current_exe()?.with_file_name("shotori.exe");
    Command::new(executable)
        .args(env::args_os().skip(1))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

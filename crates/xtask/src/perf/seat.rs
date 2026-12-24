//! Never inherit the live display or user configuration in a benchmark.
use super::{checked, output, sleep};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::FileTypeExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

pub struct Process(Child);
impl Process {
    pub fn start(cmd: &mut Command, log: &Path) -> Result<Self> {
        let file = fs::File::create(log)?;
        Ok(Self(cmd.stdout(file.try_clone()?).stderr(file).spawn()?))
    }
    pub fn alive(&mut self) -> Result<()> {
        if let Some(status) = self.0.try_wait()? {
            anyhow::bail!("Process {} exited: {status}", self.id());
        }
        Ok(())
    }
    pub fn id(&self) -> u32 {
        self.0.id()
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if let Some(pid) = rustix::process::Pid::from_raw(self.id() as i32)
            && matches!(self.0.try_wait(), Ok(None))
        {
            if let Err(err) = rustix::process::kill_process(pid, rustix::process::Signal::TERM) {
                eprintln!("Cannot terminate child: {err}");
            }
            for _ in 0..30 {
                if matches!(self.0.try_wait(), Ok(Some(_))) {
                    return;
                }
                sleep(100);
            }
            drop(self.0.kill());
            drop(self.0.wait());
        }
    }
}
pub struct Seat {
    pub root: PathBuf,
    keeper: Process,
    pub sway: Process,
}
pub struct Mode<'a> {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub device: &'a Path,
    pub sway: &'a Path,
    pub preload: Option<PathBuf>,
    pub background: &'a str,
    pub vptr: &'a Path,
}
fn isolated(root: &Path, program: &Path) -> Result<Command> {
    let mut cmd = Command::new(program);
    cmd.current_dir(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").context("Missing PATH")?)
        .env("LANG", "C.UTF-8")
        .env("HOME", root)
        .env("XDG_RUNTIME_DIR", root)
        .env("GDK_BACKEND", "wayland");
    for key in ["config", "cache", "data", "state"] {
        cmd.env(format!("XDG_{}_HOME", key.to_uppercase()), root.join(key));
    }
    Ok(cmd)
}
impl Seat {
    pub fn start(root: &Path, m: Mode<'_>) -> Result<Self> {
        let (w, h, s) = (m.width * m.scale, m.height * m.scale, m.scale);
        let conf = root.join("sway.conf");
        fs::write(
            &conf,
            format!(
                "output HEADLESS-1 mode --custom {w}x{h}@120Hz scale {s}\noutput HEADLESS-1 bg {}\ndefault_border none\n",
                m.background
            ),
        )?;
        let mut cmd = isolated(root, m.sway)?;
        cmd.arg("-c")
            .arg(conf)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_HEADLESS_OUTPUTS", "1")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("WLR_RENDERER", "vulkan")
            .env("WLR_RENDER_DRM_DEVICE", m.device);
        if let Some(lib) = m.preload {
            cmd.env("LD_PRELOAD", lib);
        }
        let mut sway = Process::start(&mut cmd, &root.join("sway.log"))?;
        sleep(1000);
        sway.alive()?;
        ensure!(
            root.join("wayland-1")
                .symlink_metadata()?
                .file_type()
                .is_socket(),
            "Private display unavailable"
        );
        let ipc = fs::read_dir(root)?
            .filter_map(|e| e.ok())
            .find(|e| {
                e.file_name().to_string_lossy().starts_with("sway-ipc")
                    && e.path().extension().is_some_and(|x| x == "sock")
            })
            .context("Missing Sway socket")?;
        let out = output(
            isolated(root, Path::new("timeout"))?
                .args(["5", "swaymsg", "-s"])
                .arg(ipc.path())
                .args(["-t", "get_outputs", "-r"]),
        )?;
        fs::write(root.join("outputs.json"), &out)?;
        let outputs: Vec<Value> = serde_json::from_str(&out)?;
        ensure!(
            outputs.len() == 1
                && outputs[0]["name"] == "HEADLESS-1"
                && outputs[0]["scale"].as_f64() == Some(s as f64)
                && outputs[0]["current_mode"] == json!({"width":w,"height":h,"refresh":120000}),
            "Unexpected output, see outputs.json"
        );
        let keeper = Process::start(
            isolated(root, m.vptr)?
                .env("WAYLAND_DISPLAY", "wayland-1")
                .arg("keep")
                .arg(m.width.to_string())
                .arg(m.height.to_string())
                .stdin(Stdio::piped()),
            &root.join("vptr.log"),
        )?;
        sleep(500);
        Ok(Self {
            root: root.into(),
            sway,
            keeper,
        })
    }
    pub fn command(&self, program: &Path) -> Result<Command> {
        let mut cmd = isolated(&self.root, program)?;
        cmd.env("WAYLAND_DISPLAY", "wayland-1");
        Ok(cmd)
    }
    pub fn send(&mut self, line: &str) -> Result<()> {
        self.sway.alive()?;
        self.keeper.alive()?;
        writeln!(
            self.keeper.0.stdin.as_mut().context("Missing vptr pipe")?,
            "{line}"
        )?;
        Ok(())
    }
    pub fn snap(&self, path: &Path, scale: &str) -> Result<()> {
        checked(
            self.command(Path::new("timeout"))?
                .args(["5", "grim", "-o", "HEADLESS-1", "-s", scale])
                .arg(path),
        )
    }
}

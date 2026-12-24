//! Single-leaf Finder layout for release hosts without interactive automation.
use anyhow::{Result, ensure};
use plist::{Dictionary, Value};
use std::path::PathBuf;
#[derive(clap::Args)]
pub struct Layout {
    mount: PathBuf,
    #[arg(long)]
    window_width: u32,
    #[arg(long)]
    window_height: u32,
    #[arg(long)]
    icon_size: u32,
    #[arg(long)]
    icon_y: u32,
    #[arg(long)]
    app_x: u32,
    #[arg(long)]
    apps_x: u32,
    #[arg(long,requires_all=["guide_x","guide_y"])]
    guide: Option<String>,
    #[arg(long, requires = "guide")]
    guide_x: Option<u32>,
    #[arg(long, requires = "guide")]
    guide_y: Option<u32>,
}

#[cfg(target_os = "macos")]
fn alias(root: &std::path::Path, background: &std::path::Path) -> Result<Vec<u8>> {
    use std::{
        ffi::{CString, c_char},
        ptr,
    };
    type Ref = [u8; 80];
    type Handle = *mut *mut u8;
    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn FSPathMakeRefWithOptions(
            path: *const c_char,
            options: u32,
            out: *mut Ref,
            is_dir: *mut u8,
        ) -> i32;
        fn FSNewAlias(from: *const Ref, to: *const Ref, out: *mut Handle) -> i32;
        fn GetHandleSize(handle: Handle) -> isize;
        fn DisposeHandle(handle: Handle);
    }
    fn reference(path: &std::path::Path) -> Result<Ref> {
        let path = CString::new(path.as_os_str().as_encoded_bytes())?;
        let mut reference = [0; 80];
        // Carbon writes one FSRef into the 80-byte buffer. The directory flag is optional.
        let status =
            unsafe { FSPathMakeRefWithOptions(path.as_ptr(), 2, &mut reference, ptr::null_mut()) };
        ensure!(
            status == 0,
            "FSPathMakeRefWithOptions failed for {path:?}: {status}"
        );
        Ok(reference)
    }
    let (from, to) = (reference(root)?, reference(background)?);
    let mut handle = ptr::null_mut();
    // Copy the owned alias before releasing Carbon's movable handle.
    unsafe {
        let status = FSNewAlias(&from, &to, &mut handle);
        ensure!(
            status == 0 && !handle.is_null(),
            "FSNewAlias failed: {status}"
        );
        let len = GetHandleSize(handle);
        let bytes = if len > 0 && !(*handle).is_null() {
            std::slice::from_raw_parts(*handle, len as usize).to_vec()
        } else {
            Vec::new()
        };
        DisposeHandle(handle);
        ensure!(!bytes.is_empty(), "Empty background alias");
        Ok(bytes)
    }
}

fn plist(fields: Dictionary) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Value::Dictionary(fields).to_writer_binary(&mut bytes)?;
    Ok(bytes)
}
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|n| n.to_be_bytes()).collect()
}

impl Layout {
    #[cfg(target_os = "macos")]
    pub fn write(self) -> Result<()> {
        let root = self.mount.canonicalize()?;
        for name in ["Applications", "Shotori.app"]
            .into_iter()
            .chain(self.guide.as_deref())
        {
            ensure!(root.join(name).exists(), "Missing layout file: {name}");
        }
        let background = root.join(".background/background.tiff");
        ensure!(background.is_file(), "Missing DMG background");
        std::fs::write(
            root.join(".DS_Store"),
            self.encode(alias(&root, &background)?)?,
        )?;
        Ok(())
    }

    fn encode(&self, alias: Vec<u8>) -> Result<Vec<u8>> {
        let mut window = Dictionary::new();
        for key in [
            "ContainerShowSidebar",
            "PreviewPaneVisibility",
            "ShowPathbar",
            "ShowSidebar",
            "ShowStatusBar",
            "ShowTabView",
            "ShowToolbar",
        ] {
            window.insert(key.into(), false.into());
        }
        window.insert("SidebarWidth".into(), 180.into());
        let bounds = format!(
            "{{{{100, 100}}, {{{}, {}}}}}",
            self.window_width,
            u64::from(self.window_height) + 28
        );
        window.insert("WindowBounds".into(), bounds.into());
        let view = [
            ("arrangeBy", "none".into()),
            ("backgroundColorBlue", 1.0.into()),
            ("backgroundColorGreen", 1.0.into()),
            ("backgroundColorRed", 1.0.into()),
            ("backgroundImageAlias", Value::Data(alias)),
            ("backgroundType", 2.into()),
            ("gridOffsetX", 0.0.into()),
            ("gridOffsetY", 0.0.into()),
            ("gridSpacing", 100.0.into()),
            ("iconSize", f64::from(self.icon_size).into()),
            ("labelOnBottom", true.into()),
            ("scrollPositionX", 0.0.into()),
            ("scrollPositionY", 0.0.into()),
            ("showIconPreview", false.into()),
            ("showItemInfo", false.into()),
            ("textSize", 12.0.into()),
            ("viewOptionsVersion", 1.into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let location = |x, y| words(&[x, y, u32::MAX, 0xffff0000]);
        let mut entries = vec![
            (".", "bwsp", "blob", plist(window)?),
            (".", "icvl", "type", b"icnv".to_vec()),
            (".", "icvp", "blob", plist(view)?),
            (".", "vSrn", "long", words(&[1])),
            (
                "Applications",
                "Iloc",
                "blob",
                location(self.apps_x, self.icon_y),
            ),
            (
                "Shotori.app",
                "Iloc",
                "blob",
                location(self.app_x, self.icon_y),
            ),
        ];
        if let (Some(name), Some(x), Some(y)) = (&self.guide, self.guide_x, self.guide_y) {
            entries.push((name, "Iloc", "blob", location(x, y)));
        }
        entries.sort_by_key(|e| (e.0.to_lowercase(), e.1));
        let count = entries.len() as u32;
        let mut leaf = words(&[0, count]);
        for (name, code, kind, data) in entries {
            leaf.extend(u32::try_from(name.encode_utf16().count())?.to_be_bytes());
            leaf.extend(name.encode_utf16().flat_map(u16::to_be_bytes));
            leaf.extend(code.as_bytes());
            leaf.extend(kind.as_bytes());
            if kind == "blob" {
                leaf.extend(u32::try_from(data.len())?.to_be_bytes());
            }
            leaf.extend(data);
        }
        ensure!(leaf.len() <= 8192, "Finder layout exceeds one leaf");
        // Buddy addresses are relative to byte four. Low bits encode log2(block size).
        const META: u32 = 2048;
        const SUPER: u32 = 32;
        const LEAF: u32 = 8192;
        let mut store = words(&[
            1,
            u32::from_be_bytes(*b"Bud1"),
            META,
            META,
            META,
            0x100c,
            0x87,
            0x200b,
            0,
        ]);
        store.extend(words(&[2, 0, count, 1, 4096]));
        store.resize(META as usize + 4, 0);
        store.extend(words(&[3, 0, META | 11, SUPER | 5, LEAF | 13]));
        store.extend([0; 253 * 4]);
        store.extend(words(&[1]));
        store.extend(b"\x04DSDB");
        store.extend(words(&[1]));
        for width in 0..32 {
            if matches!(width,6..=10|12|14..=30) {
                store.extend(words(&[1, 1 << width]));
            } else {
                store.extend(words(&[0]));
            }
        }
        ensure!(store.len() <= 4096 + 4, "Finder metadata overflow");
        store.resize(LEAF as usize + 4, 0);
        store.extend(leaf);
        store.resize(16388, 0);
        Ok(store)
    }
}

#[test]
fn finder_layout_counts_optional_guide_and_bounds_leaf() {
    let mut l = Layout {
        mount: PathBuf::new(),
        window_width: 640,
        window_height: 400,
        icon_size: 128,
        icon_y: 186,
        app_x: 160,
        apps_x: 480,
        guide: None,
        guide_x: None,
        guide_y: None,
    };
    for count in [6u32, 7] {
        let b = l.encode(vec![1, 2]).unwrap();
        assert_eq!(b.len(), 16388);
        assert_eq!(&b[4..8], b"Bud1");
        assert_eq!(&b[44..48], &count.to_be_bytes());
        assert_eq!(&b[8200..8204], &count.to_be_bytes());
        assert_eq!(b.windows(8).filter(|w| *w == b"bplist00").count(), 2);
        l.guide = Some("Install Guide.html".into());
        l.guide_x = Some(320);
        l.guide_y = Some(260);
    }
    assert!(l.encode(vec![0; 8192]).is_err());
}

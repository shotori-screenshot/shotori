//! One opaque image. Preblend in byte space so the gpui handoff does
//! not change brightness on compositors that blend layers in linear light.
use super::State;
use crate::{platform::capture::Capture, ui::theme};
use anyhow::{Context, ensure};
use std::os::fd::AsFd;
use wayland_client::{
    QueueHandle,
    protocol::{
        wl_shm::{Format, WlShm},
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

fn dimmed([r, g, b, _]: [u8; 4], [dr, dg, db, a]: [u8; 4]) -> [u8; 4] {
    let blend = |channel: u8, tint: u8| {
        let alpha = u16::from(a);
        ((u16::from(channel) * (255 - alpha) + u16::from(tint) * alpha + 127) / 255) as u8
    };
    u32::from_be_bytes([255, blend(r, dr), blend(g, dg), blend(b, db)]).to_ne_bytes()
}

pub(super) fn attach(
    c: &Capture,
    background: &WlSurface,
    globals: &wayland_client::globals::GlobalList,
    q: &QueueHandle<State>,
    width: i32,
    height: i32,
) -> anyhow::Result<()> {
    let shm: WlShm = globals.bind(q, 1..=1, ())?;
    let vp: WpViewporter = globals.bind(q, 1..=1, ())?;
    let stride = i32::try_from(c.width)?
        .checked_mul(4)
        .context("invalid stride")?;
    let bytes = stride
        .checked_mul(i32::try_from(c.height)?)
        .context("frame too large")?;
    ensure!(
        bytes > 0 && c.rgba.len() == bytes as usize,
        "invalid capture"
    );

    let file = super::shm_file()?;
    file.set_len(bytes as u64)?;
    // SAFETY: private memfd with no other readers or writers until
    // the mapping is dropped and the pool exported.
    let mut data = unsafe { memmap2::MmapMut::map_mut(&file)? };
    let dim = theme::c().dim().to_be_bytes();
    for (dst, src) in data
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(c.rgba.as_chunks::<4>().0)
    {
        *dst = dimmed(*src, dim);
    }
    drop(data);
    let pool = shm.create_pool(file.as_fd(), bytes, q, ());
    let image = pool.create_buffer(
        0,
        stride / 4,
        c.height as i32,
        stride,
        Format::Xrgb8888,
        q,
        (),
    );
    vp.get_viewport(background, q, ())
        .set_destination(width, height);
    background.attach(Some(&image), 0, 0);
    background.damage(0, 0, width, height);

    pool.destroy();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_dim_matches_editor_bytes() {
        let input = [52, 86, 120, 255];
        assert_eq!(
            u32::from_ne_bytes(dimmed(input, [0, 0, 0, 140])),
            0xff172736
        );
        assert_eq!(
            u32::from_ne_bytes(dimmed(input, [12, 34, 56, 255])),
            0xff0c2238
        );
    }
}

pub use platform::diagnostics::Session;

pub fn session() -> Session {
    let display = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_default();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("XDG_SESSION_DESKTOP")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_default();
    Session {
        protocol: "Wayland",
        display,
        desktop,
        snap_backend: super::windowsnap::advertised_backend(),
    }
}

pub use crate::wayland_wait::{dispatch_until, roundtrip};

/// The absolute-motion protocol maps a fraction across the union of all
/// logical outputs. An output left of the primary has a negative origin.
#[derive(Debug, PartialEq, Eq)]
pub struct PointerSpace {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PointerSpace {
    pub fn from_outputs(outputs: impl IntoIterator<Item = (i32, i32, u32, u32)>) -> Option<Self> {
        let mut rects = outputs
            .into_iter()
            .filter(|&(_, _, w, h)| w > 0 && h > 0)
            .map(|(x, y, w, h)| {
                (
                    x,
                    y,
                    i64::from(x) + i64::from(w),
                    i64::from(y) + i64::from(h),
                )
            });
        let (mut x, mut y, mut right, mut bottom) = rects.next()?;
        for (left, top, r, b) in rects {
            x = x.min(left);
            y = y.min(top);
            right = right.max(r);
            bottom = bottom.max(b);
        }
        Some(Self {
            x,
            y,
            width: u32::try_from(right - i64::from(x)).ok()?,
            height: u32::try_from(bottom - i64::from(y)).ok()?,
        })
    }

    pub fn niri() -> Option<Self> {
        let niri_ipc::Response::Outputs(outputs) = crate::niri::Client::connect()?
            .request(niri_ipc::Request::Outputs)?
            .ok()?
        else {
            return None;
        };
        Self::from_outputs(outputs.values().filter_map(|o| {
            let l = o.logical.as_ref()?;
            Some((l.x, l.y, l.width, l.height))
        }))
    }

    pub fn target(&self, x: f64, y: f64) -> Option<(u32, u32)> {
        let axis = |value: f64, start: i32, extent: u32| {
            let value = value - f64::from(start);
            (0.0..f64::from(extent))
                .contains(&value)
                .then(|| (value.round() as u32).min(extent - 1))
        };
        Some((axis(x, self.x, self.width)?, axis(y, self.y, self.height)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_coordinates_use_the_full_desktop_with_signed_origins() {
        let space =
            PointerSpace::from_outputs([(-720, -100, 720, 800), (0, 0, 1920, 1080)]).unwrap();
        assert_eq!((space.width, space.height), (2640, 1180));
        assert_eq!(space.target(0., 0.), Some((720, 100)));
        assert_eq!(space.target(-720., -100.), Some((0, 0)));
        assert_eq!(space.target(1919.9, 1079.8), Some((2639, 1179)));
        for x in [-720.01, 1920., f64::NAN, f64::INFINITY] {
            assert_eq!(space.target(x, 0.), None);
        }
    }

    #[test]
    fn missing_or_unrepresentable_output_extents_have_no_pointer_space() {
        assert!(PointerSpace::from_outputs([]).is_none());
        assert!(PointerSpace::from_outputs([(0, 0, 0, 20)]).is_none());
        assert!(PointerSpace::from_outputs([(i32::MIN, 0, 1, 1), (i32::MAX, 0, 1, 1)]).is_none());
    }
}

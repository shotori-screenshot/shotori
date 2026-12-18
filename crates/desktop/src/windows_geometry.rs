//! GPUI identity and edge conversions independent of Win32 handles.
use uuid::Uuid;

pub fn display_uuid(name: &str) -> Option<Uuid> {
    // gpui_platform_windows hashes all 32 UTF-16 slots, including padding.
    let mut bytes = [0; 64];
    for (i, unit) in name.encode_utf16().enumerate() {
        if i >= 31 || unit == 0 {
            return None;
        }
        bytes[2 * i..2 * i + 2].copy_from_slice(&unit.to_be_bytes());
    }
    (!name.is_empty()).then(|| Uuid::new_v5(&Uuid::NAMESPACE_DNS, &bytes))
}

pub fn span(origin: i32, start: i32, length: i32, logical: i32, physical: i32) -> (i32, i32) {
    let edge = |x: i32| (x as f64 * physical as f64 / logical as f64).round() as i32;
    let left = edge(start);
    (origin + left, edge(start + length) - left)
}

/// Anchor each physical seam to an already placed screen. Dividing a
/// secondary monitor's absolute x by its own DPI would move the right
/// edge of a 100% primary inside a 150% neighbor.
#[derive(Clone, Copy)]
pub struct Panel {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub logical: (i32, i32),
}

impl Panel {
    fn neighbor(self, origin: (i32, i32), next: Self) -> Option<(i32, i32)> {
        let (x, y) = origin;
        let (w, h) = self.logical;
        let dx = next.x - self.x;
        let dy = next.y - self.y;
        if dy < self.height && dy > -next.height && (dx == self.width || dx == -next.width) {
            let offset = if dy >= 0 {
                dy as f64 * h as f64 / self.height as f64
            } else {
                dy as f64 * next.logical.1 as f64 / next.height as f64
            };
            return Some((
                if dx > 0 { x + w } else { x - next.logical.0 },
                y + offset.round() as i32,
            ));
        }
        if dx < self.width && dx > -next.width && (dy == self.height || dy == -next.height) {
            let offset = if dx >= 0 {
                dx as f64 * w as f64 / self.width as f64
            } else {
                dx as f64 * next.logical.0 as f64 / next.width as f64
            };
            return Some((
                x + offset.round() as i32,
                if dy > 0 { y + h } else { y - next.logical.1 },
            ));
        }
        None
    }
}

pub fn layout(panels: &[Panel]) -> Vec<Option<(i32, i32)>> {
    let mut positions = vec![None; panels.len()];
    let Some(primary) = panels.iter().position(|p| p.x == 0 && p.y == 0) else {
        return positions;
    };
    let mut queue = std::collections::VecDeque::from([(primary, (0, 0))]);
    positions[primary] = Some((0, 0));
    while let Some((i, origin)) = queue.pop_front() {
        for (j, panel) in panels.iter().enumerate() {
            if positions[j].is_none()
                && let Some(pos) = panels[i].neighbor(origin, *panel)
            {
                positions[j] = Some(pos);
                queue.push_back((j, pos));
            }
        }
    }
    positions
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_dpi_seams_are_contiguous() {
        let primary = Panel {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            logical: (1920, 1080),
        };
        let right = Panel {
            x: 1920,
            logical: (1280, 720),
            ..primary
        };
        let top = Panel { y: -1080, ..right };
        let left = Panel { x: -1920, ..right };
        assert_eq!(
            layout(&[right, top, primary, left]),
            [
                Some((1920, 0)),
                Some((1920, -720)),
                Some((0, 0)),
                Some((-1280, 0))
            ]
        );
        assert_eq!(layout(&[left]), [None]);
    }

    #[test]
    fn padded_device_identity() {
        let mut bytes = [0; 64];
        bytes[..4].copy_from_slice(&[0, b'A', 0, b'B']);
        assert_eq!(
            display_uuid("AB"),
            Some(Uuid::new_v5(&Uuid::NAMESPACE_DNS, &bytes))
        );
        assert_eq!(display_uuid(""), None);
        assert_eq!(display_uuid(&"a".repeat(32)), None);
    }
    #[test]
    fn fractional_edges_tile_negative_monitor() {
        assert_eq!(span(-150, 0, 1, 100, 150), (-150, 2));
        assert_eq!(span(-150, 1, 1, 100, 150), (-148, 1));
        assert_eq!(span(-150, 2, 98, 100, 150), (-147, 147));
    }
}

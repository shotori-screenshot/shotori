//! Toolbar glyphs are compiled into Shotori, independent of the host and its icon theme.
use model::settings::ToolbarButton;

macro_rules! glyph {
    ($path:literal) => {concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d=""#,
        $path,
        r#""/></svg>"#
    )};
}

pub fn icon(button: ToolbarButton) -> &'static str {
    use ToolbarButton::*;
    match button {
        Select => include_str!("../../../assets/icons/select.svg"),
        Mosaic => include_str!("../../../assets/icons/mosaic.svg"),
        Scroll => include_str!("../../../assets/icons/scroll.svg"),
        Pin => include_str!("../../../assets/icons/pin.svg"),
        Rectangle => glyph!("M5 3H19Q21 3 21 5V19Q21 21 19 21H5Q3 21 3 19V5Q3 3 5 3Z"),
        Ellipse => glyph!("M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0"),
        Line => glyph!("M4 20L20 4"),
        Polyline => glyph!("M4 15L9 6L15 17L20 8M2 15h4v4H2zM18 4h4v4h-4z"),
        Arrow => glyph!("M4 20L20 4M8 4H20V16"),
        Number => glyph!("M3 5l2-1v5M3 15q2-3 3 0l-3 5h4M10 7h11M10 17h11"),
        Pencil => glyph!("M3 21l1-5L17 3q1-1 3 1t1 3L8 20zM14 6l4 4"),
        Highlighter => glyph!("M3 21h10M6 17l-1-4L16 2l6 6-11 11zM8 10l6 6M6 17l-3 3"),
        Magnifier => glyph!("M2 10a8 8 0 1 0 16 0a8 8 0 1 0 -16 0M16 16l6 6M7 10h6M10 7v6"),
        Spotlight => glyph!(
            "M7 12a5 5 0 1 0 10 0a5 5 0 1 0 -10 0M12 2v2M12 20v2M2 12h2M20 12h2M5 5l1 1M18 18l1 1M5 19l1-1M18 6l1-1"
        ),
        Eraser => glyph!("M8 20l-6-6L14 2l8 8-10 10zM7 9l8 8M12 20h10"),
        Text => glyph!("M4 8V4H20V8M12 4V20M8 20H16"),
        Clear => glyph!("M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7M14 10v7"),
        Ocr => glyph!("M3 8V3H8M16 3H21V8M21 16V21H16M8 21H3V16M8 8h8M12 8v8M10 16h4"),
        Qr => glyph!("M3 3h6v6H3zM15 3h6v6h-6zM3 15h6v6H3zM14 14h3v3h4M14 20v1M20 13h1M20 21h1"),
        Save => glyph!("M4 3H16L21 8V21H4zM8 3v6h8V3M8 21v-7h9v7"),
        Copy => glyph!("M9 9h12v12H9zM5 15H3V3h12v2"),
        Settings => glyph!(
            "M10 2h4l1 3 3 1 3 4-2 2 2 2-3 5-3 0-1 3h-4l-1-3-3-1-3-4 2-2-2-2 3-5 3 0zM9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"
        ),
        Cancel => glyph!("M5 5l14 14M19 5L5 19"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_button_has_an_embedded_icon() {
        for button in super::ToolbarButton::ALL {
            let svg = super::icon(button);
            assert!(svg.contains("<svg") && svg.contains("</svg>"));
        }
    }
}

//! Native Shell toolbar. Paint and pointer routing share the same row geometry.
use super::{ShapeKind, settings};
use geometry::{Bounds, Pixels};
use nsh_core::{element::ImageSrc, prelude::*};
use settings::ToolbarItem;

pub fn kind(id: &str) -> Option<ShapeKind> {
    use ShapeKind::*;
    Some(match id {
        "select" => Select,
        "rectangle" => Rectangle,
        "ellipse" => Ellipse,
        "line" => Line,
        "polyline" => Polyline,
        "arrow" => Arrow,
        "number" => Number,
        "pencil" => Pencil,
        "highlighter" => Highlighter,
        "mosaic" => Mosaic,
        "blur" => Blur,
        "magnifier" => Magnifier,
        "spotlight" => Spotlight,
        "eraser" => Eraser,
        "text" => Text,
        _ => return None,
    })
}

const SWATCH_SIZE: f32 = 28.;

mod motion;
mod options;
mod picker;
mod row;
use model::placement::{BAR_PAD, BTN_GAP, BTN_SIZE, GRIP_W, ROW_GAP, ROW_H};
use options::{Edit, Param};
use ui::toolbar;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    RegionsReady,
    CopyReady,
    #[cfg(target_os = "linux")]
    PreviewReady,
    None,
    Command(String),
    Pin(Bounds<Pixels>, u32, u32, std::sync::Arc<Vec<u8>>),
    Text(u64, super::editing::Event),
    Grip,
    Menu(&'static str),
    Edit(Edit),
    Pick(usize, u32),
    Slider(Param, f32, f32),
    Fonts(Option<String>),
    NativeMenu(bool),
    Value(Param, f32, bool),
}
#[derive(Clone, Debug, PartialEq)]
enum Paint {
    Separator,
    Grip,
    Svg(&'static str),
    Custom(std::sync::Arc<str>),
    Label(String),
    Color(u32),
    Slider(f32, f32),
}
#[derive(Clone, Debug, PartialEq)]
struct Item {
    width: f32,
    paint: Paint,
    hint: String,
    active: bool,
    action: Action,
    options: Vec<Item>,
}
impl Item {
    fn is_menu_entry(&self) -> bool {
        match self.paint {
            Paint::Slider(..) | Paint::Color(_) | Paint::Grip => false,
            Paint::Separator => true,
            _ => {
                !matches!(self.action, Action::None) && self.options.iter().all(Self::is_menu_entry)
            }
        }
    }

    fn new(width: f32, paint: Paint, action: Action) -> Self {
        Self {
            width,
            paint,
            hint: String::new(),
            active: false,
            action,
            options: vec![],
        }
    }
    fn button(icon: &str, hint: String, active: bool, action: Action) -> Self {
        Self {
            hint,
            active,
            ..Self::new(BTN_SIZE, Paint::Svg(toolbar::glyph(icon)), action)
        }
    }
    fn separator() -> Self {
        Self::new(11., Paint::Separator, Action::None)
    }
    fn label(s: String) -> Self {
        Self::new(BTN_SIZE, Paint::Label(s), Action::None)
    }
    fn choice(s: String, active: bool, edit: Edit) -> Self {
        Self {
            active,
            ..Self::new(176., Paint::Label(s), Action::Edit(edit))
        }
    }
    fn menu(icon: &str, key: &'static str, options: Vec<Self>) -> Self {
        Self {
            options,
            ..Self::button(icon, i18n::t!(key).into_owned(), false, Action::Menu(key))
        }
    }
    fn slider(p: Param, key: &str, value: f32, min: f32, max: f32) -> Self {
        Self {
            hint: i18n::t!(key).into_owned(),
            ..Self::new(
                154.,
                Paint::Slider(value, ((value - min) / (max - min)).clamp(0., 1.)),
                Action::Slider(p, min, max),
            )
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
struct Cell {
    options: Vec<Item>,
    panel: usize,
    x: f32,
    y: f32,
    w: f32,
    paint: Paint,
    active: bool,
    hint: String,
}
#[derive(Clone, Default)]
pub(super) struct State {
    pub(super) pin: bool,
    pub(super) image_only: bool,
    // Settings are immutable during a capture. Avoid opening SVG files
    // on every pointer move and keep the cache scoped to this session.
    icons: std::cell::OnceCell<std::collections::HashMap<String, std::sync::Arc<str>>>,
    grabbed: bool,
    pub(super) menu: Option<&'static str>,

    pub(super) native_menu: bool,
    pub(super) picker: Option<usize>,
}

#[derive(Clone, Default)]
pub struct Bar {
    origins: Vec<[f32; 2]>,
    content: Content,
}

#[derive(Clone, Default)]
struct Content {
    sizes: Vec<[f32; 2]>,
    picker: Option<(usize, u32)>,
    cells: Vec<Cell>,
    actions: Vec<Action>,
    sender: Option<async_channel::Sender<Action>>,
}
impl PartialEq for Content {
    fn eq(&self, b: &Self) -> bool {
        self.picker == b.picker
            && self.sizes == b.sizes
            && self.cells == b.cells
            && self.actions == b.actions
    }
}
impl Bar {
    pub(super) fn new(
        bounds: Bounds<Pixels>,
        screen: [f32; 2],
        scale: f32,
        a: &annotation::Annotations,
        collage_count: Option<usize>,
        state: &State,
        sender: async_channel::Sender<Action>,
    ) -> Self {
        let config = settings::current();
        let mut items = Vec::new();
        let tools;
        let row = if state.pin {
            tools = config.pin_tool_row();
            items.push(Item::button(
                "check",
                i18n::t!("pin.menu.finish_annotation").into_owned(),
                true,
                Action::Command("finish_pin".into()),
            ));
            items.push(Item::button(
                "x",
                i18n::t!("common.cancel").into_owned(),
                false,
                Action::Command("cancel_pin".into()),
            ));
            tools.as_slice()
        } else if state.image_only {
            tools = config.image_editor_row();
            tools.as_slice()
        } else if collage_count.is_some() {
            tools = config.collage_editor_row();
            tools.as_slice()
        } else {
            config.row()
        };
        for item in row {
            let mut control = match item {
                ToolbarItem::Separator => Item::separator(),
                ToolbarItem::Button(b) => {
                    let Some(meta) = toolbar::meta_for(*b) else {
                        continue;
                    };
                    let mut hint = meta.tooltip_for(config.keys());
                    if let Some(count) = collage_count
                        && matches!(
                            b,
                            settings::ToolbarButton::Copy
                                | settings::ToolbarButton::Save
                                | settings::ToolbarButton::Pin
                        )
                    {
                        hint = format!(
                            "{} · {hint}",
                            i18n::t!("toolbar.collage_count", count = count)
                        );
                    }
                    Item {
                        hint,
                        active: toolbar::selected_state(*b, a),
                        ..Item::new(
                            BTN_SIZE,
                            Paint::Svg(meta.icon),
                            Action::Command(b.id().into()),
                        )
                    }
                }
                ToolbarItem::Custom(id) => {
                    let Some(action) = config.custom_action(id) else {
                        continue;
                    };
                    let mut it = Item::button(
                        &action.icon,
                        action.name.clone(),
                        false,
                        Action::Command(item.id().into_owned()),
                    );
                    if matches!(it.paint, Paint::Svg("")) {
                        let icons = state.icons.get_or_init(|| {
                            let dir = settings::config_dir();
                            config
                                .custom_actions()
                                .iter()
                                .filter_map(|a| {
                                    let path = a.resolve_icon_path(dir.as_deref())?;
                                    match toolbar::read_svg(&path) {
                                        Ok(Some(bytes)) => Some((
                                            a.id.clone(),
                                            std::sync::Arc::from(
                                                String::from_utf8_lossy(&bytes).as_ref(),
                                            ),
                                        )),
                                        Ok(None) => None,
                                        Err(e) => {
                                            eprintln!("[shotori] {}: {e}", path.display());
                                            None
                                        }
                                    }
                                })
                                .collect()
                        });
                        it.paint = icons
                            .get(id)
                            .cloned()
                            .map(Paint::Custom)
                            .unwrap_or_else(|| Paint::Label(action.name.chars().take(2).collect()));
                    }
                    it
                }
            };
            control.width =
                row::entry_snapped_width(control.width, control.paint == Paint::Separator, scale);
            items.push(control);
        }
        let mut bar = Self {
            content: Content {
                sender: Some(sender),
                ..Default::default()
            },
            ..Default::default()
        };
        let center = f32::from(bounds.center().x);
        let top = f32::from(bounds.top());
        let mut popup = None;
        for (main, mut entries, y, key) in [
            (true, items, top, "primary"),
            (false, options::items(a), top + ROW_H + ROW_GAP, "secondary"),
        ] {
            if !main && entries.is_empty() {
                continue;
            }
            let grip = if main { &[GRIP_W][..] } else { &[] };
            let widths: Vec<_> = entries
                .iter()
                .map(|c| (c.width, c.paint == Paint::Separator))
                .collect();
            let (end, start, limit) =
                row::split_overflow(grip, grip, &widths, (screen[0] - 16.).max(1.), scale);
            if start < limit {
                let extras = entries.drain(start..limit).collect::<Vec<_>>();
                entries.truncate(end);
                let mut more = Item::menu("ellipsis", "toolbar.more", extras);
                more.active = more.options.iter().any(|it| it.active);
                more.action = Action::Menu(key);
                entries.push(more);
            }
            if main {
                let grip = Item::new(GRIP_W, Paint::Grip, Action::Grip);
                entries.insert(0, grip.clone());
                entries.push(grip);
            }
            let gap = row::snap(BTN_GAP, scale);
            let pad = row::snap(BAR_PAD, scale) + row::snap(1., scale);
            let width = entries.iter().map(|it| it.width).sum::<f32>()
                + gap * entries.len().saturating_sub(1) as f32
                + 2. * pad;
            let left = (center - width / 2.).clamp(8., (screen[0] - 8. - width).max(8.));
            bar.panel(left, y, width, ROW_H);
            let mut x = pad;
            for it in entries {
                // A system menu can show commands and choices, but a narrow
                // secondary row can overflow live sliders and palette controls.
                if matches!(it.action,Action::Menu(k) if state.menu==Some(k)) {
                    popup = Some((left + x, y, it.options.clone()));
                }
                let step = it.width + gap;
                bar.push(it, x, 6.);
                x += step;
            }
        }
        if let Some((x, y, items)) = popup {
            let budget = (screen[0] - 32.).clamp(60., 360.);
            let mut positions = vec![];
            let (mut dx, mut dy, mut width) = (0., 0., 0f32);
            for it in items {
                if dx + it.width > budget {
                    if dx > 0. {
                        dy += BTN_SIZE + BTN_GAP;
                    }
                    dx = 0.;
                }
                let w = it.width;
                positions.push((it, dx, dy));
                dx += w + BTN_GAP;
                width = width.max(dx);
            }
            let height = dy + ROW_H;
            width += ROW_H - BTN_SIZE - BTN_GAP;
            let left = (x + BTN_SIZE - width).clamp(4., (screen[0] - width - 4.).max(4.));
            let top = if y + ROW_H + ROW_GAP + height <= screen[1] {
                y + ROW_H + ROW_GAP
            } else {
                (y - height - ROW_GAP).max(0.)
            };
            bar.panel(left, top, width, height);
            let inset = (ROW_H - BTN_SIZE) / 2.;
            for (it, dx, dy) in positions {
                bar.push(it, inset + dx, inset + dy);
            }
        }
        if let Some(ix) = state.picker
            && a.active_swatch_index() == Some(ix)
        {
            bar.add_picker(ix, a.palette()[ix], screen);
        }
        bar
    }
    fn panel(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.origins.push([x, y]);
        self.content.sizes.push([w, h]);
    }
    fn push(&mut self, it: Item, x: f32, y: f32) {
        let options = if it.options.iter().all(Item::is_menu_entry) {
            it.options
        } else {
            vec![]
        };
        self.content.cells.push(Cell {
            options,
            panel: self.origins.len() - 1,
            x,
            y,
            w: it.width,
            paint: it.paint,
            active: it.active,
            hint: it.hint,
        });
        self.content.actions.push(it.action);
    }
    fn panel_at(&self, x: f32, y: f32) -> Option<usize> {
        self.origins
            .iter()
            .zip(&self.content.sizes)
            .rposition(|(&[l, t], &[w, h])| x >= l && x < l + w && y >= t && y < t + h)
    }
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        // A clamped picker or overflow panel can cover the underlying
        // toolbar. Its empty space must never start a hidden grip drag.
        let panel = self.panel_at(x, y)?;
        self.content.cells.iter().rposition(|c| {
            if c.panel != panel {
                return false;
            }
            let [left, top] = self.origins[c.panel];
            let (dx, dy) = (x - left - c.x, y - top - c.y);
            (0.0..c.w).contains(&dx) && (0.0..BTN_SIZE).contains(&dy)
        })
    }
    pub(super) fn grip(&self, x: f32, y: f32) -> bool {
        self.hit(x, y)
            .is_some_and(|i| matches!(self.content.actions[i], Action::Grip))
    }
    fn contains(&self, x: f32, y: f32) -> bool {
        self.panel_at(x, y).is_some()
    }
}
impl super::Session {
    pub(super) fn dismiss_controls(&mut self) -> bool {
        self.controls.picker.take().is_some() || self.controls.menu.take().is_some()
    }
    // Native grabs cross displays. Only hand a gesture to NSH when the
    // press began inside a control, even if the pointer later leaves it.
    pub(super) fn route_control(
        &mut self,
        index: usize,
        event: &super::Input,
        x: f32,
        y: f32,
    ) -> bool {
        use super::Input::*;
        if self.controls.native_menu {
            return true;
        }
        if self.pressed.is_some() || self.editor.toolbar_drag_active() {
            return false;
        }
        if self.controls.grabbed {
            if matches!(event, Release) {
                self.controls.grabbed = false;
            }
            return true;
        }
        if self.inline().is_some_and(|text| text.dragging()) {
            return false;
        }
        if self.inline().is_none() && self.field_hit(index, x, y) && !matches!(event, Right) {
            if matches!(event, Press) {
                self.controls.grabbed = true
            }
            return true;
        }
        let Some(bar) = self.outputs[index].bar.as_ref() else {
            return false;
        };
        if !bar.contains(x, y) {
            return false;
        }
        if matches!(event, Press) {
            if bar.grip(x, y) {
                return false;
            }
            self.last_press = None;
            self.controls.grabbed = true;
        }
        true
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn drain_actions(&mut self) -> anyhow::Result<bool> {
        while let Ok(action) = self.inbox.try_recv() {
            if self.execute(action)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(super) fn execute(&mut self, action: Action) -> anyhow::Result<bool> {
        // Deliver analysis independently of pointer events. This is not a
        // toolbar interaction and must never dismiss a picker or steal a grab.
        #[cfg(target_os = "linux")]
        if let Action::PreviewReady = action {
            if self.effects.as_ref().is_some_and(|e| e.pending()) {
                self.paint()?;
            }
            return Ok(false);
        }
        if let Action::CopyReady = action {
            return Ok(!settings::current().capture().keep_open_after_copy);
        }
        if let Action::RegionsReady = action {
            let mut changed = false;
            if let Some(rx) = &self.detectors {
                for (name, detector) in rx.try_iter() {
                    changed |= self.editor.set_region_detector(&name, detector);
                }
            }
            if changed {
                self.publish(false)?;
            }
            return Ok(false);
        }
        if let Action::Text(id, value) = action {
            self.text_event(id, value)?;
            return Ok(false);
        }
        if let Action::NativeMenu(open) = action {
            self.controls.native_menu = open;
            if self.inline().is_some() {
                self.publish(false)?;
            }
            return Ok(false);
        }
        let picker = self.controls.picker.take();
        let last_menu = self.controls.menu.take();
        match action {
            Action::Pin(..) if self.editor.collage_count().is_some() => return Ok(false),
            Action::Pin(bounds, w, h, bytes) => {
                let spec = desktop::pin::PinSpec::new(
                    w,
                    h,
                    std::sync::Arc::unwrap_or_clone(bytes),
                    bounds,
                );
                self.exit.replace(Some(super::Exit::Pin(spec)));
                return Ok(true);
            }
            Action::Command(cmd) => {
                self.finish_input(true);
                return self.act(&cmd);
            }
            Action::Menu(id) => {
                if last_menu != Some(id) {
                    self.controls.menu = Some(id);
                }
            }
            Action::Edit(Edit::Swatch(ix))
                if self.editor.annotations().active_swatch_index() == Some(ix) =>
            {
                self.controls.menu = last_menu;
                self.controls.picker = (picker != Some(ix)).then_some(ix);
            }
            Action::Pick(ix, color) => {
                if picker == Some(ix) && self.editor.annotations().active_swatch_index() == Some(ix)
                {
                    settings::set_annotation_color(ix, color);
                    self.editor.edit_annotation_settings(|a| {
                        a.set_palette(*settings::current().annotation_colors());
                        a.set_color(ix);
                    });
                }
            }
            Action::Edit(edit) => self.editor.edit_annotation_settings(|a| edit.apply(a)),
            Action::Value(param, value, end) => {
                self.controls.menu = last_menu;
                self.editor.edit_annotation_settings(|a| {
                    param.apply(a, value);
                    if end {
                        a.end_size_drag();
                    }
                });
                // Leave the NSH slider mounted until its native grab ends.
                if !end {
                    self.publish(false)?;
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
        self.paint()?;
        Ok(false)
    }
}
pub(crate) mod render;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamped_picker_captures_input_even_above_a_toolbar_grip() {
        let mut bar = Bar::default();
        bar.panel(20., 20., 320., ROW_H);
        bar.push(Item::new(GRIP_W, Paint::Grip, Action::Grip), 8., 6.);
        assert!(bar.grip(32., 29.));
        bar.panel(4., 4., 268., 280.);
        assert!(bar.contains(32., 29.));
        assert!(!bar.grip(32., 29.));
        assert_eq!(bar.hit(32., 29.), None);
    }

    #[test]
    fn swatch_picker_opens_only_for_the_current_color_and_dismisses_first() -> anyhow::Result<()> {
        for pin in [false, true] {
            let (mut s, _screens) = crate::tests::selected_session()?;
            s.controls.pin = pin;
            s.act("rectangle")?;
            let pick = Action::Edit(Edit::Swatch(1));
            s.execute(pick.clone())?;
            assert_eq!(s.editor.annotations().active_swatch_index(), Some(1));
            assert_eq!(s.controls.picker, None);
            s.execute(pick.clone())?;
            assert_eq!(s.controls.picker, Some(1));
            assert!(s.forward_key("a", false));
            assert!(!s.forward_key("escape", false));
            let bar = s.outputs[0].bar.as_ref().unwrap();
            assert!(bar.content.picker.is_some());
            let [x, y] = *bar.origins.last().unwrap();
            assert!(bar.contains(x + 12., y + 12.));
            assert!(!s.key("escape", false, false, false)?);
            assert!(s.controls.picker.is_none());
            assert!(s.editor.selection().is_selected());
            s.execute(pick.clone())?;
            s.input(0, crate::Input::Press, 100., 120.)?;
            assert!(s.controls.picker.is_none());
            assert!(s.pressed.is_none());
            s.execute(pick.clone())?;
            s.execute(pick)?;
            assert!(s.controls.picker.is_none());
        }
        Ok(())
    }

    #[test]
    fn system_menu_accepts_nested_choices_but_leaves_drag_controls_on_the_bar() {
        let choice = Item::choice(
            "Solid".into(),
            true,
            Edit::Style(annotation::LineStyle::Solid),
        );
        let mut nested = Item::menu("ellipsis", "toolbar.more", vec![choice, Item::separator()]);
        assert!(nested.is_menu_entry());
        nested
            .options
            .push(Item::slider(Param::Size, "toolbar.line_width", 2., 1., 20.));
        assert!(!nested.is_menu_entry());
        nested.options.pop();
        nested.options.push(Item::new(
            BTN_SIZE,
            Paint::Color(0xff),
            Action::Edit(Edit::Swatch(0)),
        ));
        assert!(!nested.is_menu_entry());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collage_row_and_grips_match_the_filtered_geometry() -> anyhow::Result<()> {
        let (mut s, _screens) = crate::tests::selected_session()?;
        s.editor.start_collage_round(2);
        s.paint()?;
        let bar = s.outputs[0].bar.as_ref().unwrap();
        let rect = s.editor.toolbar_bounds("display-0").unwrap();
        assert_eq!(bar.content.sizes[0][0], f32::from(rect.size.width));
        assert_eq!(bar.origins[0][0], f32::from(rect.left()));
        let (left, right) = s.editor.toolbar_grips("display-0").unwrap();
        for grip in [left, right] {
            assert!(bar.grip(grip.center().x.into(), grip.center().y.into()));
        }
        for id in ["copy", "save", "pin"] {
            let index = bar
                .content
                .actions
                .iter()
                .position(|a| a == &Action::Command(id.into()))
                .unwrap();
            assert!(bar.content.cells[index].hint.contains('3'));
        }
        Ok(())
    }

    #[test]
    fn moving_rows_preserves_content_and_moves_hit_targets() {
        use geometry::{point, px, size};
        let mut marks = annotation::Annotations::default();
        marks.toggle(ShapeKind::Rectangle);
        let (tx, _rx) = async_channel::unbounded();
        let build = |x, y| {
            Bar::new(
                Bounds::new(point(px(x), px(y)), size(px(800.), px(96.))),
                [1600., 1000.],
                1.25,
                &marks,
                None,
                &State::default(),
                tx.clone(),
            )
        };
        let before = build(100., 200.);
        let after = build(400.5, 350.25);
        assert!(before.content == after.content);
        assert_eq!(after.origins.len(), 2);
        for (i, cell) in after.content.cells.iter().enumerate() {
            let [left, top] = after.origins[cell.panel];
            let (x, y) = (left + cell.x + cell.w / 2., top + cell.y + BTN_SIZE / 2.);
            assert!(after.contains(x, y));
            assert_eq!(after.hit(x, y), Some(i));
            assert_eq!(before.hit(x, y), None);
        }
    }

    #[test]
    fn changing_the_checked_item_invalidates_an_otherwise_identical_bar() {
        let build = |active| {
            let mut bar = Bar::default();
            bar.panel(0., 0., 200., 40.);
            bar.push(
                Item::menu(
                    "ellipsis",
                    "toolbar.more",
                    vec![Item::choice(
                        "Solid".into(),
                        active,
                        Edit::Style(annotation::LineStyle::Solid),
                    )],
                ),
                0.,
                0.,
            );
            bar.content
        };
        assert!(build(true) == build(true));
        assert!(build(false) != build(true));
    }
}

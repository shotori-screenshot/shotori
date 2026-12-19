//! Tool-specific controls read from the current edit target, including a
//! selected mark while the Select tool is active.
use super::{Action, Item};
use annotation::{
    Annotations, ArrowStyle, EndMarker, FilterAreaKind, GeometryFill, HighlightBlend,
    LensConnector, LensOption, LineStyle, NumberFormat, ShapeKind as K, text::TextWrap,
};

#[derive(Clone, Debug)]
pub(crate) enum Edit {
    Style(LineStyle),
    Fill(GeometryFill),
    Arrow(ArrowStyle),
    Start(EndMarker),
    End(EndMarker),
    Cap,
    Join,
    Smooth,
    Angle(u16),
    Blend(HighlightBlend),
    Rect,
    NumberFill,
    Format(NumberFormat),
    Number(bool),
    Filter(K),
    Area(FilterAreaKind),
    Diameter,
    Ellipse(bool),
    Outline,
    Lens(LensOption, bool),
    Connector(LensConnector),
    Bold,
    Italic,
    Background,
    Stroke,
    Wrap(TextWrap),
    Font(Option<String>),
    Swatch(usize),
}
impl Edit {
    pub(super) fn apply(self, a: &mut Annotations) {
        use Edit::*;
        match self {
            Style(s) => a.set_line_style(s),
            Fill(f) => a.set_geometry_fill_mode(f),
            Arrow(s) => a.set_arrow_style(s),
            Start(_) | End(_) | Cap | Join => {
                let mut ends = a.line_ends();
                match self {
                    Start(m) => ends.start = m,
                    End(m) => ends.end = m,
                    Cap => ends.square_caps = !ends.square_caps,
                    _ => ends.sharp_joins = !ends.sharp_joins,
                }
                a.set_line_ends(ends);
            }
            Smooth => a.set_pencil_smooth(!a.pencil_smooth()),
            Angle(n) => a.set_pencil_angle(n),
            Blend(v) => a.set_highlighter_blend(v),
            Rect => a.set_highlighter_rectangle(!a.highlighter_options().rectangle),
            NumberFill => a.set_number_fill(!a.number_fill()),
            Format(v) => a.set_number_format(v),
            Number(up) => a.step_number_value(up),
            Filter(effect) => a.set_filter_effect(effect),
            Area(v) => a.set_filter_area_kind(v),
            Diameter => a.edit_filter_brush_size(!a.editing_filter_brush_size()),
            Ellipse(value) => a.set_spotlight_ellipse(value),
            Outline => a.set_spotlight_outline(!a.spotlight_outline().0),
            Lens(k, b) => a.set_lens_option(k, b),
            Connector(v) => a.set_lens_connector(v),
            Swatch(ix) => a.set_color(ix),
            _ => {
                let mut s = a.text_style().clone();
                match self {
                    Bold => s.bold = !s.bold,
                    Italic => s.italic = !s.italic,
                    Background => {
                        s.background = if s.background.is_none() {
                            Some(0x000000bb)
                        } else {
                            None
                        }
                    }
                    Stroke => {
                        s.outline = if s.outline.is_none() {
                            Some(0x000000ff)
                        } else {
                            None
                        }
                    }
                    Wrap(v) => s.wrap = v,
                    Font(f) => s.font = f,
                    _ => return,
                }
                a.set_text_style(s);
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Param {
    Size,
    Radius,
    OutlineWidth,
    Padding,
    TextRadius,
}
impl Param {
    pub(super) fn apply(self, a: &mut Annotations, value: f32) {
        match self {
            Self::Size => a.apply_size(value),
            Self::Radius => a.set_geometry_radius(value),
            Self::OutlineWidth => a.set_spotlight_outline_width(value),
            Self::Padding | Self::TextRadius => {
                let mut s = a.text_style().clone();
                if self == Self::Padding {
                    s.padding = value
                } else {
                    s.radius = value
                }
                a.set_text_style(s);
            }
        }
    }
}

pub(super) fn items(a: &Annotations, font_page: usize) -> Vec<Item> {
    use Edit::*;
    let Some(k) = a.edit_kind() else {
        return vec![];
    };
    let mut v = Vec::new();
    macro_rules! toggle {
        ($icon:literal,$key:literal,$active:expr,$action:expr) => {
            v.push(Item::button(
                $icon,
                i18n::t!($key).into_owned(),
                $active,
                Action::Edit($action),
            ))
        };
    }
    macro_rules! choices{($icon:literal,$key:literal,$current:expr,$map:expr, $($value:expr=>$label:literal),+)=>{{
        let current=$current;
        let items=vec![$(Item::choice(i18n::t!($label).into_owned(),current==$value,($map)($value))),+];
        v.push(Item::menu($icon,$key,items));
    }}}
    match k {
        K::Rectangle | K::Ellipse => {
            choices!("paint-bucket","toolbar.geometry_fill",a.geometry_fill_mode(),Fill,GeometryFill::None=>"toolbar.geometry_outline",GeometryFill::Translucent=>"toolbar.geometry_translucent",GeometryFill::Solid=>"toolbar.geometry_solid");
            if k == K::Rectangle {
                v.push(Item::slider(
                    Param::Radius,
                    "toolbar.corner_radius",
                    a.geometry_radius(),
                    0.,
                    100.,
                ));
            }
        }
        K::Line | K::Polyline => {
            let e = a.line_ends();
            macro_rules! marker{($icon:literal,$key:literal,$current:expr,$map:expr)=>{choices!($icon,$key,$current,$map,EndMarker::None=>"toolbar.endpoint_none",EndMarker::Open=>"toolbar.endpoint_open",EndMarker::Triangle=>"toolbar.endpoint_triangle",EndMarker::Bar=>"toolbar.endpoint_bar",EndMarker::Dot=>"toolbar.endpoint_dot")}}
            marker!("arrow-left", "toolbar.line_start", e.start, Start);
            marker!("arrow-right", "toolbar.line_end", e.end, End);
            toggle!(
                "square-round-corner",
                "toolbar.line_caps",
                e.square_caps,
                Cap
            );
            if k == K::Polyline {
                toggle!("spline", "toolbar.line_joins", e.sharp_joins, Join);
            }
        }
        K::Arrow => {
            choices!("arrow-right","toolbar.arrow_style",a.arrow_style(),Arrow,ArrowStyle::Open=>"toolbar.arrow_open",ArrowStyle::DoubleOpen=>"toolbar.arrow_double_open",ArrowStyle::Outline=>"toolbar.arrow_outline",ArrowStyle::Filled=>"toolbar.arrow_filled",ArrowStyle::Dimension=>"toolbar.arrow_dimension",ArrowStyle::Triangle=>"toolbar.arrow_triangle",ArrowStyle::DoubleTriangle=>"toolbar.arrow_double_triangle")
        }
        K::Pencil => {
            toggle!("spline", "toolbar.pencil_smooth", a.pencil_smooth(), Smooth);
            choices!("radius","toolbar.pencil_angle",a.pencil_angle(),Angle,0=>"toolbar.angle_free",5=>"toolbar.angle_5",10=>"toolbar.angle_10",15=>"toolbar.angle_15",30=>"toolbar.angle_30",45=>"toolbar.angle_45");
        }
        K::Highlighter => {
            let h = a.highlighter_options();
            toggle!("scan", "toolbar.highlighter_area", h.rectangle, Rect);
            choices!("blend","toolbar.highlighter_blend",h.blend,Blend,HighlightBlend::Multiply=>"toolbar.highlighter_multiply",HighlightBlend::Translucent=>"toolbar.highlighter_translucent");
        }
        K::Number => {
            toggle!(
                "paint-bucket",
                "toolbar.number_fill",
                a.number_fill(),
                NumberFill
            );
            choices!("type","toolbar.number_format",a.number_format(),Format,NumberFormat::Decimal=>"toolbar.number_decimal",NumberFormat::Alphabetic=>"toolbar.number_alphabetic",NumberFormat::Roman=>"toolbar.number_roman");
            toggle!("minus", "toolbar.number_decrease", false, Number(false));
            v.push(Item::label(a.number_format().label(a.number_value())));
            toggle!("plus", "toolbar.number_increase", false, Number(true));
        }
        K::Mosaic | K::Blur => {
            choices!("settings-2","toolbar.filter_strength",k,Filter,K::Mosaic=>"toolbar.filter_mosaic",K::Blur=>"toolbar.filter_blur");
            choices!("scan","toolbar.region_shape",a.filter_area_kind(),Area,FilterAreaKind::Rectangle=>"toolbar.filter_rectangle",FilterAreaKind::Ellipse=>"toolbar.filter_ellipse",FilterAreaKind::Brush=>"toolbar.filter_brush");
            if a.filter_area_kind() == FilterAreaKind::Brush {
                toggle!(
                    "paintbrush",
                    "toolbar.filter_diameter",
                    a.editing_filter_brush_size(),
                    Diameter
                );
            }
        }
        K::Spotlight => {
            choices!("scan","toolbar.region_shape",a.spotlight_ellipse(),Ellipse,true=>"toolbar.lens_ellipse",false=>"toolbar.lens_rectangle");
            let (on, w) = a.spotlight_outline();
            toggle!("circle-dashed", "toolbar.spotlight_outline", on, Outline);
            if on {
                v.push(Item::slider(
                    Param::OutlineWidth,
                    "toolbar.spotlight_outline_width",
                    w,
                    1.,
                    20.,
                ));
            }
        }
        K::Magnifier => {
            let (ellipse, smooth, marks, connector) = a.lens_options();
            choices!("scan","toolbar.region_shape",ellipse,|b|Lens(LensOption::Ellipse,b),true=>"toolbar.lens_ellipse",false=>"toolbar.lens_rectangle");
            toggle!(
                "spline",
                "toolbar.lens_smooth",
                smooth,
                Lens(LensOption::Smooth, !smooth)
            );
            toggle!(
                "paintbrush",
                "toolbar.lens_annotations",
                marks,
                Lens(LensOption::Annotations, !marks)
            );
            toggle!(
                "contrast",
                "toolbar.lens_shadow",
                a.lens_shadow(),
                Lens(LensOption::Shadow, !a.lens_shadow())
            );
            choices!("arrow-right","toolbar.lens_connector",connector,Connector,LensConnector::Center=>"toolbar.connector_center",LensConnector::CenterDot=>"toolbar.connector_center_dot",LensConnector::Border=>"toolbar.connector_border",LensConnector::None=>"toolbar.connector_none");
        }
        K::Text => {
            let s = a.text_style();
            let mut fonts = vec![Item::choice(
                i18n::t!("toolbar.text_font_default").into_owned(),
                s.font.is_none(),
                Font(None),
            )];
            let names = annotation::text::families();
            if font_page > 0 {
                fonts.push(Item::button(
                    "chevron-left",
                    String::new(),
                    false,
                    Action::Fonts(font_page - 1),
                ));
            }
            fonts.extend(names.iter().skip(font_page * 6).take(6).map(|name| {
                Item::choice(
                    name.clone(),
                    s.font.as_ref() == Some(name),
                    Font(Some(name.clone())),
                )
            }));
            if names.len() > (font_page + 1) * 6 {
                fonts.push(Item::button(
                    "chevron-right",
                    String::new(),
                    false,
                    Action::Fonts(font_page + 1),
                ));
            }
            v.push(Item::menu("type", "toolbar.text_font", fonts));
            toggle!("bold", "toolbar.text_bold", s.bold, Bold);
            toggle!("italic", "toolbar.text_italic", s.italic, Italic);
            toggle!(
                "type-outline",
                "toolbar.text_outline",
                s.outline.is_some(),
                Stroke
            );
            toggle!(
                "paint-bucket",
                "toolbar.text_background",
                s.background.is_some(),
                Background
            );
            if s.background.is_some() {
                v.push(Item::slider(
                    Param::Padding,
                    "toolbar.text_padding",
                    s.padding,
                    0.,
                    40.,
                ));
                v.push(Item::slider(
                    Param::TextRadius,
                    "toolbar.corner_radius",
                    s.radius,
                    0.,
                    40.,
                ));
            }
            choices!("languages","settings.general.text_wrap.title",s.wrap,Wrap,TextWrap::Word=>"toolbar.wrap_word",TextWrap::Character=>"toolbar.wrap_character",TextWrap::None=>"toolbar.wrap_none");
        }
        _ => {}
    }
    if matches!(
        k,
        K::Line | K::Polyline | K::Pencil | K::Rectangle | K::Ellipse
    ) || (k == K::Arrow && a.arrow_style().supports_line_style())
    {
        choices!("sliders-horizontal","toolbar.line_style",a.line_style(),Style,LineStyle::Solid=>"toolbar.line_solid",LineStyle::Dashed=>"toolbar.line_dashed",LineStyle::Dotted=>"toolbar.line_dotted",LineStyle::DashDot=>"toolbar.line_dash_dot",LineStyle::DashDotDot=>"toolbar.line_dash_dot_dot");
    }
    if !v.is_empty() {
        v.push(Item::separator());
    }
    let range = a.current_size_spec();
    let key = match k {
        K::Text => "toolbar.text_size",
        K::Spotlight => "toolbar.spotlight_opacity",
        K::Blur | K::Mosaic if a.editing_filter_brush_size() => "toolbar.filter_diameter",
        K::Blur | K::Mosaic => "toolbar.filter_strength",
        _ => "toolbar.line_width",
    };
    v.push(Item::slider(
        Param::Size,
        key,
        a.current_edit_size(),
        range.min,
        range.max,
    ));
    if !matches!(k, K::Blur | K::Mosaic | K::Eraser) {
        v.push(Item::separator());
        let names = [
            "toolbar.swatch.red",
            "toolbar.swatch.orange",
            "toolbar.swatch.yellow",
            "toolbar.swatch.green",
            "toolbar.swatch.blue",
            "toolbar.swatch.black",
            "toolbar.swatch.white",
        ];
        for (i, (&color, key)) in a.palette().iter().zip(names).enumerate() {
            let mut item = Item::button(
                "",
                i18n::t!("toolbar.color_label", name = i18n::t!(key)).to_string(),
                a.active_swatch_index() == Some(i),
                Action::Edit(Swatch(i)),
            );
            item.width = 28.;
            item.paint = super::Paint::Color(color);
            v.push(item);
        }
    }
    v
}

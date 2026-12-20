//! What is drawn on a picture or a PDF page: pen, highlighter, shapes and text. One outline for
//! all, painted on screen, into the picture's pixels or into the PDF.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use image::RgbaImage;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, IncrementalDocument, Object, ObjectId, Stream, dictionary};

pub(crate) type Spot = (f32, f32);

/// How see-through the highlighter is.
const GLOW: f32 = 0.4;
/// Width of the units a PDF's page is measured in.
pub(crate) const PAGE_UNITS: f32 = 1000.;

/// What a stroke by hand is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Brush {
    Pen,
    Marker,
    Soft,
    Highlighter,
}

impl Brush {
    /// The lines one over another that make it: how many times its width each is, and how solid.
    const fn layers(self) -> &'static [(f32, f32)] {
        match self {
            Self::Pen => &[(1., 1.)],
            Self::Marker => &[(1.5, 0.8)],
            Self::Soft => &[(2., 0.1), (1.6, 0.14), (1.2, 0.22), (0.8, 0.5)],
            Self::Highlighter => &[(4., GLOW)],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape {
    Stroke(Brush, Vec<Spot>),
    Line(Spot, Spot),
    Arrow(Spot, Spot),
    Rect(Spot, Spot),
    Ellipse(Spot, Spot),
    Text(Spot, String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Mark {
    pub(crate) shape: Shape,
    /// With how solid it is.
    pub(crate) color: [u8; 4],
    /// Of the line; a text's letter size.
    pub(crate) width: f32,
    /// A rectangle or an ellipse is painted whole.
    pub(crate) fill: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    Move(Spot),
    Line(Spot),
    Curve(Spot, Spot, Spot),
    Close,
}

/// A mark as lines and curves.
pub(crate) struct Outline {
    pub(crate) steps: Vec<Step>,
    /// Filled; else a line for each layer.
    pub(crate) fill: bool,
    /// How wide and how solid each is.
    pub(crate) layers: Vec<(f32, f32)>,
}

impl Mark {
    /// The mark goes on to `to`, as the mouse draws it.
    pub(crate) fn extend(&mut self, to: Spot) {
        match &mut self.shape {
            Shape::Stroke(_, spots) => spots.push(to),
            Shape::Line(_, end)
            | Shape::Arrow(_, end)
            | Shape::Rect(_, end)
            | Shape::Ellipse(_, end) => *end = to,
            Shape::Text(..) => {}
        }
    }

    /// The same mark `by` times bigger, its page too.
    pub(crate) fn scaled(&self, by: f32) -> Self {
        let spot = |(x, y): Spot| (x * by, y * by);
        let all = |spots: &[Spot]| spots.iter().map(|&s| spot(s)).collect();
        Self {
            shape: match &self.shape {
                Shape::Stroke(brush, spots) => Shape::Stroke(*brush, all(spots)),
                &Shape::Line(a, b) => Shape::Line(spot(a), spot(b)),
                &Shape::Arrow(a, b) => Shape::Arrow(spot(a), spot(b)),
                &Shape::Rect(a, b) => Shape::Rect(spot(a), spot(b)),
                &Shape::Ellipse(a, b) => Shape::Ellipse(spot(a), spot(b)),
                Shape::Text(at, text) => Shape::Text(spot(*at), text.clone()),
            },
            color: self.color,
            width: self.width * by,
            fill: self.fill,
        }
    }

    /// Left, top, right and bottom, its line's width included.
    pub(crate) fn bounds(&self) -> (f32, f32, f32, f32) {
        let outline = self.outline();
        let mut out = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut take = |(x, y): Spot| {
            out = (out.0.min(x), out.1.min(y), out.2.max(x), out.3.max(y));
        };
        for step in outline.steps {
            match step {
                Step::Move(a) | Step::Line(a) => take(a),
                Step::Curve(a, b, c) => {
                    take(a);
                    take(b);
                    take(c);
                }
                Step::Close => {}
            }
        }
        let room = outline.layers.iter().map(|l| l.0).fold(0., f32::max);
        (out.0 - room, out.1 - room, out.2 + room, out.3 + room)
    }

    pub(crate) fn outline(&self) -> Outline {
        let mut steps = Vec::new();
        let mut fill = false;
        let mut layers = vec![(self.width, 1.)];
        match &self.shape {
            Shape::Stroke(brush, spots) => {
                let wide = |&(width, solid): &(f32, f32)| (self.width * width, solid);
                layers = brush.layers().iter().map(wide).collect();
                if let Some((&first, rest)) = spots.split_first() {
                    steps.push(Step::Move(first));
                    steps.extend(rest.iter().map(|&s| Step::Line(s)));
                    if rest.is_empty() {
                        steps.push(Step::Line((first.0 + 0.1, first.1 + 0.1)));
                    }
                }
            }
            &Shape::Line(a, b) => steps.extend([Step::Move(a), Step::Line(b)]),
            &Shape::Arrow(a, b) => {
                let angle = (b.1 - a.1).atan2(b.0 - a.0);
                let head = self.width * 5.;
                let side = |turn: f32| {
                    let angle = angle + turn;
                    (b.0 - head * angle.cos(), b.1 - head * angle.sin())
                };
                steps.extend([
                    Step::Move(a),
                    Step::Line(b),
                    Step::Move(side(-0.45)),
                    Step::Line(b),
                    Step::Line(side(0.45)),
                ]);
            }
            &Shape::Rect(a, b) => steps.extend([
                Step::Move(a),
                Step::Line((b.0, a.1)),
                Step::Line(b),
                Step::Line((a.0, b.1)),
                Step::Close,
            ]),
            &Shape::Ellipse(a, b) => {
                let (cx, cy) = (f32::midpoint(a.0, b.0), f32::midpoint(a.1, b.1));
                let (rx, ry) = ((b.0 - a.0) / 2., (b.1 - a.1) / 2.);
                // How far a curve's handles go to make a quarter of a circle.
                let (hx, hy) = (rx * 0.5523, ry * 0.5523);
                steps.extend([
                    Step::Move((cx + rx, cy)),
                    Step::Curve((cx + rx, cy + hy), (cx + hx, cy + ry), (cx, cy + ry)),
                    Step::Curve((cx - hx, cy + ry), (cx - rx, cy + hy), (cx - rx, cy)),
                    Step::Curve((cx - rx, cy - hy), (cx - hx, cy - ry), (cx, cy - ry)),
                    Step::Curve((cx + hx, cy - ry), (cx + rx, cy - hy), (cx + rx, cy)),
                    Step::Close,
                ]);
            }
            Shape::Text(at, text) => {
                fill = true;
                steps = letters(text, *at, self.width);
            }
        }
        if self.fill && matches!(self.shape, Shape::Rect(..) | Shape::Ellipse(..)) {
            fill = true;
        }
        if fill {
            layers = vec![(0., 1.)];
        }
        for (_, solid) in &mut layers {
            *solid *= f32::from(self.color[3]) / 255.;
        }
        Outline {
            steps,
            fill,
            layers,
        }
    }
}

/// The letters' files, the first one that has each letter drawing it.
static LETTERS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let dir = std::env::var_os("WINDIR")
        .map_or_else(|| PathBuf::from("/usr/share/fonts"), PathBuf::from)
        .join("Fonts");
    [
        "segoeui.ttf",
        "arial.ttf",
        "msyh.ttc",
        "msjh.ttc",
        "YuGothR.ttc",
        "malgun.ttf",
        "LeelawUI.ttf",
        "seguisym.ttf",
    ]
    .iter()
    .filter_map(|name| std::fs::read(dir.join(name)).ok())
    .collect()
});

struct Pen<'a> {
    steps: &'a mut Vec<Step>,
    from: Spot,
    at: Spot,
    scale: f32,
}

impl Pen<'_> {
    fn spot(&self, x: f32, y: f32) -> Spot {
        (self.at.0 + x * self.scale, self.at.1 - y * self.scale)
    }
}

impl ttf_parser::OutlineBuilder for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.from = self.spot(x, y);
        self.steps.push(Step::Move(self.from));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.from = self.spot(x, y);
        self.steps.push(Step::Line(self.from));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (from, by, to) = (self.from, self.spot(x1, y1), self.spot(x, y));
        let toward = |end: Spot| {
            (
                end.0 + (by.0 - end.0) * 2. / 3.,
                end.1 + (by.1 - end.1) * 2. / 3.,
            )
        };
        self.steps.push(Step::Curve(toward(from), toward(to), to));
        self.from = to;
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.from = self.spot(x, y);
        let (a, b) = (self.spot(x1, y1), self.spot(x2, y2));
        self.steps.push(Step::Curve(a, b, self.from));
    }

    fn close(&mut self) {
        self.steps.push(Step::Close);
    }
}

/// `text` as outlines, its first line's top at `at`.
// shortcut: one letter after another; Arabic or Hindi would need shaping.
fn letters(text: &str, at: Spot, size: f32) -> Vec<Step> {
    let faces: Vec<ttf_parser::Face<'_>> = LETTERS
        .iter()
        .filter_map(|bytes| ttf_parser::Face::parse(bytes, 0).ok())
        .collect();
    let mut steps = Vec::new();
    let Some(first) = faces.first() else {
        return steps;
    };
    let em = |face: &ttf_parser::Face<'_>| size / f32::from(face.units_per_em()).max(1.);
    let mut x = at.0;
    let y = at.1 + f32::from(first.ascender()) * em(first);
    for c in text.chars() {
        let found = faces
            .iter()
            .find_map(|face| face.glyph_index(c).map(|glyph| (face, glyph)));
        let Some((face, glyph)) = found else {
            x += size / 2.;
            continue;
        };
        let scale = em(face);
        let mut pen = Pen {
            steps: &mut steps,
            from: (x, y),
            at: (x, y),
            scale,
        };
        face.outline_glyph(glyph, &mut pen);
        x += f32::from(face.glyph_hor_advance(glyph).unwrap_or_default()) * scale;
    }
    steps
}

/// The picture with the marks on it.
pub(crate) fn draw_on(base: &RgbaImage, marks: &[&Mark]) -> RgbaImage {
    use tiny_skia::{
        Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PremultipliedColorU8,
        Stroke, Transform,
    };
    let (w, h) = base.dimensions();
    // Only the marks are drawn apart, so the pixels they don't touch stay as they were.
    let Some(mut layer) = Pixmap::new(w, h).filter(|_| !marks.is_empty()) else {
        return base.clone();
    };
    for mark in marks {
        let outline = mark.outline();
        let mut path = PathBuilder::new();
        for step in outline.steps {
            match step {
                Step::Move(a) => path.move_to(a.0, a.1),
                Step::Line(a) => path.line_to(a.0, a.1),
                Step::Curve(a, b, c) => path.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1),
                Step::Close => path.close(),
            }
        }
        let Some(path) = path.finish() else { continue };
        let [r, g, b, _] = mark.color;
        for (width, solid) in outline.layers {
            let mut paint = Paint::default();
            let alpha = (solid * 255.).round() as u8;
            paint.set_color(Color::from_rgba8(r, g, b, alpha));
            if outline.fill {
                layer.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            } else {
                let stroke = Stroke {
                    width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                layer.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }
    let mut out = base.clone();
    for (pixel, over) in out.pixels_mut().zip(layer.pixels()) {
        if *over == PremultipliedColorU8::TRANSPARENT {
            continue;
        }
        let top = over.demultiply();
        image::Pixel::blend(
            pixel,
            &image::Rgba([top.red(), top.green(), top.blue(), top.alpha()]),
        );
    }
    out
}

/// Writes through a file beside it, so a save that fails never cuts the original.
fn write_whole(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut beside = target.as_os_str().to_owned();
    beside.push(".qxptmp");
    let beside = PathBuf::from(beside);
    std::fs::write(&beside, bytes)
        .and_then(|()| std::fs::rename(&beside, target))
        .map_err(|err| {
            // Nothing to clean up when it couldn't even be written.
            let _ = std::fs::remove_file(&beside);
            err.to_string()
        })
}

pub(crate) fn png_bytes(picture: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(bytes.into_inner())
}

/// Saves the picture in the format its name says.
pub(crate) fn save_picture(picture: &RgbaImage, target: &Path) -> Result<(), String> {
    let format = image::ImageFormat::from_path(target).map_err(|e| e.to_string())?;
    let mut bytes = std::io::Cursor::new(Vec::new());
    if format == image::ImageFormat::Jpeg {
        // JPEG has no see-through, and its usual quality (75) visibly spoils the original.
        let rgb = image::DynamicImage::ImageRgba8(picture.clone()).to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
            .encode_image(&rgb)
            .map_err(|e| e.to_string())?;
    } else {
        picture
            .write_to(&mut bytes, format)
            .map_err(|e| e.to_string())?;
    }
    write_whole(target, bytes.get_ref())
}

/// A page's value, its own or the one it takes from the pages above it.
fn inherited<'a>(doc: &'a Document, page: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut at = doc.get_dictionary(page).ok()?;
    // A broken file may go round in circles.
    for _ in 0..32 {
        if let Ok(value) = at.get(key) {
            return doc.dereference(value).ok().map(|(_, o)| o);
        }
        at = doc
            .get_dictionary(at.get(b"Parent").ok()?.as_reference().ok()?)
            .ok()?;
    }
    None
}

/// The part of the page that is shown (left, bottom, right, top) and its turn in degrees.
fn page_box(doc: &Document, page: ObjectId) -> ([f32; 4], i64) {
    let area = [b"CropBox".as_slice(), b"MediaBox"]
        .into_iter()
        .find_map(|key| {
            let list = inherited(doc, page, key)?.as_array().ok()?;
            let mut sides = [0.; 4];
            for (side, value) in sides.iter_mut().zip(list) {
                *side = doc.dereference(value).ok()?.1.as_float().ok()?;
            }
            (list.len() == 4).then_some(sides)
        })
        .unwrap_or([0., 0., 612., 792.]);
    let turn = inherited(doc, page, b"Rotate")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    let [a, b, c, d] = area;
    ([a.min(c), b.min(d), a.max(c), b.max(d)], turn)
}

/// Adds the marks (with their page, from 0) to the PDF as annotations, at the end of the file:
/// what it had stays as it was, and other programs can move or delete them.
pub(crate) fn save_in_pdf(path: &Path, marks: &[(usize, Mark)]) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let doc = Document::load_mem(&bytes).map_err(|e| e.to_string())?;
    if doc.is_encrypted() || doc.trailer.has(b"Encrypt") {
        return Err(rust_i18n::t!("qxp.viewer.locked").into_owned());
    }
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut file = IncrementalDocument::create_from(bytes, doc);
    for (number, page) in pages.into_iter().enumerate() {
        let here: Vec<&Mark> = marks
            .iter()
            .filter(|(p, _)| *p == number)
            .map(|(_, m)| m)
            .collect();
        if here.is_empty() {
            continue;
        }
        let place = page_box(file.get_prev_documents(), page);
        // The list may be in an object of its own.
        let mut notes = file
            .get_prev_documents()
            .get_dictionary(page)
            .and_then(|d| d.get(b"Annots"))
            .and_then(|o| file.get_prev_documents().dereference(o))
            .and_then(|(_, o)| o.as_array().cloned())
            .unwrap_or_default();
        for mark in here {
            let note = annotation(&mut file.new_document, mark, place, page)?;
            notes.push(Object::Reference(note));
        }
        file.opt_clone_object_to_new_document(page)
            .map_err(|e| e.to_string())?;
        file.new_document
            .get_dictionary_mut(page)
            .map_err(|e| e.to_string())?
            .set("Annots", notes);
    }
    let mut out = Vec::new();
    file.save_to(&mut out).map_err(|e| e.to_string())?;
    write_whole(path, &out)
}

/// One mark as a stamp with its own drawing.
fn annotation(
    doc: &mut Document,
    mark: &Mark,
    ([left, bottom, right, top], turn): ([f32; 4], i64),
    page: ObjectId,
) -> Result<ObjectId, String> {
    let (wide, high) = (right - left, top - bottom);
    let shown = if turn % 180 == 0 { wide } else { high };
    let scale = shown / PAGE_UNITS;
    // From the page as it is seen, down from its top left corner, to the page's own axes.
    let place = |(x, y): Spot| {
        let (x, y) = (x * scale, y * scale);
        match turn {
            90 => (left + y, bottom + x),
            180 => (right - x, bottom + y),
            270 => (right - y, top - x),
            _ => (left + x, top - y),
        }
    };
    let outline = mark.outline();
    let number = |v: f32| Object::Real(v);
    let pair = |spot: Spot| {
        let (x, y) = place(spot);
        [number(x), number(y)]
    };
    let color: Vec<Object> = mark.color[..3]
        .iter()
        .map(|&c| number(f32::from(c) / 255.))
        .collect();
    let mut ops = vec![
        Operation::new(if outline.fill { "rg" } else { "RG" }, color),
        Operation::new("J", vec![1.into()]),
        Operation::new("j", vec![1.into()]),
    ];
    let highlighter = matches!(mark.shape, Shape::Stroke(Brush::Highlighter, _));
    let mut states = Dictionary::new();
    for (i, &(width, solid)) in outline.layers.iter().enumerate() {
        let name = format!("A{i}");
        ops.push(Operation::new("gs", vec![name.as_str().into()]));
        states.set(
            name,
            dictionary! {
                "ca" => solid,
                "CA" => solid,
                "BM" => if highlighter { "Multiply" } else { "Normal" },
            },
        );
        ops.push(Operation::new("w", vec![number(width * scale)]));
        for step in &outline.steps {
            ops.push(match *step {
                Step::Move(a) => Operation::new("m", pair(a).to_vec()),
                Step::Line(a) => Operation::new("l", pair(a).to_vec()),
                Step::Curve(a, b, c) => Operation::new("c", [pair(a), pair(b), pair(c)].concat()),
                Step::Close => Operation::new("h", vec![]),
            });
        }
        ops.push(Operation::new(if outline.fill { "f" } else { "S" }, vec![]));
    }
    let (x0, y0, x1, y1) = mark.bounds();
    let (a, b) = (place((x0, y0)), place((x1, y1)));
    let rect: Vec<Object> = [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)]
        .into_iter()
        .map(number)
        .collect();
    let drawing = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => rect.clone(),
            "Resources" => dictionary! { "ExtGState" => states },
        },
        Content { operations: ops }
            .encode()
            .map_err(|e| e.to_string())?,
    );
    let drawing = doc.add_object(drawing);
    Ok(doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Stamp",
        "Rect" => rect,
        "P" => page,
        // Printed with the page.
        "F" => 4,
        "AP" => dictionary! { "N" => drawing },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(shape: Shape) -> Mark {
        Mark {
            shape,
            color: [255, 0, 0, 255],
            width: 4.,
            fill: false,
        }
    }

    #[test]
    fn marks_change_only_the_pixels_under_them() {
        let white = image::Rgba([255; 4]);
        let base = RgbaImage::from_pixel(100, 100, white);
        let line = mark(Shape::Line((10., 10.), (90., 10.)));
        let glow = mark(Shape::Stroke(
            Brush::Highlighter,
            vec![(10., 50.), (90., 50.)],
        ));
        let out = draw_on(&base, &[&line, &glow]);
        assert_eq!(out.get_pixel(50, 10).0, [255, 0, 0, 255]);
        assert_eq!(*out.get_pixel(50, 90), white);
        let through = out.get_pixel(50, 50).0;
        assert!(through[1] > 100 && through[1] < 200, "{through:?}");
    }

    #[test]
    fn a_filled_shape_is_as_solid_as_its_color() {
        let base = RgbaImage::from_pixel(60, 60, image::Rgba([255; 4]));
        let mut square = mark(Shape::Rect((10., 10.), (50., 50.)));
        assert_eq!(draw_on(&base, &[&square]).get_pixel(30, 30).0, [255; 4]);
        square.fill = true;
        square.color[3] = 128;
        let inside = draw_on(&base, &[&square]).get_pixel(30, 30).0;
        assert!(inside[0] == 255 && (125..=130).contains(&inside[1]));
    }

    #[test]
    fn text_is_drawn_where_it_was_written() {
        let base = RgbaImage::from_pixel(200, 60, image::Rgba([255; 4]));
        let mut text = mark(Shape::Text((10., 10.), "Año".to_owned()));
        text.width = 30.;
        let (left, top, right, bottom) = text.bounds();
        assert!(left >= 10. && top >= 10. && right < 90. && bottom < 55.);
        let out = draw_on(&base, &[&text]);
        assert!(out.pixels().any(|p| p.0 == [255, 0, 0, 255]));
    }

    /// A page of 200 by 100, turned a quarter.
    fn pdf() -> Vec<u8> {
        let mut doc = Document::with_version("1.4");
        let pages = doc.new_object_id();
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "Rotate" => 90,
        });
        doc.set_object(
            pages,
            dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page.into()],
                "Count" => 1,
                "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
            },
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", root);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn a_pdf_keeps_its_bytes_and_gets_the_marks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.pdf");
        let before = pdf();
        std::fs::write(&path, &before).unwrap();
        // Seen turned, the page is 100 wide: 1000 units.
        let line = mark(Shape::Line((100., 200.), (100., 400.)));
        save_in_pdf(&path, &[(0, line.clone())]).unwrap();
        save_in_pdf(&path, &[(0, line)]).unwrap();
        let after = std::fs::read(&path).unwrap();
        assert!(after.starts_with(&before), "only added to");
        let doc = Document::load_mem(&after).unwrap();
        let page = doc.get_pages()[&1];
        let notes = doc.get_dictionary(page).unwrap().get(b"Annots").unwrap();
        let notes = notes.as_array().unwrap();
        assert_eq!(notes.len(), 2, "the second save keeps the first's");
        let note = doc
            .get_dictionary(notes[0].as_reference().unwrap())
            .unwrap();
        let rect: Vec<f32> = note
            .get(b"Rect")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|o| (o.as_float().unwrap() * 10.).round() / 10.)
            .collect();
        // Down the page as seen is to the right in its own axes.
        assert_eq!(rect, [19.6, 9.6, 40.4, 10.4]);
    }
}

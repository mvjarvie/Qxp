//! Pictures and PDFs in a tab: look at them, draw on them, crop, copy and save. A PDF's pages
//! are drawn by Windows as they come into view; a picture is one page.

mod dock;
mod find;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, Entity, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, RenderImage,
    ScrollEvent, Window, canvas, div, fill, point, prelude::*, px, size,
};
use image::RgbaImage;
use rust_i18n::t;

use super::has_extension;
use super::marks::{self, Brush, Mark, PAGE_UNITS, Shape, Spot, Step};
use super::packed::Packed;
use crate::assets::Icon;
use crate::components::IconButton;
use crate::shell::Shell;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::workspace::TooltipBelowExt as _;

const PICTURES: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "ico",
];
/// Saved in their own format. The others (moving, or several pictures in one file) lose nothing:
/// what is drawn on them goes to a PNG beside.
const SAVED_AS_THEY_ARE: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp"];
/// Room around the pages.
const GAP: f32 = 16.;
/// Longest side of a picture the graphics card takes; a bigger one is shown smaller.
const MAX_SIDE: u32 = 8192;
/// Pages drawn at the same time.
const IN_FLIGHT: usize = 2;
const ZOOMS: (f32, f32) = (0.05, 16.);

/// Room the controls take under a picture to crop, above and below as it is in the middle.
const CROP_ROOM: f32 = 220.;

pub(crate) fn shows(path: &Path) -> bool {
    has_extension(path, PICTURES) || has_extension(path, &["pdf"])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Pan,
    Pen,
    Marker,
    Brush,
    Highlighter,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Text,
    Eraser,
    Crop,
}

impl Tool {
    /// Each with its button's name, its icon and its key, as in qlk.
    const ALL: [(Self, &'static str, Icon, &'static str); 12] = [
        (Self::Pan, "qxp-v-Pan", Icon::DrawHand, "v"),
        (Self::Pen, "qxp-v-Pen", Icon::DrawPen, "p"),
        (Self::Marker, "qxp-v-Marker", Icon::DrawMarker, "m"),
        (Self::Brush, "qxp-v-Brush", Icon::DrawBrush, "b"),
        (
            Self::Highlighter,
            "qxp-v-Highlighter",
            Icon::DrawHighlighter,
            "h",
        ),
        (Self::Eraser, "qxp-v-Eraser", Icon::DrawEraser, "x"),
        (Self::Line, "qxp-v-Line", Icon::DrawLine, "l"),
        (Self::Arrow, "qxp-v-Arrow", Icon::DrawArrow, "a"),
        (Self::Rect, "qxp-v-Rect", Icon::DrawRect, "r"),
        (Self::Ellipse, "qxp-v-Ellipse", Icon::DrawEllipse, "o"),
        (Self::Text, "qxp-v-Text", Icon::DrawText, "t"),
        (Self::Crop, "qxp-v-Crop", Icon::DrawCrop, "c"),
    ];

    fn name(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Pan => t!("qxp.viewer.pan"),
            Self::Pen => t!("qxp.viewer.pen"),
            Self::Marker => t!("qxp.viewer.marker"),
            Self::Brush => t!("qxp.viewer.brush"),
            Self::Highlighter => t!("qxp.viewer.highlighter"),
            Self::Line => t!("qxp.viewer.line"),
            Self::Arrow => t!("qxp.viewer.arrow"),
            Self::Rect => t!("qxp.viewer.rect"),
            Self::Ellipse => t!("qxp.viewer.ellipse"),
            Self::Text => t!("qxp.viewer.text"),
            Self::Eraser => t!("qxp.viewer.eraser"),
            Self::Crop => t!("qxp.viewer.crop"),
        }
    }
}

/// A page as drawn last, and how wide it was drawn (in pixels of the screen).
struct Drawn {
    image: Arc<RenderImage>,
    width: u32,
}

struct Page {
    /// Its size in the units marks are in: a picture's pixels, or [`PAGE_UNITS`] wide.
    size: (f32, f32),
    drawn: Option<Drawn>,
    /// Being drawn this wide.
    pending: Option<u32>,
    failed: bool,
}

enum Doc {
    Loading,
    /// It can't be shown, and why.
    Failed(String),
    Picture(Arc<RgbaImage>),
    Pdf,
}

/// Where text is being written.
struct Writing {
    page: usize,
    at: Spot,
    input: Entity<TextInput>,
    _events: gpui::Subscription,
}

/// Each mark with the page it is on.
type Marks = Vec<(usize, Mark)>;

/// What the mouse is doing while its button is down.
#[derive(Clone, Copy)]
enum Drag {
    Pan(Point<Pixels>),
    Draw(usize),
    /// What of the frame is held, from where, and the frame as it was.
    Crop(dock::Hold, Spot, dock::Frame),
    Erase,
}

pub(crate) struct Viewer {
    pub(crate) path: PathBuf,
    focus: FocusHandle,
    shell: Arc<dyn Shell>,
    doc: Doc,
    pages: Vec<Page>,
    marks: Marks,
    redo: Marks,
    /// The picture and its marks before each crop.
    crops: Vec<(Arc<RgbaImage>, Marks)>,
    tool: Tool,
    color: [u8; 4],
    width: f32,
    /// Rectangles and ellipses are painted whole.
    fill: bool,
    /// What is kept of the picture, while it is cropped.
    crop: Option<dock::Frame>,
    /// Any color can be chosen: the one there is.
    picker: Option<dock::Hue>,
    /// Which slider is held: the color's square and strip, how solid, and the thickness.
    held: [Rc<Cell<bool>>; 4],
    find: Option<find::Finding>,
    /// The drawing tools are out.
    drawing: bool,
    /// Pixels of the window for each unit; `None` fits the window.
    zoom: Option<f32>,
    scroll: Point<Pixels>,
    bounds: Bounds<Pixels>,
    drag: Option<Drag>,
    writing: Option<Writing>,
    status: String,
    /// Opening this many files ago is out of date.
    turn: u64,
    /// The file is a copy of one in an archive.
    packed: Option<Packed>,
}

/// The picture this many places on is wanted, and this one is in an archive.
pub(crate) struct StepPacked(pub(crate) isize);

impl gpui::EventEmitter<StepPacked> for Viewer {}

struct Opened {
    picture: Option<RgbaImage>,
    page: (Arc<RenderImage>, u32, u32),
    pages: u32,
}

fn to_shown(picture: &RgbaImage) -> Option<Arc<RenderImage>> {
    let (w, h) = picture.dimensions();
    let longest = w.max(h);
    let small = (longest > MAX_SIDE).then(|| {
        let side = |v: u32| (u64::from(v) * u64::from(MAX_SIDE) / u64::from(longest)).max(1) as u32;
        image::imageops::thumbnail(picture, side(w), side(h))
    });
    let shown = small.as_ref().unwrap_or(picture);
    crate::media::to_render_image(arke_core::thumbs::Thumbnail {
        width: shown.width(),
        height: shown.height(),
        rgba: shown.as_raw().clone(),
    })
}

/// Reads a picture the way up its camera held it. Background thread.
fn read_picture(path: &Path) -> Result<RgbaImage, String> {
    use image::ImageDecoder as _;
    let read = || -> image::ImageResult<image::DynamicImage> {
        let mut decoder = image::ImageReader::open(path)?
            .with_guessed_format()?
            .into_decoder()?;
        let way_up = decoder.orientation()?;
        let mut picture = image::DynamicImage::from_decoder(decoder)?;
        picture.apply_orientation(way_up);
        Ok(picture)
    };
    read()
        .map(image::DynamicImage::into_rgba8)
        .map_err(|e| e.to_string())
}

fn open(shell: &dyn Shell, path: &Path) -> Result<Opened, String> {
    if has_extension(path, &["pdf"]) {
        let first = shell
            .render_pdf(path, 0, (1400, 4096))
            .map_err(|e| e.to_string())?;
        let (w, h) = (first.image.width, first.image.height);
        let image = crate::media::to_render_image(first.image).ok_or_else(String::new)?;
        return Ok(Opened {
            picture: None,
            page: (image, w, h),
            pages: first.pages,
        });
    }
    let picture = read_picture(path)?;
    let shown = to_shown(&picture).ok_or_else(String::new)?;
    let (w, h) = picture.dimensions();
    Ok(Opened {
        picture: Some(picture),
        page: (shown, w, h),
        pages: 1,
    })
}

/// The picture `by` places after `path` among the files `all` of its folder.
pub(crate) fn beside(path: &Path, mut all: Vec<PathBuf>, by: isize) -> Option<PathBuf> {
    all.retain(|p| has_extension(p, PICTURES));
    all.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    let here = all.iter().position(|p| *p == path)?;
    let count = all.len();
    let to = (here + count).checked_add_signed(by)? % count;
    (to != here).then(|| all.swap_remove(to))
}

/// `name.png`, or `name (2).png` when there is one.
fn free_name(dir: &Path, stem: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.png"));
    if !first.exists() {
        return first;
    }
    (2..10_000)
        .map(|n| dir.join(format!("{stem} ({n}).png")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

impl Viewer {
    pub(crate) fn new(path: PathBuf, shell: Arc<dyn Shell>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            focus: cx.focus_handle(),
            shell,
            doc: Doc::Loading,
            pages: Vec::new(),
            marks: Vec::new(),
            redo: Vec::new(),
            crops: Vec::new(),
            tool: Tool::Pan,
            color: dock::FIRST_COLOR,
            width: 4.,
            fill: false,
            crop: None,
            picker: None,
            held: <[Rc<Cell<bool>>; 4]>::default(),
            find: None,
            drawing: false,
            zoom: None,
            scroll: Point::default(),
            bounds: Bounds::default(),
            drag: None,
            writing: None,
            status: String::new(),
            turn: 0,
            packed: None,
            path: PathBuf::new(),
        };
        this.open(path, cx);
        cx.on_release(Self::let_go).detach();
        this
    }

    /// What is shown is a copy of `packed`'s file.
    pub(crate) fn keep_in(&mut self, packed: &Packed) {
        self.packed = Some(packed.clone());
    }

    /// It can't be saved where it is: its archive can't be changed.
    pub(crate) fn fixed(&self) -> bool {
        self.packed.as_ref().is_some_and(|p| p.fixed.is_some())
    }

    /// Tells the user `said`.
    pub(crate) fn say(&mut self, said: String, cx: &mut Context<Self>) {
        if self.status != said {
            self.status = said;
            cx.notify();
        }
    }

    pub(crate) fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.turn += 1;
        let turn = self.turn;
        self.path = path;
        self.let_go(cx);
        self.doc = Doc::Loading;
        self.marks.clear();
        self.redo.clear();
        self.crops.clear();
        self.writing = None;
        self.find = None;
        if self.tool == Tool::Crop {
            self.tool = Tool::Pan;
        }
        self.crop = None;
        self.zoom = None;
        self.scroll = Point::default();
        self.status.clear();
        let (shell, path) = (Arc::clone(&self.shell), self.path.clone());
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move { open(shell.as_ref(), &path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.turn == turn {
                    this.opened(opened, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn opened(&mut self, opened: Result<Opened, String>, cx: &mut Context<Self>) {
        cx.notify();
        let opened = match opened {
            Ok(opened) => opened,
            Err(err) => {
                log::info!("{} not shown: {err}", self.path.display());
                self.doc = Doc::Failed(err);
                return;
            }
        };
        let (image, w, h) = opened.page;
        let aspect = h as f32 / w.max(1) as f32;
        let size = if opened.picture.is_some() {
            (w as f32, h as f32)
        } else {
            (PAGE_UNITS, PAGE_UNITS * aspect)
        };
        // Pages are taken to be like the first until each is drawn.
        self.pages = (0..opened.pages.max(1))
            .map(|_| Page {
                size,
                drawn: None,
                pending: None,
                failed: false,
            })
            .collect();
        self.pages[0].drawn = Some(Drawn { image, width: w });
        self.doc = opened
            .picture
            .map_or(Doc::Pdf, |p| Doc::Picture(Arc::new(p)));
        // A search begun while it opened goes to its page now.
        if self.find.is_some() {
            self.look(cx);
        }
    }

    /// Frees the pages' pictures, also from the graphics card.
    fn let_go(&mut self, cx: &mut App) {
        for drawn in self.pages.drain(..).filter_map(|p| p.drawn) {
            crate::media::drop_image_later(drawn.image, cx);
        }
    }

    const fn is_pdf(&self) -> bool {
        matches!(self.doc, Doc::Pdf)
    }

    const fn ready(&self) -> bool {
        matches!(self.doc, Doc::Pdf | Doc::Picture(_))
    }

    pub(crate) fn dirty(&self) -> bool {
        !self.marks.is_empty() || !self.crops.is_empty()
    }

    pub(crate) fn discard(&mut self) {
        self.marks.clear();
        self.crops.clear();
    }

    // --- Where things are ---

    /// Pixels of the window for each unit of a page.
    pub(crate) fn scale(&self) -> f32 {
        let fit = || {
            let Some(page) = self.pages.first() else {
                return 1.;
            };
            let room = |v: Pixels| (f32::from(v) - 2. * GAP).max(40.);
            let wide = room(self.bounds.size.width);
            if self.is_pdf() {
                // A page as wide as it reads well.
                wide.min(1000.) / page.size.0
            } else {
                let mut high = room(self.bounds.size.height);
                if self.tool == Tool::Crop {
                    high = (high - CROP_ROOM).max(40.);
                }
                (wide / page.size.0).min(high / page.size.1).min(1.)
            }
        };
        self.zoom.unwrap_or_else(fit)
    }

    /// All of the document's width, or all of the picture, in the window.
    fn fit(&mut self) {
        self.zoom = None;
        self.scroll = if self.is_pdf() {
            point(px(0.), self.scroll.y)
        } else {
            Point::default()
        };
    }

    /// Each page's place, from the top left corner of them all.
    fn places(&self) -> Vec<Bounds<Pixels>> {
        let scale = self.scale();
        let widest = self.pages.iter().map(|p| p.size.0).fold(0., f32::max) * scale;
        let room = f32::from(self.bounds.size.width);
        let across = room.max(widest + 2. * GAP);
        let mut y = GAP;
        let mut out: Vec<Bounds<Pixels>> = self
            .pages
            .iter()
            .map(|page| {
                let (w, h) = (page.size.0 * scale, page.size.1 * scale);
                let place = Bounds::new(point(px((across - w) / 2.), px(y)), size(px(w), px(h)));
                y += h + GAP;
                place
            })
            .collect();
        // A picture that fits is in the middle.
        let free = f32::from(self.bounds.size.height) - y;
        if free > 0. {
            for place in &mut out {
                place.origin.y += px(free / 2.);
            }
        }
        out
    }

    fn clamp_scroll(&mut self) {
        let places = self.places();
        let Some(last) = places.last() else { return };
        let high = last.bottom() + px(GAP);
        let wide = places.iter().map(Bounds::right).fold(px(0.), Pixels::max) + px(GAP);
        let view = self.bounds.size;
        let most = point(
            (wide - view.width).max(px(0.)),
            (high - view.height).max(px(0.)),
        );
        // A picture can be taken half out of the window, so any part of it goes where it is
        // looked at; a PDF's last page only comes out from under the controls.
        let (before, after) = if self.is_pdf() {
            let dock = if self.drawing { px(120.) } else { px(0.) };
            (Point::default(), point(px(0.), dock))
        } else {
            let half = point(view.width / 2., view.height / 2.);
            (half, half)
        };
        self.scroll.x = self.scroll.x.min(most.x + after.x).max(-before.x);
        self.scroll.y = self.scroll.y.min(most.y + after.y).max(-before.y);
    }

    /// The page at a place of the window, and where on it, in its units.
    fn spot_at(&self, position: Point<Pixels>) -> Option<(usize, Spot)> {
        let at = position - self.bounds.origin + self.scroll;
        self.places()
            .iter()
            .position(|p| p.contains(&at))
            .map(|page| (page, self.spot_on(page, position)))
    }

    /// The same for a page known, also out of it.
    fn spot_on(&self, page: usize, position: Point<Pixels>) -> Spot {
        let at = position - self.bounds.origin + self.scroll;
        let scale = self.scale();
        let origin = self.places().get(page).map_or(at, |p| p.origin);
        let on = at - origin;
        (f32::from(on.x) / scale, f32::from(on.y) / scale)
    }

    /// The page in the middle of the window.
    fn current(&self) -> usize {
        let middle = self.scroll.y + self.bounds.size.height / 2.;
        self.places()
            .iter()
            .rposition(|p| p.top() <= middle)
            .unwrap_or(0)
    }

    fn go_to(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(place) = self.places().get(page) {
            self.scroll.y = place.top() - px(GAP);
        }
        cx.notify();
    }

    /// `by` times bigger, what is at `around` staying there.
    fn zoom_by(&mut self, by: f32, around: Point<Pixels>, cx: &mut Context<Self>) {
        let before = self.scale();
        let held = self.spot_at(around);
        let zoom = (before * by).clamp(ZOOMS.0, ZOOMS.1);
        self.zoom = Some(zoom);
        if let Some((page, spot)) = held
            && let Some(place) = self.places().get(page)
        {
            let on = point(px(spot.0 * zoom), px(spot.1 * zoom));
            self.scroll = place.origin + on - (around - self.bounds.origin);
        }
        self.clamp_scroll();
        cx.notify();
    }

    // --- Changes ---

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(mark) = self.marks.pop() {
            self.redo.push(mark);
        } else if let Some((picture, marks)) = self.crops.pop() {
            self.marks = marks;
            self.redo.clear();
            self.show_picture(picture, cx);
        }
        cx.notify();
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        self.marks.extend(self.redo.pop());
        cx.notify();
    }

    fn show_picture(&mut self, picture: Arc<RgbaImage>, cx: &mut Context<Self>) {
        let Some(image) = to_shown(&picture) else {
            return;
        };
        self.let_go(cx);
        let (w, h) = picture.dimensions();
        self.pages = vec![Page {
            size: (w as f32, h as f32),
            drawn: Some(Drawn { image, width: w }),
            pending: None,
            failed: false,
        }];
        self.doc = Doc::Picture(picture);
        self.crop = None;
        self.fit();
        cx.notify();
    }

    fn crop_to(&mut self, a: Spot, b: Spot, cx: &mut Context<Self>) {
        let Doc::Picture(picture) = &self.doc else {
            return;
        };
        let (w, h) = picture.dimensions();
        let side = |v: f32, most: u32| (v.round().max(0.) as u32).min(most);
        let (x0, x1) = (side(a.0.min(b.0), w), side(a.0.max(b.0), w));
        let (y0, y1) = (side(a.1.min(b.1), h), side(a.1.max(b.1), h));
        // A click, or all of it.
        if x1 - x0 < 4 || y1 - y0 < 4 || (x1 - x0, y1 - y0) == (w, h) {
            return;
        }
        let old = Arc::clone(picture);
        let cut = image::imageops::crop_imm(&self.drawn_picture(&old), x0, y0, x1 - x0, y1 - y0)
            .to_image();
        self.crops.push((old, std::mem::take(&mut self.marks)));
        self.redo.clear();
        self.show_picture(Arc::new(cut), cx);
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.marks.clear();
        self.redo.clear();
        cx.notify();
    }

    fn drawn_picture(&self, picture: &RgbaImage) -> RgbaImage {
        let marks: Vec<&Mark> = self.marks.iter().map(|(_, m)| m).collect();
        marks::draw_on(picture, &marks)
    }

    /// Takes off the last mark drawn there.
    fn erase(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((page, (x, y))) = self.spot_at(position) else {
            return;
        };
        let room = 4. / self.scale();
        let hit = self.marks.iter().rposition(|(p, mark)| {
            let (left, top, right, bottom) = mark.bounds();
            *p == page
                && x >= left - room
                && x <= right + room
                && y >= top - room
                && y <= bottom + room
        });
        if let Some(hit) = hit {
            self.redo.clear();
            self.redo.push(self.marks.remove(hit));
            cx.notify();
        }
    }

    fn write_at(&mut self, page: usize, at: Spot, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_writing(cx);
        let input = cx.new(|cx| TextInput::new(t!("qxp.viewer.text").into_owned(), cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Confirm => {
                this.keep_writing(cx);
                window.focus(&this.focus, cx);
            }
            InputEvent::Cancel => {
                this.writing = None;
                window.focus(&this.focus, cx);
                cx.notify();
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        self.writing = Some(Writing {
            page,
            at,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn keep_writing(&mut self, cx: &mut Context<Self>) {
        let Some(writing) = self.writing.take() else {
            return;
        };
        let text = writing.input.read(cx).text().trim().to_owned();
        if !text.is_empty() {
            let mark = Mark {
                shape: Shape::Text(writing.at, text),
                color: self.color,
                width: self.letter_size() / self.scale(),
                fill: false,
            };
            self.marks.push((writing.page, mark));
            self.redo.clear();
        }
        cx.notify();
    }

    fn letter_size(&self) -> f32 {
        12. + self.width * 3.
    }

    pub(crate) fn save(&mut self, cx: &mut Context<Self>) -> bool {
        self.keep_writing(cx);
        cx.notify();
        if !self.dirty() {
            return true;
        }
        if self.fixed() {
            self.save_as(cx);
            return false;
        }
        let target = if self.is_pdf() || has_extension(&self.path, SAVED_AS_THEY_ARE) {
            self.path.clone()
        } else {
            let dir = self.path.parent().unwrap_or(&self.path);
            let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
            free_name(dir, &stem)
        };
        self.write_to(&target, cx)
    }

    /// Asks for a name and saves it there, going on with that file.
    fn save_as(&mut self, cx: &mut Context<Self>) {
        self.keep_writing(cx);
        let dir = match &self.packed {
            Some(packed) => packed.folder_on_disk(),
            None => self.path.parent().unwrap_or(&self.path).to_path_buf(),
        };
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let asked = cx.prompt_for_new_path(&dir, Some(&name));
        let turn = self.turn;
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut target))) = asked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.turn != turn {
                    return;
                }
                if target.extension().is_none() {
                    target.set_extension(if this.is_pdf() { "pdf" } else { "png" });
                }
                if this.write_to(&target, cx) {
                    this.path = target;
                    this.packed = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn write_to(&mut self, target: &Path, cx: &mut Context<Self>) -> bool {
        let done = match &self.doc {
            Doc::Picture(picture) => {
                let picture = self.drawn_picture(picture);
                marks::save_picture(&picture, target).map(|()| Some(picture))
            }
            Doc::Pdf => {
                let copied = if target == self.path {
                    Ok(())
                } else {
                    std::fs::copy(&self.path, target)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                };
                copied
                    .and_then(|()| marks::save_in_pdf(target, &self.marks))
                    .map(|()| None)
            }
            Doc::Loading | Doc::Failed(_) => return false,
        };
        let said = if target == self.path {
            t!("qxp.editor.saved").into_owned()
        } else {
            let name = target.file_name().unwrap_or_default().to_string_lossy();
            t!("qxp.viewer.saved_as", name = name).into_owned()
        };
        match done {
            Ok(picture) => {
                self.marks.clear();
                self.redo.clear();
                self.crops.clear();
                let (zoom, scroll) = (self.zoom, self.scroll);
                if let Some(picture) = picture {
                    self.show_picture(Arc::new(picture), cx);
                } else {
                    // The pages are drawn again, now with the marks the file has.
                    for page in &mut self.pages {
                        page.pending = None;
                        if let Some(drawn) = &mut page.drawn {
                            drawn.width = 0;
                        }
                    }
                    self.turn += 1;
                }
                (self.zoom, self.scroll) = (zoom, scroll);
                self.status = said;
                true
            }
            Err(err) => {
                self.status = t!("qxp.editor.save_failed", error = err).into_owned();
                false
            }
        }
    }

    /// What is seen of the document (of a PDF, the page in the middle) with its marks, as a
    /// picture, then `then` on this thread.
    fn with_picture(
        &self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Vec<u8>, String>, &mut Context<Self>) + 'static,
    ) {
        let page = self.current();
        let marks: Vec<Mark> = self
            .marks
            .iter()
            .filter(|(p, _)| *p == page)
            .map(|(_, m)| m.clone())
            .collect();
        let picture = match &self.doc {
            Doc::Picture(picture) => Some(Arc::clone(picture)),
            _ => None,
        };
        let (shell, path) = (Arc::clone(&self.shell), self.path.clone());
        let draw = move || {
            let marks: Vec<&Mark> = marks.iter().collect();
            let picture = if let Some(picture) = picture {
                marks::draw_on(&picture, &marks)
            } else {
                // Twice the units: what is drawn is moved to the page's pixels.
                let side = PAGE_UNITS as u32 * 2;
                let drawn = shell
                    .render_pdf(&path, page as u32, (side, 4096))
                    .map_err(|e| e.to_string())?
                    .image;
                let scale = drawn.width as f32 / PAGE_UNITS;
                let base = RgbaImage::from_raw(drawn.width, drawn.height, drawn.rgba)
                    .ok_or_else(String::new)?;
                let marks: Vec<Mark> = marks.iter().map(|m| m.scaled(scale)).collect();
                marks::draw_on(&base, &marks.iter().collect::<Vec<_>>())
            };
            marks::png_bytes(&picture)
        };
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { draw() }).await;
            let _ = this.update(cx, |this, cx| then(this, done, cx));
        })
        .detach();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        self.keep_writing(cx);
        if !self.ready() {
            return;
        }
        self.with_picture(cx, |this, done, cx| {
            this.status = match done {
                Ok(bytes) => {
                    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes);
                    cx.write_to_clipboard(ClipboardItem::new_image(&image));
                    t!("qxp.viewer.copied").into_owned()
                }
                Err(err) => t!("qxp.editor.save_failed", error = err).into_owned(),
            };
            cx.notify();
        });
    }

    fn save_page(&mut self, cx: &mut Context<Self>) {
        self.keep_writing(cx);
        let dir = match &self.packed {
            Some(packed) if packed.fixed.is_some() => Some(packed.folder_on_disk()),
            _ => self.path.parent().map(Path::to_path_buf),
        };
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let stem = format!("{stem} - {}", self.current() + 1);
        let Some(dir) = dir.filter(|_| self.ready()) else {
            return;
        };
        self.with_picture(cx, move |this, done, cx| {
            let target = free_name(&dir, &stem);
            let done = done.and_then(|b| std::fs::write(&target, b).map_err(|e| e.to_string()));
            this.status = match done {
                Ok(()) => {
                    let name = target.file_name().unwrap_or_default().to_string_lossy();
                    t!("qxp.viewer.saved_as", name = name).into_owned()
                }
                Err(err) => t!("qxp.editor.save_failed", error = err).into_owned(),
            };
            cx.notify();
        });
    }

    /// The picture before or after this one in its folder.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.is_pdf() {
            return;
        }
        // Saved by itself when leaving it, if that is the setting.
        let saves = super::setting(cx, |s| s.qxp_on_close) == crate::settings::QxpOnClose::Save;
        if self.dirty() && !(saves && !self.fixed() && self.save(cx)) {
            self.status = t!("qxp.editor.unsaved").into_owned();
            cx.notify();
            return;
        }
        if self.packed.is_some() {
            cx.emit(StepPacked(by));
            return;
        }
        let (path, turn) = (self.path.clone(), self.turn);
        cx.spawn(async move |this, cx| {
            let next = cx
                .background_executor()
                .spawn(async move {
                    let all = std::fs::read_dir(path.parent()?)
                        .ok()?
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| has_extension(p, PICTURES) && p.is_file())
                        .collect();
                    beside(&path, all, by)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(next) = next.filter(|_| this.turn == turn) {
                    this.open(next, cx);
                }
            });
        })
        .detach();
    }

    // --- Keys and mouse ---

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Writing a text: the keys are its box's.
        if self.writing.is_some() || !self.ready() {
            return;
        }
        let key = &event.keystroke;
        let ctrl = key.modifiers.control;
        if key.modifiers.alt {
            return;
        }
        if !ctrl && let Some((tool, ..)) = Tool::ALL.iter().find(|(.., k)| *k == key.key) {
            self.choose(*tool, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let middle = self.bounds.center();
        let view = self.bounds.size.height;
        let pdf = self.is_pdf();
        match key.key.as_str() {
            "left" if !pdf => self.step(-1, cx),
            "right" if !pdf => self.step(1, cx),
            "left" => self.go_to(self.current().saturating_sub(1), cx),
            "right" => self.go_to(self.current() + 1, cx),
            "up" => self.scroll.y -= px(60.),
            "down" => self.scroll.y += px(60.),
            "pageup" if !ctrl => self.scroll.y -= view * 0.9,
            "pagedown" if !ctrl => self.scroll.y += view * 0.9,
            "space" => self.scroll.y += view * 0.9,
            "home" => self.go_to(0, cx),
            "end" => self.go_to(self.pages.len().saturating_sub(1), cx),
            "+" | "=" => self.zoom_by(1.25, middle, cx),
            "-" => self.zoom_by(0.8, middle, cx),
            "0" => self.fit(),
            "f" if !ctrl => self.fit(),
            "1" => {
                let by = 1. / self.scale();
                self.zoom_by(by, middle, cx);
            }
            "e" if !ctrl => self.toggle_drawing(cx),
            "enter" if self.crop.is_some() => self.apply_crop(cx),
            "z" if ctrl && key.modifiers.shift => self.redo(cx),
            "z" if ctrl => self.undo(cx),
            "y" if ctrl => self.redo(cx),
            "c" if ctrl => self.copy(cx),
            "s" if ctrl => {
                self.save(cx);
            }
            "escape" if self.tool != Tool::Pan => self.choose(Tool::Pan, cx),
            "escape" if self.find.is_some() => self.close_find(window, cx),
            _ => return,
        }
        self.clamp_scroll();
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_writing(cx);
        window.focus(&self.focus, cx);
        if !self.ready() {
            return;
        }
        let spot = self.spot_at(event.position);
        self.status.clear();
        let width = self.width / self.scale();
        let (color, tool) = (self.color, self.tool);
        self.drag = match (tool, spot) {
            (Tool::Crop, _) => self.press_frame(self.spot_on(0, event.position)),
            (Tool::Pan, _) | (_, None) => Some(Drag::Pan(event.position)),
            (Tool::Eraser, _) => {
                self.erase(event.position, cx);
                Some(Drag::Erase)
            }
            (Tool::Text, Some((page, at))) => {
                self.write_at(page, at, window, cx);
                // Else the press goes on to focus the page, and the box gets no keys.
                window.prevent_default();
                None
            }
            (_, Some((page, at))) => {
                let shape = match tool {
                    Tool::Marker => Shape::Stroke(Brush::Marker, vec![at]),
                    Tool::Brush => Shape::Stroke(Brush::Soft, vec![at]),
                    Tool::Highlighter => Shape::Stroke(Brush::Highlighter, vec![at]),
                    Tool::Line => Shape::Line(at, at),
                    Tool::Arrow => Shape::Arrow(at, at),
                    Tool::Rect => Shape::Rect(at, at),
                    Tool::Ellipse => Shape::Ellipse(at, at),
                    _ => Shape::Stroke(Brush::Pen, vec![at]),
                };
                let mark = Mark {
                    shape,
                    color,
                    width,
                    fill: self.fill,
                };
                self.marks.push((page, mark));
                self.redo.clear();
                Some(Drag::Draw(page))
            }
        };
        cx.notify();
    }

    /// The other buttons move the document with any tool.
    fn pan_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.drag.is_none() {
            self.drag = Some(Drag::Pan(event.position));
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if event.pressed_button.is_none() {
            self.drag = None;
            return;
        }
        match drag {
            Drag::Pan(from) => {
                self.scroll -= event.position - from;
                self.drag = Some(Drag::Pan(event.position));
                self.clamp_scroll();
            }
            Drag::Draw(page) => {
                let to = self.spot_on(page, event.position);
                if let Some((_, mark)) = self.marks.last_mut() {
                    mark.extend(to);
                }
            }
            Drag::Crop(hold, from, frame) => {
                let to = self.spot_on(0, event.position);
                self.drag_frame(hold, from, frame, to);
            }
            Drag::Erase => self.erase(event.position, cx),
        }
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Drag::Crop(..)) = self.drag.take() {
            self.drop_frame();
        }
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(40.));
        // The wheel zooms a picture; a PDF is read down, and zoomed with Ctrl.
        if event.modifiers.control || !self.is_pdf() {
            let by = (f32::from(delta.y) * 0.0015).exp();
            self.zoom_by(by, event.position, cx);
        } else {
            self.scroll -= delta;
            self.clamp_scroll();
        }
        cx.notify();
    }

    // --- Drawing ---

    /// Asks for the PDF pages in view at the size they are seen, and frees those far away.
    fn want_pages(&mut self, places: &[Bounds<Pixels>], window: &Window, cx: &mut Context<Self>) {
        if !self.is_pdf() {
            return;
        }
        let device = window.scale_factor();
        let (top, bottom) = (self.scroll.y, self.scroll.y + self.bounds.size.height);
        let seen = |p: &Bounds<Pixels>| p.bottom() > top && p.top() < bottom;
        let first = places.iter().position(seen).unwrap_or(0);
        let last = places.iter().rposition(seen).unwrap_or(first);
        let near = first.saturating_sub(1)..(last + 2).min(places.len());
        for (i, page) in self.pages.iter_mut().enumerate() {
            if (i + 4 < first || i > last + 4)
                && let Some(drawn) = page.drawn.take()
            {
                crate::media::drop_image_later(drawn.image, cx);
            }
        }
        let mut flying = self.pages.iter().filter(|p| p.pending.is_some()).count();
        // Those in view before their neighbors.
        for i in (first..=last).chain(near) {
            let Some(page) = self.pages.get_mut(i) else {
                continue;
            };
            let want = (f32::from(places[i].size.width) * device).clamp(64., 4096.) as u32;
            let have = page.drawn.as_ref().map_or(0, |d| d.width);
            // While zooming, the page there is does until it is a tenth off.
            if page.failed
                || page.pending.is_some()
                || flying >= IN_FLIGHT
                || have.abs_diff(want) * 10 <= want
            {
                continue;
            }
            page.pending = Some(want);
            flying += 1;
            let (shell, path, turn) = (Arc::clone(&self.shell), self.path.clone(), self.turn);
            cx.spawn(async move |this, cx| {
                let drawn = cx
                    .background_executor()
                    .spawn(async move {
                        let page = shell.render_pdf(&path, i as u32, (want, 4096)).ok()?;
                        let (w, h) = (page.image.width, page.image.height);
                        Some((crate::media::to_render_image(page.image)?, w, h))
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.turn == turn {
                        this.page_drawn(i, want, drawn, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn page_drawn(
        &mut self,
        i: usize,
        want: u32,
        drawn: Option<(Arc<RenderImage>, u32, u32)>,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.pages.get_mut(i) else {
            return;
        };
        page.pending = None;
        match drawn {
            Some((image, w, h)) => {
                page.size.1 = page.size.0 * h as f32 / w.max(1) as f32;
                // A very tall page comes narrower than asked: it is all there is.
                let old = page.drawn.replace(Drawn { image, width: want });
                if let Some(old) = old {
                    crate::media::drop_image_later(old.image, cx);
                }
            }
            None => page.failed = true,
        }
        cx.notify();
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.bounds = bounds;
        self.clamp_scroll();
        let places = self.places();
        self.want_pages(&places, window, cx);
        let scale = self.scale();
        let origin = bounds.origin - self.scroll;
        let mask = gpui::ContentMask { bounds };
        window.with_content_mask(Some(mask), |window| {
            for (i, (page, place)) in self.pages.iter().zip(&places).enumerate() {
                let area = Bounds::new(origin + place.origin, place.size);
                if !area.intersects(&bounds) {
                    continue;
                }
                if self.is_pdf() {
                    window.paint_drop_shadows(area, gpui::Corners::default(), &theme::elev_1());
                    window.paint_quad(fill(area, paint_color([255; 3], 1.)));
                }
                if let Some(drawn) = &page.drawn
                    && let Err(err) = window.paint_image(
                        area,
                        area,
                        gpui::Corners::default(),
                        Arc::clone(&drawn.image),
                        0,
                        false,
                    )
                {
                    log::warn!("viewer page: {err}");
                }
                for (_, mark) in self.marks.iter().filter(|(p, _)| *p == i) {
                    paint_mark(mark, area.origin, scale, window);
                }
                self.paint_frame(area, scale, window);
            }
        });
    }

    fn note(&self) -> String {
        let place = match &self.doc {
            Doc::Picture(picture) => {
                let (w, h) = picture.dimensions();
                format!("{w} × {h}")
            }
            Doc::Pdf => t!(
                "qxp.viewer.page",
                page = self.current() + 1,
                pages = self.pages.len()
            )
            .into_owned(),
            Doc::Loading | Doc::Failed(_) => String::new(),
        };
        let unsaved = self.dirty().then(|| t!("qxp.editor.unsaved").into_owned());
        [
            Some(place),
            unsaved.filter(|_| self.status.is_empty()),
            Some(self.status.clone()),
        ]
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("  ·  ")
    }

    fn tool(
        id: &'static str,
        icon: Icon,
        label: std::borrow::Cow<'static, str>,
        lit: bool,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let label = label.into_owned();
        IconButton::new(id, icon, label.clone())
            .selected(lit)
            .into_div()
            .debug_selector(move || id.to_owned())
            .tooltip_below(label)
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
            .into_any_element()
    }

    /// The file's tools in the window's bar, as the text editor's.
    #[expect(clippy::too_many_lines, reason = "one short piece for each tool")]
    pub(crate) fn render_tools(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let roomy = window.viewport_size().width > theme::scaled_px(900.);
        let note = div()
            .max_w(theme::scaled_px(if roomy { 280. } else { 90. }))
            .truncate()
            .text_size(theme::fs_12())
            .text_color(theme::text_muted())
            .child(self.note());
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .child(note);
        if !self.ready() {
            return row.into_any_element();
        }
        let pdf = self.is_pdf();
        let mut tools = vec![
            Self::tool(
                "qxp-v-previous",
                Icon::ArrowLeft,
                t!("qxp.viewer.previous"),
                false,
                cx,
                move |this, _, cx| {
                    if pdf {
                        this.go_to(this.current().saturating_sub(1), cx);
                    } else {
                        this.step(-1, cx);
                    }
                },
            ),
            Self::tool(
                "qxp-v-next",
                Icon::ArrowRight,
                t!("qxp.viewer.next"),
                false,
                cx,
                move |this, _, cx| {
                    if pdf {
                        this.go_to(this.current() + 1, cx);
                    } else {
                        this.step(1, cx);
                    }
                },
            ),
            Self::tool(
                "qxp-v-zoom-out",
                Icon::Minus,
                t!("qxp.viewer.zoom_out"),
                false,
                cx,
                |this, _, cx| this.zoom_by(0.8, this.bounds.center(), cx),
            ),
            div()
                .min_w(theme::scaled_px(44.))
                .flex_none()
                .text_center()
                .text_size(theme::fs_12())
                .child(format!("{:.0} %", self.scale() * 100.))
                .into_any_element(),
            Self::tool(
                "qxp-v-zoom-in",
                Icon::Plus,
                t!("qxp.viewer.zoom_in"),
                false,
                cx,
                |this, _, cx| this.zoom_by(1.25, this.bounds.center(), cx),
            ),
            Self::tool(
                "qxp-v-fit",
                Icon::Fullscreen,
                t!("qxp.viewer.fit"),
                self.zoom.is_none(),
                cx,
                |this, _, cx| {
                    this.fit();
                    cx.notify();
                },
            ),
            Self::tool(
                "qxp-v-draw",
                Icon::DrawPen,
                t!("qxp.viewer.draw"),
                self.drawing,
                cx,
                |this, _, cx| this.toggle_drawing(cx),
            ),
            Self::tool(
                "qxp-v-copy",
                Icon::Copy,
                t!("qxp.viewer.copy"),
                false,
                cx,
                |this, _, cx| this.copy(cx),
            ),
        ];
        if !roomy {
            // Close keeps its place: the arrow keys and the wheel do what these do.
            tools.remove(3);
            tools.drain(..2);
        }
        if pdf {
            tools.push(Self::tool(
                "qxp-v-page",
                Icon::Image,
                t!("qxp.viewer.save_page"),
                false,
                cx,
                |this, _, cx| this.save_page(cx),
            ));
        }
        if self.dirty() {
            tools.push(Self::tool(
                "qxp-v-save",
                Icon::Check,
                t!("qxp.unsaved.save"),
                false,
                cx,
                |this, _, cx| {
                    this.save(cx);
                },
            ));
        }
        row.children(tools).into_any_element()
    }
}

fn paint_color([r, g, b]: [u8; 3], a: f32) -> gpui::Rgba {
    let part = |v: u8| f32::from(v) / 255.;
    gpui::Rgba {
        r: part(r),
        g: part(g),
        b: part(b),
        a,
    }
}

fn paint_mark(mark: &Mark, origin: Point<Pixels>, scale: f32, window: &mut Window) {
    let outline = mark.outline();
    let [r, g, b, _] = mark.color;
    let at = |s: Spot| origin + point(px(s.0 * scale), px(s.1 * scale));
    for (width, solid) in outline.layers {
        let mut path = if outline.fill {
            gpui::PathBuilder::fill()
        } else {
            gpui::PathBuilder::default().with_style(gpui::PathStyle::Stroke(gpui::StrokeOptions {
                line_width: width * scale,
                line_cap: gpui::LineCap::Round,
                line_join: gpui::LineJoin::Round,
                ..gpui::StrokeOptions::default()
            }))
        };
        for step in &outline.steps {
            match *step {
                Step::Move(a) => path.move_to(at(a)),
                Step::Line(a) => path.line_to(at(a)),
                Step::Curve(a, b, c) => path.cubic_bezier_to(at(c), at(a), at(b)),
                Step::Close => path.close(),
            }
        }
        match path.build() {
            Ok(path) => window.paint_path(path, paint_color([r, g, b], solid)),
            Err(err) => log::debug!("mark not painted: {err}"),
        }
    }
}

impl Focusable for Viewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let message = match &self.doc {
            Doc::Loading => Some(t!("qxp.viewer.loading").into_owned()),
            Doc::Failed(err) => Some(format!("{}\n{err}", t!("qxp.viewer.failed"))),
            Doc::Picture(_) | Doc::Pdf => None,
        };
        let writing = self.writing.as_ref().and_then(|w| {
            let place = self.places().get(w.page)?.origin - self.scroll;
            let scale = self.scale();
            Some(
                div()
                    .absolute()
                    .left(place.x + px(w.at.0 * scale))
                    .top(place.y + px(w.at.1 * scale))
                    .w(theme::scaled_px(240.))
                    .px(theme::s_4())
                    .occlude()
                    .rounded(theme::r_4())
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::signal())
                    .child(w.input.clone()),
            )
        });
        let pan = self.tool == Tool::Pan;
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme::text())
            .text_size(theme::fs_14())
            .child(
                div()
                    .id("qxp-viewer")
                    .debug_selector(|| "qxp-viewer".to_owned())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .map(|d| {
                        if pan {
                            d.cursor_grab()
                        } else {
                            d.cursor_crosshair()
                        }
                    })
                    .key_context("QxpViewer")
                    .on_action(cx.listener(Self::open_find))
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::pan_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::pan_down))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_scroll(cx.listener(Self::wheel))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, cx| {
                                this.update(cx, |v, cx| v.paint(bounds, window, cx));
                            },
                        )
                        .size_full(),
                    )
                    .children(message.map(|text| {
                        div()
                            .absolute()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme::text_muted())
                            .child(text)
                    }))
                    .children(writing)
                    .children(self.render_dock(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_pictures_and_pdfs_and_names_what_it_saves() {
        assert!(shows(Path::new("a.PDF")) && shows(Path::new("a.jpeg")));
        assert!(!shows(Path::new("a.svg")) && !shows(Path::new("a.txt")));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(free_name(dir.path(), "a"), dir.path().join("a.png"));
        std::fs::write(dir.path().join("a.png"), "").unwrap();
        assert_eq!(free_name(dir.path(), "a"), dir.path().join("a (2).png"));
    }
}

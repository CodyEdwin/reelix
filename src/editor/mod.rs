//! Non-destructive screenshot annotation editor core.
//!
//! `EditorDocument` owns the base image, annotations, crop rectangle and
//! undo/redo history. Rendering is pure Rust ([`render`]) and shared by the GUI
//! preview, export, save-as and clipboard paths.

pub mod render;

use std::path::{Path, PathBuf};

use image::RgbaImage;

use crate::config::ScreenshotFormat;
use crate::geometry::Rect;
use crate::screenshot;

pub use render::{
    TEXT_PILL_COLOR, TEXT_PILL_PAD_X, TEXT_PILL_PAD_Y, TEXT_PILL_RADIUS, annotation_font, draw_text_pill,
    measure_text,
};

/// Default mosaic block size for privacy annotations, in image pixels.
pub const PIXELATE_BLOCK: u32 = 16;
pub const COLOR_CORAL: [u8; 4] = [255, 107, 87, 255];
pub const COLOR_WHITE: [u8; 4] = [255, 255, 255, 255];
pub const COLOR_YELLOW: [u8; 4] = [255, 211, 61, 255];
pub const COLOR_CYAN: [u8; 4] = [60, 207, 255, 255];
pub const COLOR_GREEN: [u8; 4] = [89, 224, 140, 255];
pub const COLOR_HIGHLIGHT: [u8; 4] = [255, 214, 64, 112];
pub const HIGHLIGHT_WIDTH_FACTOR: f32 = 4.2;
pub const DEFAULT_TEXT_SIZE: f32 = 28.0;

/// A floating-point rectangle in image coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl FRect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    pub fn from_corners(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self {
            x: x1.min(x2),
            y: y1.min(y2),
            width: (x2 - x1).abs(),
            height: (y2 - y1).abs(),
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn translated(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    pub fn to_rect_i32(&self) -> Rect {
        let x1 = self.x.round() as i32;
        let y1 = self.y.round() as i32;
        let x2 = self.right().round() as i32;
        let y2 = self.bottom().round() as i32;
        Rect::from_corners(x1, y1, x2, y2)
    }
}

/// Geometry of an annotation. All coordinates are in full (uncropped) screenshot pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeKind {
    Rect(FRect),
    Ellipse(FRect),
    Arrow {
        from: (f32, f32),
        to: (f32, f32),
    },
    Pen {
        points: Vec<(f32, f32)>,
    },
    Highlight {
        points: Vec<(f32, f32)>,
    },
    Text {
        pos: (f32, f32),
        text: String,
        size: f32,
    },
    Pixelate {
        rect: FRect,
        block: u32,
    },
}

/// One editable annotation with style.
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub kind: ShapeKind,
    pub color: [u8; 4],
    pub width: f32,
}

impl Annotation {
    pub fn rect(rect: FRect, color: [u8; 4], width: f32) -> Self {
        Self {
            kind: ShapeKind::Rect(rect),
            color,
            width,
        }
    }

    pub fn ellipse(rect: FRect, color: [u8; 4], width: f32) -> Self {
        Self {
            kind: ShapeKind::Ellipse(rect),
            color,
            width,
        }
    }

    pub fn arrow(from: (f32, f32), to: (f32, f32), color: [u8; 4], width: f32) -> Self {
        Self {
            kind: ShapeKind::Arrow { from, to },
            color,
            width,
        }
    }

    pub fn pen(points: Vec<(f32, f32)>, color: [u8; 4], width: f32) -> Self {
        Self {
            kind: ShapeKind::Pen { points },
            color,
            width,
        }
    }

    pub fn highlight(points: Vec<(f32, f32)>, width: f32) -> Self {
        Self {
            kind: ShapeKind::Highlight { points },
            color: COLOR_HIGHLIGHT,
            width,
        }
    }

    pub fn text(pos: (f32, f32), text: impl Into<String>, color: [u8; 4], size: f32) -> Self {
        Self {
            kind: ShapeKind::Text {
                pos,
                text: text.into(),
                size,
            },
            color,
            width: 1.0,
        }
    }

    pub fn pixelate(rect: FRect) -> Self {
        Self {
            kind: ShapeKind::Pixelate {
                rect,
                block: PIXELATE_BLOCK,
            },
            color: COLOR_WHITE,
            width: 1.0,
        }
    }

    /// Reject degenerate geometry and empty text before it pollutes history.
    pub fn is_meaningful(&self) -> bool {
        match &self.kind {
            ShapeKind::Rect(r) | ShapeKind::Ellipse(r) => r.width >= 2.0 && r.height >= 2.0,
            ShapeKind::Arrow { from, to } => {
                let dx = to.0 - from.0;
                let dy = to.1 - from.1;
                (dx * dx + dy * dy).sqrt() >= 3.0
            }
            ShapeKind::Pen { points } | ShapeKind::Highlight { points } => {
                if points.is_empty() {
                    return false;
                }
                if points.len() == 1 {
                    return true;
                }
                let (x0, y0) = points[0];
                points
                    .iter()
                    .any(|(x, y)| (x - x0).abs() > 0.5 || (y - y0).abs() > 0.5)
            }
            ShapeKind::Text { text, .. } => !text.trim().is_empty(),
            ShapeKind::Pixelate { rect, .. } => rect.width >= 2.0 && rect.height >= 2.0,
        }
    }
}

/// Editor tool palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Highlight,
    Text,
    Pixelate,
    Crop,
}

impl Tool {
    pub const ALL: [Tool; 8] = [
        Tool::Rect,
        Tool::Ellipse,
        Tool::Arrow,
        Tool::Pen,
        Tool::Highlight,
        Tool::Text,
        Tool::Pixelate,
        Tool::Crop,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Rect => "Box",
            Tool::Ellipse => "Ellipse",
            Tool::Arrow => "Arrow",
            Tool::Pen => "Pen",
            Tool::Highlight => "Marker",
            Tool::Text => "Text",
            Tool::Pixelate => "Pixelate",
            Tool::Crop => "Crop",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Tool::Rect => "▭",
            Tool::Ellipse => "◯",
            Tool::Arrow => "↗",
            Tool::Pen => "✎",
            Tool::Highlight => "▰",
            Tool::Text => "T",
            Tool::Pixelate => "▦",
            Tool::Crop => "⛶",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Tool::Rect => "Drag to draw a box",
            Tool::Ellipse => "Drag to draw an ellipse",
            Tool::Arrow => "Drag from tail to tip",
            Tool::Pen => "Drag to draw freehand",
            Tool::Highlight => "Drag to mark an area with translucent color",
            Tool::Text => "Click where the label should start, then type",
            Tool::Pixelate => "Drag over text or faces to pixelate them",
            Tool::Crop => "Drag a crop area, then Apply crop",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Tool::Rect => "R",
            Tool::Ellipse => "E",
            Tool::Arrow => "A",
            Tool::Pen => "P",
            Tool::Highlight => "H",
            Tool::Text => "T",
            Tool::Pixelate => "X",
            Tool::Crop => "C",
        }
    }

    /// Annotation tools use the selected color; highlight, pixelate and crop have fixed styles.
    pub fn uses_color(self) -> bool {
        matches!(
            self,
            Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Pen | Tool::Text
        )
    }

    /// Stroke width multiplier for rendering (highlighter is intentionally broad).
    pub fn is_annotation(self) -> bool {
        self != Tool::Crop
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    annotations: Vec<Annotation>,
    crop: Option<Rect>,
}

/// A non-destructive editing session for one screenshot.
#[derive(Clone)]
pub struct EditorDocument {
    base: RgbaImage,
    annotations: Vec<Annotation>,
    crop: Option<Rect>,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    revision: u64,
    saved_revision: u64,
    source_path: Option<PathBuf>,
    saved_path: Option<PathBuf>,
    max_history: usize,
}

impl EditorDocument {
    pub fn new(base: RgbaImage, source_path: Option<PathBuf>) -> Self {
        let saved_path = source_path.clone();
        Self {
            base,
            annotations: Vec::new(),
            crop: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            revision: 0,
            saved_revision: 0,
            source_path,
            saved_path,
            max_history: 64,
        }
    }

    /// Load a screenshot from disk (PNG/JPEG).
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let image = screenshot::load_image(path)?;
        Ok(Self::new(image, Some(path.to_path_buf())))
    }

    pub fn base(&self) -> &RgbaImage {
        &self.base
    }

    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    pub fn crop(&self) -> Option<Rect> {
        self.crop
    }

    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    pub fn saved_path(&self) -> Option<&Path> {
        self.saved_path.as_deref()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// Number of undo steps available (used in tests and tooltips).
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Full image rectangle (0,0,w,h).
    pub fn full_rect(&self) -> Rect {
        Rect::new(0, 0, self.base.width(), self.base.height())
    }

    /// The output rectangle after cropping.
    pub fn output_rect(&self) -> Rect {
        self.crop.unwrap_or_else(|| self.full_rect())
    }

    /// Output image dimensions after cropping.
    pub fn output_size(&self) -> (u32, u32) {
        let rect = self.output_rect();
        (rect.width, rect.height)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            annotations: self.annotations.clone(),
            crop: self.crop,
        }
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(self.snapshot());
        if self.undo_stack.len() > self.max_history {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    /// Add an annotation as one undoable step. Returns false for degenerate input.
    pub fn add_annotation(&mut self, annotation: Annotation) -> bool {
        if !annotation.is_meaningful() {
            return false;
        }
        self.push_undo();
        self.annotations.push(annotation);
        self.revision += 1;
        true
    }

    /// Set (or clear) the non-destructive crop rectangle.
    pub fn set_crop(&mut self, crop: Option<Rect>) -> Result<(), String> {
        let normalized = match crop {
            Some(rect) => {
                let full = self.full_rect();
                let rect = rect.clamp_to(&full);
                if rect.is_empty() || rect.width < 4 || rect.height < 4 {
                    return Err("crop area must be at least 4×4 pixels inside the screenshot".to_string());
                }
                if rect.width != crop.unwrap().width || rect.height != crop.unwrap().height {
                    return Err("crop area must lie entirely inside the screenshot".to_string());
                }
                if rect == full { None } else { Some(rect) }
            }
            None => None,
        };
        if normalized == self.crop {
            return Ok(());
        }
        self.push_undo();
        self.crop = normalized;
        self.revision += 1;
        Ok(())
    }

    pub fn clear_annotations(&mut self) {
        if self.annotations.is_empty() {
            return;
        }
        self.push_undo();
        self.annotations.clear();
        self.revision += 1;
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.redo_stack.push(current);
        self.annotations = previous.annotations;
        self.crop = previous.crop;
        self.revision += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.undo_stack.push(current);
        self.annotations = next.annotations;
        self.crop = next.crop;
        self.revision += 1;
        true
    }

    /// Render the final image (crop applied, pixelation first, then vector
    /// annotations in insertion order). Never mutates the document.
    pub fn render(&self) -> RgbaImage {
        let out = self.output_rect();
        let mut canvas = if out == self.full_rect() {
            self.base.clone()
        } else {
            image::imageops::crop_imm(&self.base, out.x as u32, out.y as u32, out.width, out.height)
                .to_image()
        };
        self.render_annotations_onto(&mut canvas, out.x as f32, out.y as f32);
        canvas
    }

    /// Render only the annotation layers onto an existing cropped canvas whose
    /// top-left corresponds to full-image coordinate `(dx, dy)`.
    pub fn render_annotations_onto(&self, canvas: &mut RgbaImage, dx: f32, dy: f32) {
        // Privacy pixelation always operates on the base image before vectors.
        for annotation in &self.annotations {
            if let ShapeKind::Pixelate { rect, block } = &annotation.kind {
                render::pixelate_region(canvas, rect.x - dx, rect.y - dy, rect.width, rect.height, *block);
            }
        }
        for annotation in &self.annotations {
            let color = annotation.color;
            let width = annotation.width.max(0.5);
            match &annotation.kind {
                ShapeKind::Rect(rect) => {
                    render::stroke_rect(
                        canvas,
                        rect.x - dx,
                        rect.y - dy,
                        rect.width,
                        rect.height,
                        width,
                        color,
                    );
                }
                ShapeKind::Ellipse(rect) => {
                    render::stroke_ellipse(
                        canvas,
                        rect.x - dx,
                        rect.y - dy,
                        rect.width,
                        rect.height,
                        width,
                        color,
                    );
                }
                ShapeKind::Arrow { from, to } => {
                    render_arrow(canvas, *from, *to, width, color, dx, dy);
                }
                ShapeKind::Pen { points } => {
                    let translated: Vec<(f32, f32)> = points.iter().map(|(x, y)| (x - dx, y - dy)).collect();
                    render::stroke_polyline(canvas, &translated, width, color);
                }
                ShapeKind::Highlight { points } => {
                    let translated: Vec<(f32, f32)> = points.iter().map(|(x, y)| (x - dx, y - dy)).collect();
                    let stroke_width = (width * HIGHLIGHT_WIDTH_FACTOR).max(14.0);
                    render::stroke_polyline(canvas, &translated, stroke_width, color);
                }
                ShapeKind::Text { pos, text, size } => {
                    render::draw_text_pill(canvas, text, pos.0 - dx, pos.1 - dy, *size, color);
                }
                ShapeKind::Pixelate { .. } => {}
            }
        }
    }

    /// Render and save as PNG or JPEG, updating the saved path and clean state.
    pub fn save_to(&mut self, path: &Path, format: ScreenshotFormat, jpeg_quality: u8) -> Result<(), String> {
        let image = self.render();
        screenshot::save_image(&image, path, format, jpeg_quality)?;
        self.saved_path = Some(path.to_path_buf());
        self.saved_revision = self.revision;
        Ok(())
    }

    /// Render and copy to the clipboard.
    pub fn copy_to_clipboard(&self) -> Result<(), String> {
        let image = self.render();
        screenshot::copy_to_clipboard(&image)
    }
}

fn render_arrow(
    canvas: &mut RgbaImage,
    from: (f32, f32),
    to: (f32, f32),
    width: f32,
    color: [u8; 4],
    dx: f32,
    dy: f32,
) {
    let (ax, ay) = (from.0 - dx, from.1 - dy);
    let (bx, by) = (to.0 - dx, to.1 - dy);
    let vx = bx - ax;
    let vy = by - ay;
    let len = (vx * vx + vy * vy).sqrt();
    if len < 1.0 {
        return;
    }
    let (ux, uy) = (vx / len, vy / len);
    let head_len = (width * 4.8).clamp(16.0, 56.0).min(len * 0.65);
    let head_angle = 0.52f32; // ~30 degrees per wing
    let base_angle = (-uy).atan2(-ux);
    let wing1 = (
        bx + head_len * (base_angle + head_angle).cos(),
        by + head_len * (base_angle + head_angle).sin(),
    );
    let wing2 = (
        bx + head_len * (base_angle - head_angle).cos(),
        by + head_len * (base_angle - head_angle).sin(),
    );
    // Shaft stops a little short of the tip so the head stays crisp.
    let shaft_end = (bx - ux * head_len * 0.35, by - uy * head_len * 0.35);
    render::stroke_polyline(canvas, &[(ax, ay), shaft_end], width, color);
    render::stroke_polyline(canvas, &[wing1, (bx, by), wing2], width, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn gradient_base(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, Rgba([(x * 3 % 256) as u8, (y * 5 % 256) as u8, 100, 255]));
            }
        }
        img
    }

    fn checker_base(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                img.put_pixel(x, y, Rgba([v, v, v, 255]));
            }
        }
        img
    }

    fn changed(a: &RgbaImage, b: &RgbaImage) -> usize {
        a.pixels().zip(b.pixels()).filter(|(p, q)| p != q).count()
    }

    #[test]
    fn new_document_is_clean_and_full_size() {
        let doc = EditorDocument::new(gradient_base(200, 120), None);
        assert!(!doc.is_dirty());
        assert_eq!(doc.output_size(), (200, 120));
        assert_eq!(doc.full_rect(), Rect::new(0, 0, 200, 120));
        assert!(!doc.can_undo() && !doc.can_redo());
        assert_eq!(doc.render().dimensions(), (200, 120));
    }

    #[test]
    fn add_annotation_is_undoable_and_redoable() {
        let mut doc = EditorDocument::new(gradient_base(200, 120), None);
        let ann = Annotation::rect(FRect::new(20.0, 20.0, 60.0, 40.0), COLOR_CORAL, 4.0);
        assert!(doc.add_annotation(ann.clone()));
        assert!(doc.is_dirty());
        assert_eq!(doc.annotations().len(), 1);
        assert!(doc.can_undo() && !doc.can_redo());
        let r1 = doc.revision();
        assert!(doc.undo());
        assert_eq!(doc.annotations().len(), 0);
        assert!(doc.can_redo());
        assert!(doc.revision() > r1);
        assert!(doc.redo());
        assert_eq!(doc.annotations(), &[ann]);
        assert!(!doc.redo());
        assert!(doc.undo());
        assert!(!doc.undo());
    }

    #[test]
    fn degenerate_annotations_are_rejected_without_history() {
        let mut doc = EditorDocument::new(gradient_base(100, 100), None);
        assert!(!doc.add_annotation(Annotation::rect(
            FRect::new(0.0, 0.0, 1.0, 50.0),
            COLOR_CORAL,
            3.0
        )));
        assert!(!doc.add_annotation(Annotation::ellipse(
            FRect::new(0.0, 0.0, 50.0, 0.0),
            COLOR_CORAL,
            3.0
        )));
        assert!(!doc.add_annotation(Annotation::arrow((10.0, 10.0), (11.0, 11.0), COLOR_CORAL, 3.0)));
        assert!(!doc.add_annotation(Annotation::pen(vec![], COLOR_CORAL, 3.0)));
        assert!(!doc.add_annotation(Annotation::pen(vec![(5.0, 5.0), (5.1, 5.1)], COLOR_CORAL, 3.0)));
        assert!(!doc.add_annotation(Annotation::text((10.0, 10.0), "   ", COLOR_WHITE, 20.0)));
        assert!(!doc.add_annotation(Annotation::pixelate(FRect::new(0.0, 0.0, 1.0, 40.0))));
        assert!(doc.annotations().is_empty());
        assert!(!doc.is_dirty());
        assert!(!doc.can_undo());
        // A single pen dot is meaningful.
        assert!(doc.add_annotation(Annotation::pen(vec![(5.0, 5.0)], COLOR_CORAL, 3.0)));
    }

    #[test]
    fn render_draws_each_vector_tool_and_keeps_base_elsewhere() {
        let base = gradient_base(240, 160);
        let mut doc = EditorDocument::new(base.clone(), None);
        assert!(doc.add_annotation(Annotation::rect(
            FRect::new(10.0, 10.0, 50.0, 40.0),
            COLOR_CORAL,
            4.0
        )));
        assert!(doc.add_annotation(Annotation::ellipse(
            FRect::new(80.0, 10.0, 50.0, 40.0),
            COLOR_WHITE,
            4.0
        )));
        assert!(doc.add_annotation(Annotation::arrow((10.0, 100.0), (90.0, 100.0), COLOR_CYAN, 4.0)));
        assert!(doc.add_annotation(Annotation::pen(
            vec![(120.0, 100.0), (160.0, 100.0), (180.0, 120.0)],
            COLOR_GREEN,
            5.0
        )));
        assert!(doc.add_annotation(Annotation::highlight(vec![(120.0, 30.0), (200.0, 30.0)], 4.0)));
        assert!(doc.add_annotation(Annotation::text((10.0, 130.0), "Reelix label", COLOR_WHITE, 20.0)));
        let out = doc.render();
        assert_eq!(out.dimensions(), (240, 160));
        // Rect top edge at y=10 is coral.
        let edge = out.get_pixel(35, 10).0;
        assert!(edge[0] > 180 && edge[1] < 150, "rect edge {edge:?}");
        // Ellipse top edge at y=10 x=105 is white-ish.
        let top = out.get_pixel(105, 10).0;
        assert!(top[0] > 200 && top[1] > 200, "ellipse edge {top:?}");
        // Arrow shaft at y=100 x=50 is cyan.
        let shaft = out.get_pixel(50, 100).0;
        assert!(shaft[2] > 180, "arrow shaft {shaft:?}");
        // Arrowhead wing passes near (80, 94): changed pixel above the shaft.
        assert_ne!(
            out.get_pixel(80, 94).0,
            base.get_pixel(80, 94).0,
            "arrow head should cover area near tip"
        );
        // Pen at (140,100) is green.
        let pen = out.get_pixel(140, 100).0;
        assert!(pen[1] > 170, "pen {pen:?}");
        // Highlight is visible but translucent at (160,30): brighter than base, not pure yellow.
        let hl = out.get_pixel(160, 30).0;
        let hl_base = base.get_pixel(160, 30).0;
        assert!(
            hl[0] > hl_base[0] && hl[2] < hl_base[2],
            "highlight {hl:?} vs base {hl_base:?}"
        );
        assert!(hl[0] < 255);
        // Text area changed.
        assert!(changed(&out, &base) > 1_000);
        // Far corner untouched.
        assert_eq!(out.get_pixel(230, 150).0, base.get_pixel(230, 150).0);
    }

    #[test]
    fn crop_render_size_translation_and_validation() {
        let base = gradient_base(200, 120);
        let mut doc = EditorDocument::new(base.clone(), None);
        assert!(doc.set_crop(Some(Rect::new(20, 10, 100, 80))).is_ok());
        assert_eq!(doc.output_size(), (100, 80));
        assert_eq!(doc.output_rect(), Rect::new(20, 10, 100, 80));
        let cropped = doc.render();
        assert_eq!(cropped.dimensions(), (100, 80));
        assert_eq!(cropped.get_pixel(0, 0).0, base.get_pixel(20, 10).0);
        assert_eq!(cropped.get_pixel(99, 79).0, base.get_pixel(119, 89).0);

        // Annotation in full-image coordinates is shifted by the crop offset.
        assert!(doc.add_annotation(Annotation::rect(
            FRect::new(40.0, 30.0, 20.0, 20.0),
            COLOR_CORAL,
            4.0
        )));
        let out = doc.render();
        // Full-image rect (40,30)-(60,50) maps to output (20,20)-(40,40) after the crop offset.
        let top_edge = out.get_pixel(30, 20).0;
        assert!(
            top_edge[0] > 180 && top_edge[1] < 150,
            "translated rect edge {top_edge:?}"
        );
        assert_eq!(
            out.get_pixel(30, 10).0,
            base.get_pixel(50, 20).0,
            "above rect stays base"
        );

        // Invalid crops are rejected and do not alter state or history.
        let before = doc.revision();
        assert!(doc.set_crop(Some(Rect::new(150, 0, 100, 50))).is_err());
        assert!(doc.set_crop(Some(Rect::new(0, 0, 2, 50))).is_err());
        assert!(doc.set_crop(Some(Rect::new(-5, 0, 20, 20))).is_err());
        assert_eq!(doc.revision(), before);
        assert_eq!(doc.crop(), Some(Rect::new(20, 10, 100, 80)));

        // Clearing resets to full size.
        doc.set_crop(None).unwrap();
        assert_eq!(doc.output_size(), (200, 120));
        // Setting crop equal to full image is normalized to None.
        doc.set_crop(Some(Rect::new(0, 0, 200, 120))).unwrap();
        assert_eq!(doc.crop(), None);
    }

    #[test]
    fn crop_and_annotations_share_undo_history() {
        let mut doc = EditorDocument::new(gradient_base(200, 120), None);
        doc.add_annotation(Annotation::rect(
            FRect::new(10.0, 10.0, 30.0, 30.0),
            COLOR_CORAL,
            3.0,
        ));
        doc.set_crop(Some(Rect::new(0, 0, 100, 100))).unwrap();
        assert_eq!(doc.output_size(), (100, 100));
        assert!(doc.undo());
        assert_eq!(doc.crop(), None);
        assert_eq!(doc.annotations().len(), 1);
        assert!(doc.undo());
        assert!(doc.annotations().is_empty());
        assert!(doc.redo());
        assert!(doc.redo());
        assert_eq!(doc.crop(), Some(Rect::new(0, 0, 100, 100)));
        assert_eq!(doc.annotations().len(), 1);
        // A new edit clears the redo stack.
        doc.undo();
        doc.add_annotation(Annotation::ellipse(
            FRect::new(5.0, 5.0, 20.0, 20.0),
            COLOR_WHITE,
            2.0,
        ));
        assert!(!doc.can_redo());
    }

    #[test]
    fn pixelation_runs_before_vectors_and_respects_crop() {
        let base = checker_base(120, 100);
        let mut doc = EditorDocument::new(base.clone(), None);
        assert!(doc.add_annotation(Annotation::pixelate(FRect::new(10.0, 10.0, 48.0, 48.0))));
        let mosaic = doc.render();
        // First block becomes uniform gray.
        let block = mosaic.get_pixel(10, 10).0;
        assert!(block[0] > 100 && block[0] < 155, "{block:?}");
        assert_eq!(mosaic.get_pixel(11, 11).0, block);

        // A red box drawn afterwards stays sharp inside the pixelated area.
        assert!(doc.add_annotation(Annotation::rect(
            FRect::new(20.0, 30.0, 20.0, 10.0),
            [255, 0, 0, 255],
            3.0
        )));
        let out = doc.render();
        let red = out.get_pixel(30, 30).0;
        assert!(
            red[0] > 200 && red[1] < 60 && red[2] < 60,
            "vector should be sharp over mosaic: {red:?}"
        );

        // Cropping translates the pixelated region.
        doc.set_crop(Some(Rect::new(10, 10, 48, 48))).unwrap();
        let cropped = doc.render();
        assert_eq!(cropped.dimensions(), (48, 48));
        let cblock = cropped.get_pixel(0, 0).0;
        assert!(
            cblock[0] > 100 && cblock[0] < 155,
            "cropped mosaic block {cblock:?}"
        );
        assert_eq!(cropped.get_pixel(1, 1).0, cblock);
    }

    #[test]
    fn save_png_and_jpeg_updates_state() {
        let dir = std::env::temp_dir().join(format!("reelix-editor-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = EditorDocument::new(gradient_base(120, 80), None);
        assert!(!doc.is_dirty());
        assert!(doc.add_annotation(Annotation::rect(
            FRect::new(10.0, 10.0, 40.0, 30.0),
            COLOR_CORAL,
            4.0
        )));
        assert!(doc.is_dirty());
        let png_path = dir.join("edited.png");
        doc.save_to(&png_path, ScreenshotFormat::Png, 92).unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(doc.saved_path(), Some(png_path.as_path()));
        assert_eq!(doc.saved_path().unwrap(), png_path.as_path());
        let reloaded = screenshot::load_image(&png_path).unwrap();
        assert_eq!(reloaded.dimensions(), (120, 80));
        assert_eq!(reloaded.as_raw(), doc.render().as_raw());

        // Further edits make the document dirty again; saving as JPEG works too.
        assert!(doc.undo());
        assert!(doc.is_dirty());
        let jpg_path = dir.join("edited.jpg");
        doc.save_to(&jpg_path, ScreenshotFormat::Jpeg, 90).unwrap();
        assert!(!doc.is_dirty());
        let jpg = screenshot::load_image(&jpg_path).unwrap();
        assert_eq!(jpg.dimensions(), (120, 80));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn from_path_loads_existing_screenshot_as_clean() {
        let dir = std::env::temp_dir().join(format!("reelix-editor-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("shot.png");
        screenshot::save_image(&gradient_base(64, 48), &path, ScreenshotFormat::Png, 90).unwrap();
        let doc = EditorDocument::from_path(&path).unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(doc.output_size(), (64, 48));
        assert_eq!(doc.saved_path(), Some(path.as_path()));
        assert!(EditorDocument::from_path(&dir.join("missing.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_annotations_is_one_undo_step() {
        let mut doc = EditorDocument::new(gradient_base(80, 80), None);
        doc.add_annotation(Annotation::rect(
            FRect::new(5.0, 5.0, 20.0, 20.0),
            COLOR_CORAL,
            2.0,
        ));
        doc.add_annotation(Annotation::ellipse(
            FRect::new(30.0, 30.0, 20.0, 20.0),
            COLOR_WHITE,
            2.0,
        ));
        doc.clear_annotations();
        assert!(doc.annotations().is_empty());
        assert!(doc.undo());
        assert_eq!(doc.annotations().len(), 2);
        doc.clear_annotations();
        doc.clear_annotations(); // no-op: no extra history
        assert_eq!(doc.undo_depth(), 3);
    }

    #[test]
    fn history_depth_is_bounded() {
        let mut doc = EditorDocument::new(gradient_base(40, 40), None);
        for i in 0..80 {
            let x = (i % 20) as f32;
            doc.add_annotation(Annotation::rect(FRect::new(x, 5.0, 8.0, 8.0), COLOR_CORAL, 2.0));
        }
        assert_eq!(doc.undo_depth(), 64);
        for _ in 0..100 {
            doc.undo();
        }
        assert_eq!(
            doc.annotations().len(),
            16,
            "oldest 16 edits fall off the bounded stack"
        );
    }

    #[test]
    fn tool_metadata_is_complete() {
        let mut labels = std::collections::HashSet::new();
        for tool in Tool::ALL {
            assert!(!tool.label().is_empty() && !tool.glyph().is_empty() && !tool.hint().is_empty());
            assert_eq!(tool.shortcut().len(), 1);
            assert!(labels.insert(tool.label()), "duplicate label for {tool:?}");
        }
        assert!(!Tool::Highlight.uses_color() && !Tool::Pixelate.uses_color() && !Tool::Crop.uses_color());
        assert!(Tool::Arrow.uses_color());
        assert!(!Tool::Crop.is_annotation());
    }

    #[test]
    fn frect_helpers() {
        let r = FRect::from_corners(30.0, 40.0, 10.0, 20.0);
        assert_eq!(r, FRect::new(10.0, 20.0, 20.0, 20.0));
        assert_eq!(r.center(), (20.0, 30.0));
        assert!(r.contains(10.0, 20.0) && !r.contains(30.0, 30.0));
        assert_eq!(r.to_rect_i32(), Rect::new(10, 20, 20, 20));
        assert_eq!(r.translated(5.0, -5.0), FRect::new(15.0, 15.0, 20.0, 20.0));
    }
}

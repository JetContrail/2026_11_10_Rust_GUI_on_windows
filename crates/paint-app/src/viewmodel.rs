use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paint_domain::ports::PersistenceError;
use paint_domain::{
    CanvasSize, Color, DEFAULT_HISTORY_LIMIT, Document, DomainError, DrawOp, EditCommand, History,
    LayerContent, LayerId, PixelRect, Point, RasterImage, StrokeWidth, TextSize, Underlay,
};
use paint_engine::{
    FontLibrary, LayerCache, RenderOptions, bake_ops, baked_size, compose_visible, content_bounds,
    crop, ops_data_size,
};
use paint_tools::{ToolController, ToolEvent, ToolKind, ToolSettings};

use crate::Services;

/// Error reported to the user by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    Domain(DomainError),
    Persistence(PersistenceError),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Domain(e) => e.fmt(f),
            Self::Persistence(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for AppError {}

impl From<DomainError> for AppError {
    fn from(e: DomainError) -> Self {
        Self::Domain(e)
    }
}

impl From<PersistenceError> for AppError {
    fn from(e: PersistenceError) -> Self {
        Self::Persistence(e)
    }
}

/// What a PNG export contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportMode {
    /// All visible layers composed (transparent where nothing is drawn).
    VisibleLayers,
    /// Drawing layers only, background transparent.
    DrawingOnly,
}

/// Font family selected by default when installed.
pub const DEFAULT_FONT: &str = "Yu Gothic UI";

/// Text being typed with the text tool (not yet committed).
#[derive(Debug, Clone, PartialEq)]
pub struct TextDraft {
    /// Top-left corner of the text in canvas coordinates.
    pub origin: Point,
    pub text: String,
}

/// The image of the last cut / copy and where it was taken from.
#[derive(Debug, Clone)]
struct CopiedImage {
    image: Arc<RasterImage>,
    x: u32,
    y: u32,
    /// What pasting it adds: the content without transparent margins
    /// (shared by every paste).
    content: Option<(PixelRect, Arc<RasterImage>)>,
}

/// `image` without its transparent margins and where that part is inside
/// `image`; `None` when it is fully transparent.
fn trim_transparent(image: &Arc<RasterImage>) -> Option<(PixelRect, Arc<RasterImage>)> {
    let bounds = content_bounds(image)?;
    if bounds == PixelRect::new(0, 0, image.width(), image.height()) {
        return Some((bounds, Arc::clone(image)));
    }
    Some((bounds, Arc::new(crop(image, bounds)?)))
}

impl CopiedImage {
    /// `true` when `other` is this image read back from the system
    /// clipboard. Only opaque pixels are compared because the clipboard may
    /// drop or premultiply alpha; an image without opaque pixels must match
    /// exactly.
    fn matches(&self, other: &RasterImage) -> bool {
        let pixels = self.image.pixels().as_chunks::<4>().0;
        if !pixels.iter().any(|p| p[3] == 255) {
            return *self.image == *other;
        }
        self.image.size() == other.size()
            && self
                .image
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .zip(other.pixels().as_chunks::<4>().0)
                .all(|(a, b)| a[3] < 255 || a[..3] == b[..3])
    }
}

/// The ViewModel of the main window.
#[derive(Debug)]
pub struct PaintViewModel {
    services: Services,
    document: Document,
    history: History,
    tools: ToolController,
    render_options: RenderOptions,
    caches: BTreeMap<LayerId, LayerCache>,
    /// Incremented whenever the underlay image or canvas size changes.
    underlay_revision: u64,
    /// Ids of the states on the undo / redo stacks (for "modified" tracking).
    undo_states: Vec<u64>,
    redo_states: Vec<u64>,
    next_state: u64,
    saved_state: u64,
    project_path: Option<PathBuf>,
    text_draft: Option<TextDraft>,
    text_font: String,
    text_size: TextSize,
    copied: Option<CopiedImage>,
}

impl PaintViewModel {
    pub fn new(services: Services) -> Self {
        Self::with_document(services, Document::new(CanvasSize::DEFAULT))
    }

    pub fn with_document(services: Services, document: Document) -> Self {
        let render_options = RenderOptions {
            fonts: FontLibrary::new(Arc::clone(&services.fonts)),
            ..RenderOptions::default()
        };
        let mut vm = Self {
            services,
            document,
            history: History::new(DEFAULT_HISTORY_LIMIT),
            tools: ToolController::default(),
            render_options,
            caches: BTreeMap::new(),
            underlay_revision: 0,
            undo_states: Vec::new(),
            redo_states: Vec::new(),
            next_state: 1,
            saved_state: 0,
            project_path: None,
            text_draft: None,
            text_font: DEFAULT_FONT.to_owned(),
            text_size: TextSize::default(),
            copied: None,
        };
        vm.bake_old_ops();
        vm.rebuild_all_caches();
        vm
    }

    // ----- state for the view -----

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn canvas(&self) -> CanvasSize {
        self.document.canvas()
    }

    /// Display raster of a vector layer (committed content + preview).
    pub fn layer_cache(&self, id: LayerId) -> Option<&LayerCache> {
        self.caches.get(&id)
    }

    /// Area of a vector layer changed since the last call (for partial
    /// texture updates).
    pub fn take_layer_dirty(&mut self, id: LayerId) -> Option<PixelRect> {
        self.caches.get_mut(&id).and_then(LayerCache::take_dirty)
    }

    pub fn underlay_image(&self) -> Option<&Arc<paint_domain::RasterImage>> {
        self.document.underlay_layer().and_then(|l| l.image())
    }

    pub const fn underlay_revision(&self) -> u64 {
        self.underlay_revision
    }

    pub const fn tool(&self) -> ToolKind {
        self.tools.tool()
    }

    pub const fn tool_settings(&self) -> ToolSettings {
        self.tools.settings()
    }

    pub fn selection(&self) -> Option<PixelRect> {
        self.tools.selection()
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo_len(&self) -> usize {
        self.history.undo_len()
    }

    pub fn redo_len(&self) -> usize {
        self.history.redo_len()
    }

    pub fn project_path(&self) -> Option<&Path> {
        self.project_path.as_deref()
    }

    /// `true` when the document differs from the last saved/opened state.
    pub fn is_modified(&self) -> bool {
        self.current_state() != self.saved_state
    }

    // ----- tool settings -----

    pub fn select_tool(&mut self, tool: ToolKind) {
        // Leaving the text tool keeps what was typed.
        let _ = self.commit_text();
        let events = self.tools.set_tool(tool);
        // Switching tools only cancels previews; it never commits.
        let _ = self.apply_tool_events(events);
    }

    pub fn set_color(&mut self, color: Color) {
        self.tools.settings_mut().color = color;
        self.refresh_text_preview();
    }

    pub fn set_pen_width(&mut self, width: StrokeWidth) {
        self.tools.settings_mut().pen_width = width;
    }

    pub fn set_eraser_width(&mut self, width: StrokeWidth) {
        self.tools.settings_mut().eraser_width = width;
    }

    // ----- text tool -----

    /// Installed font families for the font selection UI.
    pub fn font_families(&self) -> Vec<String> {
        self.render_options.fonts.family_names()
    }

    pub fn text_font(&self) -> &str {
        &self.text_font
    }

    pub fn set_text_font(&mut self, family: &str) {
        family.clone_into(&mut self.text_font);
        self.refresh_text_preview();
    }

    pub fn text_size(&self) -> TextSize {
        self.text_size
    }

    pub fn set_text_size(&mut self, size: TextSize) {
        self.text_size = size;
        self.refresh_text_preview();
    }

    /// Render options (fonts) shared with previews in the view.
    pub fn render_options(&self) -> &RenderOptions {
        &self.render_options
    }

    pub fn text_draft(&self) -> Option<&TextDraft> {
        self.text_draft.as_ref()
    }

    /// Replaces the text being typed (preview only, not undoable yet).
    pub fn set_text_draft(&mut self, text: &str) {
        if let Some(draft) = &mut self.text_draft {
            text.clone_into(&mut draft.text);
            self.refresh_text_preview();
        }
    }

    /// Commits the text being typed as one undoable operation. Empty text
    /// is discarded. Returns whether a draft was active.
    pub fn commit_text(&mut self) -> Result<bool, AppError> {
        let Some(op) = self.text_op() else {
            return Ok(self.cancel_text());
        };
        self.text_draft = None;
        self.commit(Document::DRAWING_LAYER, op)?;
        Ok(true)
    }

    /// Discards the text being typed. Returns whether a draft was active.
    pub fn cancel_text(&mut self) -> bool {
        let active = self.text_draft.take().is_some();
        if active && let Some(cache) = self.caches.get_mut(&Document::DRAWING_LAYER) {
            cache.clear_preview();
        }
        active
    }

    fn text_op(&self) -> Option<DrawOp> {
        let draft = self.text_draft.as_ref()?;
        let op = DrawOp::Text {
            text: draft.text.clone(),
            origin: draft.origin,
            size: self.text_size,
            color: self.tools.settings().color,
            font: self.text_font.clone(),
        };
        op.is_valid().then_some(op)
    }

    fn refresh_text_preview(&mut self) {
        if self.text_draft.is_none() {
            return;
        }
        let op = self.text_op();
        if let Some(cache) = self.caches.get_mut(&Document::DRAWING_LAYER) {
            match op {
                Some(op) => cache.set_preview(&op),
                None => cache.clear_preview(),
            }
        }
    }

    // ----- pointer / keyboard input (canvas coordinates) -----

    /// Shift modifier state (straight-line segment while drawing).
    pub fn set_shift(&mut self, shift: bool) {
        self.tools.set_shift(shift);
    }

    pub fn pointer_pressed(&mut self, p: Point) -> Result<(), AppError> {
        if self.tools.tool() == ToolKind::Text {
            // A click outside an open text box commits it; otherwise it
            // opens a new text box at `p`.
            if !self.commit_text()? && p.is_finite() {
                self.text_draft = Some(TextDraft {
                    origin: p,
                    text: String::new(),
                });
            }
            return Ok(());
        }
        let events = self.tools.press(p, self.canvas());
        self.apply_tool_events(events)
    }

    pub fn pointer_dragged(&mut self, p: Point) -> Result<(), AppError> {
        let events = self.tools.drag(p, self.canvas());
        self.apply_tool_events(events)
    }

    pub fn pointer_released(&mut self, p: Point) -> Result<(), AppError> {
        let events = self.tools.release(p, self.canvas());
        self.apply_tool_events(events)
    }

    /// Cancels the pointer gesture and any text being typed.
    pub fn cancel_gesture(&mut self) {
        self.cancel_text();
        let events = self.tools.cancel();
        let _ = self.apply_tool_events(events);
    }

    /// Delete key: erase the selected rectangle on the drawing layer.
    pub fn delete_selection(&mut self) -> Result<(), AppError> {
        match self.tools.delete_selection() {
            Some(event) => self.apply_tool_events(vec![event]),
            None => Ok(()),
        }
    }

    /// Esc key. Also cancels moving the selection.
    pub fn clear_selection(&mut self) {
        let events = self.tools.cancel_move();
        let _ = self.apply_tool_events(events);
        let _ = self.tools.clear_selection();
    }

    // ----- cut / copy / paste and moving the selection -----

    /// Right button pressed at `p`: starts moving the selected drawing
    /// content when `p` is inside the selection (then dragged / released
    /// with [`Self::pointer_dragged`] / [`Self::pointer_released`]).
    /// Returns whether a move started.
    pub fn secondary_pressed(&mut self, p: Point) -> Result<bool, AppError> {
        if self.text_draft.is_some() || self.tools.is_active() {
            return Ok(false);
        }
        let events = self.tools.secondary_press(p, self.canvas());
        self.apply_tool_events(events)?;
        Ok(self.tools.is_active())
    }

    /// Ctrl+C: the selected pixels of the drawing layer (`None` without a
    /// selection). Text being typed is committed first so that it is
    /// included. The image and its position are remembered so that pasting
    /// it back puts it at the same place.
    pub fn copy_selection(&mut self) -> Result<Option<RasterImage>, AppError> {
        self.commit_text()?;
        let events = self.tools.cancel();
        self.apply_tool_events(events)?;
        let Some(rect) = self.selection().filter(|r| !r.is_empty()) else {
            return Ok(None);
        };
        let image = self
            .caches
            .get(&Document::DRAWING_LAYER)
            .and_then(|cache| crop(cache.raster(), rect));
        if let Some(image) = &image {
            let image = Arc::new(image.clone());
            self.copied = Some(CopiedImage {
                content: trim_transparent(&image),
                image,
                x: rect.x,
                y: rect.y,
            });
        }
        Ok(image)
    }

    /// Ctrl+X: copies the selection, then makes it transparent (one undo
    /// step). The selection is kept. `Ok(None)` without a selection.
    pub fn cut_selection(&mut self) -> Result<Option<RasterImage>, AppError> {
        let Some(image) = self.copy_selection()? else {
            return Ok(None);
        };
        if let Some(event) = self.tools.delete_selection() {
            self.apply_tool_events(vec![event])?;
        }
        Ok(Some(image))
    }

    /// Ctrl+V: draws `image` on the drawing layer (one undo step) and
    /// selects the pasted area. The image of the last cut / copy goes back
    /// to its original position; other images go to `fallback` (the top-left
    /// of the visible area). Parts outside the canvas are clipped.
    pub fn paste_image(
        &mut self,
        image: RasterImage,
        fallback: (i32, i32),
    ) -> Result<(), AppError> {
        self.commit_text()?;
        let events = self.tools.cancel();
        self.apply_tool_events(events)?;
        let area = PixelRect::new(0, 0, image.width(), image.height());
        let ((x, y), content) = match &self.copied {
            Some(c) if c.matches(&image) => ((c.x as i32, c.y as i32), c.content.clone()),
            _ => (fallback, trim_transparent(&Arc::new(image))),
        };
        // Transparent margins are not stored; a fully transparent image
        // only selects its area.
        if let Some((bounds, image)) = content {
            let op = DrawOp::Image {
                x: x + bounds.x as i32,
                y: y + bounds.y as i32,
                image,
            };
            self.commit(Document::DRAWING_LAYER, op)?;
        }
        let events = self
            .tools
            .select(Some(area.translated(x, y, self.canvas())));
        self.apply_tool_events(events.into_iter().collect())
    }

    // ----- layers -----

    pub fn set_layer_visible(&mut self, id: LayerId, visible: bool) -> Result<(), AppError> {
        Ok(self.document.set_layer_visible(id, visible)?)
    }

    // ----- undo / redo -----

    pub fn undo(&mut self) -> Result<bool, AppError> {
        self.cancel_gesture();
        let Some(command) = self.history.undo(&mut self.document)?.cloned() else {
            return Ok(false);
        };
        if let Some(state) = self.undo_states.pop() {
            self.redo_states.push(state);
        }
        match command {
            EditCommand::AddOp { layer, .. } => self.rebuild_cache(layer),
            EditCommand::ReplaceUnderlay { .. } => self.rebuild_all_caches(),
        }
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool, AppError> {
        self.cancel_gesture();
        let Some(command) = self.history.redo(&mut self.document)?.cloned() else {
            return Ok(false);
        };
        if let Some(state) = self.redo_states.pop() {
            self.undo_states.push(state);
        }
        match command {
            EditCommand::AddOp { layer, op } => {
                if let Some(cache) = self.caches.get_mut(&layer) {
                    cache.commit(&op);
                }
            }
            EditCommand::ReplaceUnderlay { .. } => self.rebuild_all_caches(),
        }
        Ok(true)
    }

    // ----- files -----

    /// Loads PNG/JPEG/BMP as the underlay. The canvas takes the image size;
    /// drawings are kept (top-left anchored). Undoable.
    pub fn import_image(&mut self, path: &Path) -> Result<(), AppError> {
        self.cancel_gesture();
        let image = self.services.image_importer.import(path)?;
        let after = Underlay {
            canvas: image.size(),
            image: Some(Arc::new(image)),
        };
        let before = self.document.underlay();
        self.execute(EditCommand::ReplaceUnderlay { before, after })?;
        self.tools.clear_selection();
        self.rebuild_all_caches();
        Ok(())
    }

    /// Saves to `path` and remembers it as the project path.
    pub fn save_project_as(&mut self, path: &Path) -> Result<(), AppError> {
        self.cancel_gesture();
        self.services.project_store.save(path, &self.document)?;
        self.project_path = Some(path.to_owned());
        self.saved_state = self.current_state();
        Ok(())
    }

    /// Saves to the current project path. Returns `Ok(false)` when there
    /// is none yet (the UI then asks for a path).
    pub fn save_project(&mut self) -> Result<bool, AppError> {
        match self.project_path.clone() {
            Some(path) => self.save_project_as(&path).map(|()| true),
            None => Ok(false),
        }
    }

    /// Opens a project. On failure the current document is unchanged.
    pub fn open_project(&mut self, path: &Path) -> Result<(), AppError> {
        let document = self.services.project_store.load(path)?;
        self.cancel_gesture();
        self.tools.clear_selection();
        self.document = document;
        self.history.clear();
        self.undo_states.clear();
        self.redo_states.clear();
        self.bake_old_ops();
        self.saved_state = 0;
        self.project_path = Some(path.to_owned());
        self.rebuild_all_caches();
        Ok(())
    }

    /// Writes a PNG (alpha channel preserved).
    pub fn export_png(&self, path: &Path, mode: ExportMode) -> Result<(), AppError> {
        let image = self.render_export(mode);
        self.services.image_exporter.export_png(path, &image)?;
        Ok(())
    }

    /// The image [`Self::export_png`] would write.
    pub fn render_export(&self, mode: ExportMode) -> paint_domain::RasterImage {
        compose_visible(&self.document, &self.render_options, |layer| match mode {
            ExportMode::VisibleLayers => true,
            ExportMode::DrawingOnly => matches!(layer.content, LayerContent::Vector { .. }),
        })
    }

    // ----- internals -----

    fn current_state(&self) -> u64 {
        self.undo_states.last().copied().unwrap_or(0)
    }

    fn execute(&mut self, command: EditCommand) -> Result<(), AppError> {
        self.history.execute(&mut self.document, command)?;
        self.undo_states.push(self.next_state);
        self.next_state += 1;
        self.redo_states.clear();
        self.bake_old_ops();
        Ok(())
    }

    /// Bakes the operations undo can no longer remove into the base image
    /// of their layer once they use more memory than one canvas (#42) and
    /// than the base image would grow by. The displayed pixels do not
    /// change, so the caches stay valid.
    fn bake_old_ops(&mut self) {
        let threshold = self.document.canvas().pixel_count() * 4;
        let layers: Vec<LayerId> = self.document.layers().iter().map(|l| l.id).collect();
        for id in layers {
            let count = self.history.bakeable_ops(&self.document, id);
            let Some(old) = self.document.ops(id).and_then(|ops| ops.get(..count)) else {
                continue;
            };
            // Text drawn with a substitute font must stay text: it looks
            // right again on a PC that has the font.
            let fonts = &self.render_options.fonts;
            let count = old
                .iter()
                .position(|op| {
                    matches!(op, DrawOp::Text { font, text, .. } if !fonts.can_render(font, text))
                })
                .unwrap_or(count);
            let old = &old[..count];
            let data_size = ops_data_size(old);
            if data_size <= threshold {
                continue;
            }
            let options = &self.render_options;
            let base = self.document.layer(id).and_then(|l| l.base());
            let old_base = base.map_or(0, |b| b.pixels().len());
            let new_base = baked_size(base.map(Arc::as_ref), old, options)
                .map_or(0, |size| size.pixel_count() * 4);
            if data_size > new_base.saturating_sub(old_base) {
                // Only fails for raster layers, which have no operations.
                let _ = self
                    .document
                    .bake_ops(id, count, |base, ops| bake_ops(base, ops, options));
            }
        }
    }

    fn apply_tool_events(&mut self, events: Vec<ToolEvent>) -> Result<(), AppError> {
        let layer = Document::DRAWING_LAYER;
        for event in events {
            match event {
                ToolEvent::Preview(op) => {
                    if let Some(cache) = self.caches.get_mut(&layer) {
                        cache.set_preview(&op);
                    }
                }
                ToolEvent::CancelPreview => {
                    if let Some(cache) = self.caches.get_mut(&layer) {
                        cache.clear_preview();
                    }
                }
                ToolEvent::Commit(op) => self.commit(layer, op)?,
                ToolEvent::Selection(_) => {}
            }
        }
        Ok(())
    }

    fn commit(&mut self, layer: LayerId, op: DrawOp) -> Result<(), AppError> {
        let result = self.execute(EditCommand::AddOp {
            layer,
            op: op.clone(),
        });
        if let Some(cache) = self.caches.get_mut(&layer) {
            match result {
                Ok(()) => cache.commit(&op),
                Err(_) => cache.clear_preview(),
            }
        }
        result
    }

    fn rebuild_cache(&mut self, id: LayerId) {
        let canvas = self.document.canvas();
        if let Some(cache) = self.caches.get_mut(&id)
            && let Some(layer) = self.document.layer(id)
            && let Some(ops) = layer.ops()
        {
            cache.rebuild(canvas, layer.base().map(Arc::as_ref), ops);
        }
    }

    fn rebuild_all_caches(&mut self) {
        let canvas = self.document.canvas();
        let options = self.render_options.clone();
        self.caches = self
            .document
            .layers()
            .iter()
            .filter_map(|layer| {
                let ops = layer.ops()?;
                let mut cache = LayerCache::new(canvas, options.clone());
                cache.rebuild(canvas, layer.base().map(Arc::as_ref), ops);
                Some((layer.id, cache))
            })
            .collect();
        self.underlay_revision += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use paint_domain::RasterImage;
    use paint_domain::ports::{ImageExporter, ImageImporter, ProjectStore};

    use super::*;

    /// In-memory adapters standing in for the file system.
    #[derive(Debug, Default)]
    struct Memory {
        projects: Mutex<HashMap<PathBuf, Document>>,
        images: Mutex<HashMap<PathBuf, RasterImage>>,
    }

    #[derive(Debug, Clone, Default)]
    struct Fake(Arc<Memory>);

    impl ProjectStore for Fake {
        fn save(&self, path: &Path, document: &Document) -> Result<(), PersistenceError> {
            if path.to_string_lossy().contains("readonly") {
                return Err(PersistenceError::Io("denied".to_owned()));
            }
            self.0
                .projects
                .lock()
                .unwrap()
                .insert(path.into(), document.clone());
            Ok(())
        }
        fn load(&self, path: &Path) -> Result<Document, PersistenceError> {
            self.0
                .projects
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| PersistenceError::Io("not found".to_owned()))
        }
    }

    impl ImageImporter for Fake {
        fn import(&self, path: &Path) -> Result<RasterImage, PersistenceError> {
            self.0
                .images
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| PersistenceError::Io("not found".to_owned()))
        }
    }

    impl ImageExporter for Fake {
        fn export_png(&self, path: &Path, image: &RasterImage) -> Result<(), PersistenceError> {
            self.0
                .images
                .lock()
                .unwrap()
                .insert(path.into(), image.clone());
            Ok(())
        }
    }

    const CANVAS: CanvasSize = CanvasSize {
        width: 64,
        height: 48,
    };
    const RED: Color = Color::rgb(255, 0, 0);

    fn vm() -> (PaintViewModel, Fake) {
        let fake = Fake::default();
        let services = Services {
            project_store: Box::new(fake.clone()),
            image_importer: Box::new(fake.clone()),
            image_exporter: Box::new(fake.clone()),
            fonts: Arc::new(paint_domain::ports::NoFonts),
        };
        let mut vm = PaintViewModel::with_document(services, Document::new(CANVAS));
        vm.set_color(RED);
        (vm, fake)
    }

    fn pixel(vm: &PaintViewModel, x: u32, y: u32) -> Color {
        vm.layer_cache(Document::DRAWING_LAYER)
            .unwrap()
            .raster()
            .pixel(x, y)
            .unwrap()
    }

    fn line(vm: &mut PaintViewModel, from: (f32, f32), to: (f32, f32)) {
        vm.pointer_pressed(Point::new(from.0, from.1)).unwrap();
        vm.pointer_dragged(Point::new(to.0, to.1)).unwrap();
        vm.pointer_released(Point::new(to.0, to.1)).unwrap();
    }

    fn ops(vm: &PaintViewModel) -> usize {
        vm.document().ops(Document::DRAWING_LAYER).unwrap().len()
    }

    #[test]
    fn ops_are_not_baked_when_the_base_would_use_more_memory() {
        // Two canvas-sized images hidden far outside the canvas.
        let image = |x, y| DrawOp::Image {
            x,
            y,
            image: Arc::new(RasterImage::filled(CANVAS, RED)),
        };
        let (mut vm, fake) = vm();
        let path = PathBuf::from("hidden.paint");
        for (x, y, baked) in [(3000, 3000, false), (0, 0, true)] {
            let mut doc = Document::new(CANVAS);
            for _ in 0..2 {
                doc.push_op(Document::DRAWING_LAYER, image(x, y)).unwrap();
            }
            fake.save(&path, &doc).unwrap();
            vm.open_project(&path).unwrap();
            assert_eq!(ops(&vm), if baked { 0 } else { 2 });
        }
    }

    #[test]
    fn text_in_a_missing_font_is_not_baked() {
        let image = |red| DrawOp::Image {
            x: 0,
            y: 0,
            image: Arc::new(RasterImage::filled(CANVAS, Color::rgb(red, 0, 0))),
        };
        let text = DrawOp::Text {
            text: "abc".to_owned(),
            origin: Point::new(1.0, 1.0),
            size: TextSize::default(),
            color: RED,
            font: "Not Installed".to_owned(),
        };
        let mut doc = Document::new(CANVAS);
        for op in [image(1), image(2), text.clone(), image(3), image(4)] {
            doc.push_op(Document::DRAWING_LAYER, op).unwrap();
        }
        let (mut vm, fake) = vm();
        let path = PathBuf::from("text.paint");
        fake.save(&path, &doc).unwrap();
        vm.open_project(&path).unwrap();
        let ops = vm.document().ops(Document::DRAWING_LAYER).unwrap();
        assert_eq!(ops, [text, image(3), image(4)]);
    }

    #[test]
    fn shift_drag_commits_one_straight_segment() {
        let (mut vm, _) = vm();
        vm.pointer_pressed(Point::new(0.0, 10.0)).unwrap();
        vm.set_shift(true);
        vm.pointer_dragged(Point::new(20.0, 30.0)).unwrap();
        vm.pointer_released(Point::new(40.0, 10.0)).unwrap();
        vm.set_shift(false);
        assert_eq!(vm.undo_len(), 1);
        let img = vm.render_export(ExportMode::DrawingOnly);
        assert!(img.pixel(20, 10).unwrap().a > 0, "on the straight line");
        assert_eq!(img.pixel(20, 30).unwrap().a, 0, "detour not drawn");
    }

    #[test]
    fn drawing_previews_then_commits() {
        let (mut vm, _) = vm();
        vm.pointer_pressed(Point::new(10.5, 10.5)).unwrap();
        vm.pointer_dragged(Point::new(30.5, 10.5)).unwrap();
        assert_eq!(pixel(&vm, 20, 10), RED, "preview is visible");
        assert_eq!(ops(&vm), 0, "preview is not committed");
        vm.pointer_released(Point::new(30.5, 10.5)).unwrap();
        assert_eq!(ops(&vm), 1);
        assert!(vm.can_undo());
        assert!(vm.is_modified());
        assert!(vm.take_layer_dirty(Document::DRAWING_LAYER).is_some());
        assert!(vm.take_layer_dirty(Document::DRAWING_LAYER).is_none());
    }

    #[test]
    fn cancel_removes_preview() {
        let (mut vm, _) = vm();
        vm.pointer_pressed(Point::new(10.5, 10.5)).unwrap();
        vm.cancel_gesture();
        assert_eq!(pixel(&vm, 10, 10), Color::TRANSPARENT);
        assert_eq!(ops(&vm), 0);
    }

    #[test]
    fn undo_redo_updates_document_and_display() {
        let (mut vm, _) = vm();
        line(&mut vm, (5.5, 5.5), (20.5, 5.5));
        vm.select_tool(ToolKind::Eraser);
        vm.set_eraser_width(StrokeWidth::Px8);
        line(&mut vm, (12.5, 5.5), (12.5, 5.5));
        assert_eq!(pixel(&vm, 12, 5), Color::TRANSPARENT);

        assert!(vm.undo().unwrap());
        assert_eq!(pixel(&vm, 12, 5), RED);
        assert!(vm.undo().unwrap());
        assert_eq!(pixel(&vm, 6, 5), Color::TRANSPARENT);
        assert!(!vm.undo().unwrap());
        assert!(!vm.is_modified());

        assert!(vm.redo().unwrap());
        assert_eq!(pixel(&vm, 12, 5), RED);
        assert!(vm.redo().unwrap());
        assert_eq!(pixel(&vm, 12, 5), Color::TRANSPARENT);
        assert!(!vm.redo().unwrap());
    }

    #[test]
    fn supports_more_than_fifty_undo_and_redo() {
        let (mut vm, _) = vm();
        for i in 0..60 {
            let x = i as f32 + 0.5;
            line(&mut vm, (x, 1.5), (x, 1.5));
        }
        for _ in 0..60 {
            assert!(vm.undo().unwrap());
        }
        assert_eq!(ops(&vm), 0);
        for _ in 0..60 {
            assert!(vm.redo().unwrap());
        }
        assert_eq!(ops(&vm), 60);
        assert_eq!(pixel(&vm, 59, 1), RED);
    }

    #[test]
    fn new_edit_after_undo_clears_redo() {
        let (mut vm, _) = vm();
        line(&mut vm, (1.5, 1.5), (5.5, 1.5));
        vm.undo().unwrap();
        line(&mut vm, (1.5, 9.5), (5.5, 9.5));
        assert!(!vm.can_redo());
    }

    #[test]
    fn range_erase_with_delete_is_undoable() {
        let (mut vm, _) = vm();
        vm.set_pen_width(StrokeWidth::Px16);
        line(&mut vm, (0.0, 24.0), (64.0, 24.0));
        vm.select_tool(ToolKind::Select);
        line(&mut vm, (10.0, 0.0), (30.0, 48.0));
        assert_eq!(vm.selection(), Some(PixelRect::new(10, 0, 20, 48)));
        vm.delete_selection().unwrap();
        assert_eq!(pixel(&vm, 20, 24), Color::TRANSPARENT);
        assert_eq!(pixel(&vm, 5, 24), RED);
        vm.undo().unwrap();
        assert_eq!(pixel(&vm, 20, 24), RED);
        vm.clear_selection();
        vm.delete_selection().unwrap();
        assert_eq!(ops(&vm), 1, "Delete without selection does nothing");
    }

    #[test]
    fn import_image_sets_underlay_and_canvas_and_is_undoable() {
        let (mut vm, fake) = vm();
        line(&mut vm, (1.5, 1.5), (5.5, 1.5));
        let size = CanvasSize::new(100, 30).unwrap();
        fake.0
            .images
            .lock()
            .unwrap()
            .insert("bg.png".into(), RasterImage::filled(size, Color::WHITE));
        let revision = vm.underlay_revision();
        vm.import_image(Path::new("bg.png")).unwrap();
        assert_eq!(vm.canvas(), size);
        assert!(vm.underlay_revision() > revision);
        assert!(vm.underlay_image().is_some());
        assert_eq!(pixel(&vm, 3, 1), RED, "drawing is kept");
        vm.undo().unwrap();
        assert_eq!(vm.canvas(), CANVAS);
        assert!(vm.underlay_image().is_none());
        vm.redo().unwrap();
        assert_eq!(vm.canvas(), size);
    }

    #[test]
    fn failed_import_keeps_document() {
        let (mut vm, _) = vm();
        assert!(vm.import_image(Path::new("missing.png")).is_err());
        assert_eq!(vm.canvas(), CANVAS);
        assert!(!vm.can_undo());
    }

    #[test]
    fn save_and_open_round_trip() {
        let (mut vm, _) = vm();
        assert!(!vm.save_project().unwrap(), "no path yet");
        line(&mut vm, (1.5, 1.5), (5.5, 1.5));
        vm.save_project_as(Path::new("a.paint")).unwrap();
        assert!(!vm.is_modified());
        assert_eq!(vm.project_path(), Some(Path::new("a.paint")));
        let saved = vm.document().clone();

        line(&mut vm, (1.5, 9.5), (5.5, 9.5));
        assert!(vm.is_modified());
        vm.open_project(Path::new("a.paint")).unwrap();
        assert_eq!(vm.document(), &saved);
        assert!(!vm.is_modified());
        assert!(!vm.can_undo(), "history is reset on open");
        assert_eq!(pixel(&vm, 3, 1), RED);
        assert_eq!(pixel(&vm, 3, 9), Color::TRANSPARENT);
    }

    #[test]
    fn modified_flag_follows_undo_to_saved_state() {
        let (mut vm, _) = vm();
        line(&mut vm, (1.5, 1.5), (5.5, 1.5));
        vm.save_project_as(Path::new("a.paint")).unwrap();
        line(&mut vm, (1.5, 9.5), (5.5, 9.5));
        vm.undo().unwrap();
        assert!(!vm.is_modified());
        vm.undo().unwrap();
        assert!(vm.is_modified());
        vm.redo().unwrap();
        assert!(!vm.is_modified());
        assert!(vm.save_project().unwrap());
    }

    #[test]
    fn failed_save_and_open_keep_state() {
        let (mut vm, _) = vm();
        line(&mut vm, (1.5, 1.5), (5.5, 1.5));
        assert!(vm.save_project_as(Path::new("readonly/a.paint")).is_err());
        assert!(vm.is_modified());
        assert_eq!(vm.project_path(), None);
        let before = vm.document().clone();
        assert!(vm.open_project(Path::new("missing.paint")).is_err());
        assert_eq!(vm.document(), &before);
        assert!(vm.can_undo());
    }

    #[test]
    fn export_modes() {
        let (mut vm, fake) = vm();
        let mut bg = RasterImage::filled(CANVAS, Color::WHITE);
        bg.set_pixel(0, 0, Color::BLACK);
        fake.0.images.lock().unwrap().insert("bg.png".into(), bg);
        vm.import_image(Path::new("bg.png")).unwrap();
        line(&mut vm, (10.5, 10.5), (10.5, 10.5));

        let all = vm.render_export(ExportMode::VisibleLayers);
        assert_eq!(all.pixel(0, 0), Some(Color::BLACK));
        assert_eq!(all.pixel(10, 10), Some(RED));
        let drawing = vm.render_export(ExportMode::DrawingOnly);
        assert_eq!(drawing.pixel(0, 0), Some(Color::TRANSPARENT));
        assert_eq!(drawing.pixel(10, 10), Some(RED));

        vm.set_layer_visible(Document::UNDERLAY_LAYER, false)
            .unwrap();
        assert_eq!(
            vm.render_export(ExportMode::VisibleLayers).pixel(0, 0),
            Some(Color::TRANSPARENT)
        );

        vm.export_png(Path::new("out.png"), ExportMode::DrawingOnly)
            .unwrap();
        assert_eq!(
            fake.0.images.lock().unwrap()["out.png".as_ref() as &Path],
            drawing
        );
    }

    #[test]
    fn tool_settings_are_exposed() {
        let (mut vm, _) = vm();
        vm.select_tool(ToolKind::Eraser);
        vm.set_pen_width(StrokeWidth::Px32);
        assert_eq!(vm.tool(), ToolKind::Eraser);
        assert_eq!(vm.tool_settings().pen_width, StrokeWidth::Px32);
        assert_eq!(vm.tool_settings().color, RED);
    }

    #[test]
    fn errors_are_displayable() {
        let e = AppError::from(PersistenceError::Io("x".to_owned()));
        assert!(e.to_string().contains('x'));
        assert!(
            !AppError::from(DomainError::NoUnderlayLayer)
                .to_string()
                .is_empty()
        );
    }

    fn text_ops(vm: &PaintViewModel) -> Vec<DrawOp> {
        vm.document()
            .ops(Document::DRAWING_LAYER)
            .unwrap()
            .iter()
            .filter(|op| matches!(op, DrawOp::Text { .. }))
            .cloned()
            .collect()
    }

    #[test]
    fn text_tool_click_type_commit_is_one_undo_step() {
        let (mut vm, _) = vm();
        vm.select_tool(ToolKind::Text);
        vm.set_text_font("Some Font");
        vm.set_text_size(TextSize::new(123).unwrap());
        vm.pointer_pressed(Point::new(5.0, 6.0)).unwrap();
        vm.pointer_released(Point::new(5.0, 6.0)).unwrap();
        let draft = vm.text_draft().unwrap();
        assert_eq!(draft.origin, Point::new(5.0, 6.0));
        vm.set_text_draft("日本語\nEnglish");
        assert_eq!(vm.undo_len(), 0, "typing is not undoable yet");
        assert!(vm.commit_text().unwrap());
        assert!(vm.text_draft().is_none());
        assert_eq!(vm.undo_len(), 1);
        assert_eq!(
            text_ops(&vm),
            [DrawOp::Text {
                text: "日本語\nEnglish".to_owned(),
                origin: Point::new(5.0, 6.0),
                size: TextSize::new(123).unwrap(),
                color: RED,
                font: "Some Font".to_owned(),
            }]
        );
        assert!(vm.undo().unwrap());
        assert!(text_ops(&vm).is_empty());
        assert!(vm.redo().unwrap());
        assert_eq!(text_ops(&vm).len(), 1);
    }

    #[test]
    fn click_outside_commits_and_cancel_or_empty_text_discards() {
        let (mut vm, _) = vm();
        vm.select_tool(ToolKind::Text);
        vm.pointer_pressed(Point::new(1.0, 1.0)).unwrap();
        vm.set_text_draft("a");
        // Click elsewhere commits instead of opening a new box.
        vm.pointer_pressed(Point::new(30.0, 30.0)).unwrap();
        assert!(vm.text_draft().is_none());
        assert_eq!(vm.undo_len(), 1);

        vm.pointer_pressed(Point::new(30.0, 30.0)).unwrap();
        vm.set_text_draft("cancelled");
        assert!(vm.cancel_text());
        assert!(vm.text_draft().is_none());

        vm.pointer_pressed(Point::new(30.0, 30.0)).unwrap();
        assert!(vm.commit_text().unwrap(), "empty draft was active");
        assert_eq!(vm.undo_len(), 1, "empty text is not committed");

        vm.pointer_pressed(Point::new(2.0, 2.0)).unwrap();
        vm.set_text_draft("kept");
        vm.select_tool(ToolKind::Pen);
        assert_eq!(vm.undo_len(), 2, "switching tools commits");
        assert!(!vm.cancel_text());
    }

    #[test]
    fn font_families_come_from_the_font_source() {
        let (vm, _) = vm();
        assert!(vm.font_families().is_empty());
        assert_eq!(vm.text_font(), DEFAULT_FONT);
        assert_eq!(vm.text_size(), TextSize::default());
    }

    fn select(vm: &mut PaintViewModel, from: (f32, f32), to: (f32, f32)) {
        vm.select_tool(ToolKind::Select);
        line(vm, from, to);
    }

    /// A red 8px dot centered on (10, 10).
    fn red_dot(vm: &mut PaintViewModel) {
        vm.set_pen_width(StrokeWidth::Px8);
        line(vm, (10.0, 10.0), (10.0, 10.0));
        assert_eq!(pixel(vm, 10, 10), RED);
    }

    #[test]
    fn copy_cut_and_paste_back_to_the_original_place() {
        let (mut vm, _) = vm();
        red_dot(&mut vm);
        select(&mut vm, (5.0, 5.0), (20.0, 20.0));
        let image = vm.copy_selection().unwrap().unwrap();
        assert_eq!(image.size(), CanvasSize::new(15, 15).unwrap());
        assert_eq!(image.pixel(5, 5), Some(RED));
        assert_eq!(vm.undo_len(), 1, "copy does not edit");

        assert_eq!(vm.cut_selection().unwrap(), Some(image.clone()));
        assert_eq!(vm.undo_len(), 2);
        assert_eq!(pixel(&vm, 10, 10), Color::TRANSPARENT);
        assert_eq!(vm.selection(), Some(PixelRect::new(5, 5, 15, 15)));

        vm.clear_selection();
        vm.paste_image(image, (40, 30)).unwrap();
        assert_eq!(vm.undo_len(), 3);
        assert_eq!(pixel(&vm, 10, 10), RED, "pasted at the copied position");
        assert_eq!(vm.selection(), Some(PixelRect::new(5, 5, 15, 15)));

        assert!(vm.undo().unwrap());
        assert_eq!(pixel(&vm, 10, 10), Color::TRANSPARENT);
        assert!(vm.undo().unwrap());
        assert_eq!(pixel(&vm, 10, 10), RED, "cut undone");
    }

    #[test]
    fn clipboard_round_trip_without_alpha_still_matches_the_copy() {
        let (mut vm, _) = vm();
        red_dot(&mut vm);
        select(&mut vm, (5.0, 5.0), (20.0, 20.0));
        let image = vm.copy_selection().unwrap().unwrap();
        // Clipboards without alpha turn transparent pixels opaque black.
        let opaque: Vec<u8> = image
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        let opaque = RasterImage::from_rgba(image.size(), opaque).unwrap();
        vm.cut_selection().unwrap();
        vm.paste_image(opaque, (40, 30)).unwrap();
        assert_eq!(pixel(&vm, 10, 10), RED);
        assert_eq!(pixel(&vm, 6, 6), Color::TRANSPARENT, "copied alpha kept");
    }

    #[test]
    fn external_image_is_pasted_at_fallback_and_clipped() {
        let (mut vm, _) = vm();
        let blue = Color::rgb(0, 0, 255);
        let image = RasterImage::filled(CanvasSize::new(10, 4).unwrap(), blue);
        vm.paste_image(image.clone(), (60, 2)).unwrap();
        assert_eq!(pixel(&vm, 60, 2), blue);
        assert_eq!(pixel(&vm, 63, 5), blue);
        assert_eq!(vm.selection(), Some(PixelRect::new(60, 2, 4, 4)));
        assert_eq!(vm.undo_len(), 1);
        assert_eq!(vm.canvas(), CANVAS, "canvas size unchanged");
    }

    #[test]
    fn cut_and_copy_without_selection_do_nothing() {
        let (mut vm, _) = vm();
        red_dot(&mut vm);
        assert_eq!(vm.copy_selection().unwrap(), None);
        assert_eq!(vm.cut_selection().unwrap(), None);
        assert_eq!(vm.undo_len(), 1);
    }

    #[test]
    fn right_drag_moves_selection_as_one_undo_step() {
        let (mut vm, _) = vm();
        red_dot(&mut vm);
        select(&mut vm, (5.0, 5.0), (16.0, 16.0));
        vm.select_tool(ToolKind::Pen);
        assert!(
            !vm.secondary_pressed(Point::new(40.0, 40.0)).unwrap(),
            "outside"
        );
        assert!(vm.secondary_pressed(Point::new(8.0, 8.0)).unwrap());
        vm.pointer_dragged(Point::new(28.0, 18.0)).unwrap();
        assert_eq!(pixel(&vm, 30, 20), RED, "preview at destination");
        assert_eq!(pixel(&vm, 10, 10), Color::TRANSPARENT, "source cleared");
        assert_eq!(vm.selection(), Some(PixelRect::new(25, 15, 11, 11)));
        assert_eq!(ops(&vm), 1);
        vm.pointer_released(Point::new(28.0, 18.0)).unwrap();
        assert_eq!(ops(&vm), 2, "one move operation");
        assert!(matches!(
            vm.document().ops(Document::DRAWING_LAYER).unwrap()[1],
            DrawOp::Move {
                rect: PixelRect {
                    x: 5,
                    y: 5,
                    width: 11,
                    height: 11
                },
                dx: 20,
                dy: 10
            }
        ));
        assert_eq!(vm.undo_len(), 2);
        assert_eq!(pixel(&vm, 30, 20), RED);
        assert_eq!(pixel(&vm, 10, 10), Color::TRANSPARENT);
        assert_eq!(vm.selection(), Some(PixelRect::new(25, 15, 11, 11)));

        // A second move uses the moved content.
        assert!(vm.secondary_pressed(Point::new(30.0, 20.0)).unwrap());
        vm.pointer_released(Point::new(20.0, 20.0)).unwrap();
        assert_eq!(pixel(&vm, 20, 20), RED);
        assert_eq!(pixel(&vm, 30, 20), Color::TRANSPARENT);

        assert!(vm.undo().unwrap());
        assert_eq!(pixel(&vm, 30, 20), RED);
        assert!(vm.undo().unwrap());
        assert_eq!(pixel(&vm, 10, 10), RED);
        assert_eq!(pixel(&vm, 30, 20), Color::TRANSPARENT);
        assert!(vm.redo().unwrap());
        assert_eq!(pixel(&vm, 30, 20), RED);
        assert_eq!(pixel(&vm, 10, 10), Color::TRANSPARENT);
    }

    #[test]
    fn cancelled_move_restores_the_content() {
        let (mut vm, _) = vm();
        red_dot(&mut vm);
        select(&mut vm, (5.0, 5.0), (16.0, 16.0));
        assert!(vm.secondary_pressed(Point::new(8.0, 8.0)).unwrap());
        vm.pointer_dragged(Point::new(28.0, 18.0)).unwrap();
        vm.cancel_gesture();
        assert_eq!(pixel(&vm, 10, 10), RED);
        assert_eq!(pixel(&vm, 30, 20), Color::TRANSPARENT);
        assert_eq!(vm.undo_len(), 1);
        assert_eq!(vm.selection(), Some(PixelRect::new(5, 5, 11, 11)));

        // Esc during the move cancels it; releasing afterwards does nothing.
        assert!(vm.secondary_pressed(Point::new(8.0, 8.0)).unwrap());
        vm.pointer_dragged(Point::new(28.0, 18.0)).unwrap();
        vm.clear_selection();
        vm.pointer_released(Point::new(28.0, 18.0)).unwrap();
        assert_eq!(pixel(&vm, 10, 10), RED);
        assert_eq!(pixel(&vm, 30, 20), Color::TRANSPARENT);
        assert_eq!(vm.undo_len(), 1);
        assert_eq!(vm.selection(), None);
    }

    #[test]
    fn copy_and_cut_include_text_being_typed() {
        let (mut vm, _) = vm();
        select(&mut vm, (0.0, 0.0), (60.0, 40.0));
        vm.select_tool(ToolKind::Text);
        vm.pointer_pressed(Point::new(5.0, 5.0)).unwrap();
        vm.pointer_released(Point::new(5.0, 5.0)).unwrap();
        vm.set_text_draft("A");
        let image = vm.copy_selection().unwrap().unwrap();
        assert!(vm.text_draft().is_none(), "text committed");
        assert_eq!(vm.undo_len(), 1);
        let drawn = vm.render_export(ExportMode::DrawingOnly);
        assert_eq!(
            image,
            crop(&drawn, PixelRect::new(0, 0, 60, 40)).unwrap(),
            "copy matches the committed layer"
        );
    }

    #[test]
    fn copy_without_opaque_pixels_does_not_match_other_images() {
        let (mut vm, _) = vm();
        select(&mut vm, (0.0, 0.0), (4.0, 4.0));
        let empty = vm.copy_selection().unwrap().unwrap();
        let blue = Color::rgb(0, 0, 255);
        let external = RasterImage::filled(empty.size(), blue);
        vm.paste_image(external, (30, 20)).unwrap();
        assert_eq!(pixel(&vm, 30, 20), blue, "external image at fallback");
        assert_eq!(vm.selection(), Some(PixelRect::new(30, 20, 4, 4)));
        vm.paste_image(empty, (50, 40)).unwrap();
        assert_eq!(
            vm.selection(),
            Some(PixelRect::new(0, 0, 4, 4)),
            "same image"
        );
    }

    fn image_ops(vm: &PaintViewModel) -> Vec<(i32, i32, Arc<RasterImage>)> {
        vm.document()
            .ops(Document::DRAWING_LAYER)
            .unwrap()
            .iter()
            .filter_map(|op| match op {
                DrawOp::Image { x, y, image } => Some((*x, *y, Arc::clone(image))),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn pasted_images_are_stored_without_transparent_margins() {
        let (mut vm, _) = vm();
        let mut external = RasterImage::transparent(CanvasSize::new(20, 10).unwrap());
        external.set_pixel(3, 4, RED);
        external.set_pixel(5, 6, RED);
        vm.paste_image(external, (10, 10)).unwrap();
        let images = image_ops(&vm);
        assert_eq!(images.len(), 1);
        assert_eq!((images[0].0, images[0].1), (13, 14));
        assert_eq!(images[0].2.size(), CanvasSize::new(3, 3).unwrap());
        assert_eq!(pixel(&vm, 15, 16), RED);
        assert_eq!(
            vm.selection(),
            Some(PixelRect::new(10, 10, 20, 10)),
            "whole area"
        );

        // Pasting the same copy twice shares its pixels.
        red_dot(&mut vm);
        select(&mut vm, (0.0, 0.0), (30.0, 30.0));
        let copy = vm.copy_selection().unwrap().unwrap();
        vm.paste_image(copy.clone(), (0, 0)).unwrap();
        vm.paste_image(copy, (0, 0)).unwrap();
        let images = image_ops(&vm);
        assert_eq!(images.len(), 3);
        assert!(Arc::ptr_eq(&images[1].2, &images[2].2));
    }
}

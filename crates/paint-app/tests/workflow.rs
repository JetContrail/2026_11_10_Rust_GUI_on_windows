//! Integration test of all non-GUI components wired together with the real
//! file-system adapters: ViewModel + Tools + Engine + Domain + Persistence.

#![allow(clippy::unwrap_used)] // test helpers outside #[test] fns
use std::path::Path;

use paint_app::{ExportMode, PaintViewModel, Services};
use paint_domain::ports::{ImageExporter, ImageImporter};
use paint_domain::{
    CanvasSize, Color, DEFAULT_HISTORY_LIMIT, Document, Point, RasterImage, StrokeWidth,
};
use paint_persistence::{FileImageImporter, JsonProjectStore, PngExporter, encode_png};
use paint_tools::ToolKind;

const BLUE: Color = Color::rgb(0, 0, 255);

fn new_vm() -> PaintViewModel {
    PaintViewModel::new(Services {
        project_store: Box::new(JsonProjectStore),
        image_importer: Box::new(FileImageImporter),
        image_exporter: Box::new(PngExporter),
        fonts: std::sync::Arc::new(paint_domain::ports::NoFonts),
    })
}

fn drag(vm: &mut PaintViewModel, points: &[(f32, f32)]) {
    let p = |(x, y): (f32, f32)| Point::new(x, y);
    vm.pointer_pressed(p(points[0])).unwrap();
    for &pt in &points[1..] {
        vm.pointer_dragged(p(pt)).unwrap();
    }
    vm.pointer_released(p(*points.last().unwrap())).unwrap();
}

fn drawing_pixel(vm: &PaintViewModel, x: u32, y: u32) -> Color {
    vm.layer_cache(Document::DRAWING_LAYER)
        .unwrap()
        .raster()
        .pixel(x, y)
        .unwrap()
}

#[test]
fn draw_save_reload_undo_redo_and_export() {
    let dir = tempfile::tempdir().unwrap();

    // Underlay image (PNG on disk).
    let bg_path = dir.path().join("underlay.png");
    let size = CanvasSize::new(200, 100).unwrap();
    std::fs::write(
        &bg_path,
        encode_png(&RasterImage::filled(size, Color::WHITE)).unwrap(),
    )
    .unwrap();

    let mut vm = new_vm();
    assert_eq!(vm.canvas(), CanvasSize::DEFAULT);
    vm.import_image(&bg_path).unwrap();
    assert_eq!(vm.canvas(), size);

    // Freehand pen, dot, eraser, range erase.
    vm.set_color(BLUE);
    vm.set_pen_width(StrokeWidth::Px4);
    drag(&mut vm, &[(10.0, 50.0), (60.0, 50.0), (110.0, 50.0)]);
    drag(&mut vm, &[(150.0, 20.0)]);
    vm.select_tool(ToolKind::Eraser);
    vm.set_eraser_width(StrokeWidth::Px8);
    drag(&mut vm, &[(30.0, 40.0), (30.0, 60.0)]);
    vm.select_tool(ToolKind::Select);
    drag(&mut vm, &[(90.0, 0.0), (120.0, 100.0)]);
    vm.delete_selection().unwrap();
    assert_eq!(drawing_pixel(&vm, 60, 50), BLUE);
    assert_eq!(drawing_pixel(&vm, 30, 50), Color::TRANSPARENT);
    assert_eq!(drawing_pixel(&vm, 100, 50), Color::TRANSPARENT);
    assert_eq!(drawing_pixel(&vm, 150, 20), BLUE);

    // Save and reload in a fresh ViewModel.
    let project = dir.path().join("work.paint");
    vm.save_project_as(&project).unwrap();
    let mut reloaded = new_vm();
    reloaded.open_project(&project).unwrap();
    assert_eq!(reloaded.document(), vm.document());
    assert_eq!(
        reloaded
            .layer_cache(Document::DRAWING_LAYER)
            .unwrap()
            .raster(),
        vm.layer_cache(Document::DRAWING_LAYER).unwrap().raster()
    );

    // Undo everything (4 ops + image import), then redo.
    for _ in 0..5 {
        assert!(vm.undo().unwrap());
    }
    assert_eq!(vm.canvas(), CanvasSize::DEFAULT);
    assert_eq!(drawing_pixel(&vm, 60, 50), Color::TRANSPARENT);
    for _ in 0..5 {
        assert!(vm.redo().unwrap());
    }
    assert_eq!(vm.document(), reloaded.document());
    assert!(!vm.is_modified());

    // Transparent PNG export round trip.
    let png = dir.path().join("drawing.png");
    vm.export_png(&png, ExportMode::DrawingOnly).unwrap();
    let exported = FileImageImporter.import(&png).unwrap();
    assert_eq!(exported.size(), size);
    assert_eq!(exported.pixel(0, 0), Some(Color::TRANSPARENT));
    assert_eq!(exported.pixel(60, 50), Some(BLUE));

    let flat = dir.path().join("flat.png");
    vm.export_png(&flat, ExportMode::VisibleLayers).unwrap();
    assert_eq!(
        FileImageImporter.import(&flat).unwrap().pixel(0, 0),
        Some(Color::WHITE)
    );
}

#[test]
fn invalid_files_report_errors_without_changing_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut vm = new_vm();
    drag(&mut vm, &[(10.0, 10.0)]);
    let before = vm.document().clone();

    let garbage = dir.path().join("garbage.paint");
    std::fs::write(&garbage, b"not json").unwrap();
    assert!(vm.open_project(&garbage).is_err());
    let not_image = dir.path().join("fake.png");
    std::fs::write(&not_image, b"not an image").unwrap();
    assert!(vm.import_image(&not_image).is_err());
    assert!(
        vm.save_project_as(&dir.path().join("no/dir/x.paint"))
            .is_err()
    );

    assert_eq!(vm.document(), &before);
    assert!(vm.undo().unwrap());
}

#[test]
fn exporter_writes_transparent_png_readable_by_importer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.png");
    let mut img = RasterImage::transparent(CanvasSize::new(4, 4).unwrap());
    img.set_pixel(1, 1, Color::rgba(1, 2, 3, 4));
    PngExporter.export_png(&path, &img).unwrap();
    assert_eq!(FileImageImporter.import(&path).unwrap(), img);
    assert!(Path::new(&path).exists());
}

#[test]
fn text_is_saved_and_reloaded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("text.paint");
    let mut vm = new_vm();
    vm.select_tool(ToolKind::Text);
    vm.set_color(BLUE);
    vm.set_text_size(paint_domain::TextSize::new(57).unwrap());
    vm.set_text_font("Meiryo");
    vm.pointer_pressed(Point::new(10.0, 20.0)).unwrap();
    vm.set_text_draft("こんにちは\nHello Ωμέγα Привет 你好 안녕");
    vm.commit_text().unwrap();
    vm.save_project_as(&path).unwrap();
    let before = vm
        .document()
        .ops(paint_domain::Document::DRAWING_LAYER)
        .unwrap()
        .to_vec();

    let mut reloaded = new_vm();
    reloaded.open_project(&path).unwrap();
    assert_eq!(
        reloaded
            .document()
            .ops(paint_domain::Document::DRAWING_LAYER)
            .unwrap(),
        before.as_slice()
    );
}

#[test]
fn cut_paste_and_move_are_saved_and_reloaded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cut.paint");
    let mut vm = new_vm();
    vm.set_color(BLUE);
    vm.set_pen_width(StrokeWidth::Px8);
    drag(&mut vm, &[(20.0, 20.0)]);

    vm.select_tool(ToolKind::Select);
    drag(&mut vm, &[(10.0, 10.0), (30.0, 30.0)]);
    let image = vm.copy_selection().unwrap().unwrap();
    vm.cut_selection().unwrap();
    assert_eq!(drawing_pixel(&vm, 20, 20).a, 0);
    // Both external and copied images go to the given top-left origin.
    let other = RasterImage::filled(CanvasSize::new(4, 4).unwrap(), Color::WHITE);
    vm.paste_image(other, (100, 50)).unwrap();
    vm.paste_image(image, (10, 10)).unwrap();
    assert_eq!(drawing_pixel(&vm, 20, 20), BLUE, "pasted at given origin");
    assert!(vm.secondary_pressed(Point::new(20.0, 20.0)).unwrap());
    vm.pointer_released(Point::new(60.0, 40.0)).unwrap();
    assert_eq!(drawing_pixel(&vm, 60, 40), BLUE);
    assert_eq!(drawing_pixel(&vm, 20, 20).a, 0);
    assert_eq!(drawing_pixel(&vm, 101, 51), Color::WHITE);
    vm.save_project_as(&path).unwrap();

    let mut reloaded = new_vm();
    reloaded.open_project(&path).unwrap();
    assert_eq!(reloaded.document(), vm.document());
    assert_eq!(
        reloaded.render_export(ExportMode::DrawingOnly),
        vm.render_export(ExportMode::DrawingOnly)
    );
}

fn ops_len(vm: &PaintViewModel) -> usize {
    vm.document().ops(Document::DRAWING_LAYER).unwrap().len()
}

fn has_base(vm: &PaintViewModel) -> bool {
    let layer = vm.document().layer(Document::DRAWING_LAYER).unwrap();
    layer.base().is_some()
}

fn write_underlay(path: &Path, width: u32, height: u32) {
    let size = CanvasSize::new(width, height).unwrap();
    let image = RasterImage::filled(size, Color::WHITE);
    std::fs::write(path, encode_png(&image).unwrap()).unwrap();
}

/// Pastes `count` different images of 100x100 px at `(i, i)`.
fn paste_many(vm: &mut PaintViewModel, count: i32) {
    for i in 0..count {
        let image = RasterImage::filled(
            CanvasSize::new(100, 100).unwrap(),
            Color::rgb((i % 256) as u8, 0, 0),
        );
        vm.paste_image(image, (i % 100, i % 100)).unwrap();
    }
}

#[test]
fn old_operations_are_baked_without_changing_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let small = dir.path().join("small.png");
    let large = dir.path().join("large.png");
    write_underlay(&small, 200, 200);
    write_underlay(&large, 400, 400);

    let mut vm = new_vm();
    vm.set_color(BLUE);
    vm.set_pen_width(StrokeWidth::Px8);
    drag(&mut vm, &[(350.0, 350.0)]); // hidden by the small underlay
    vm.import_image(&small).unwrap();

    // The first bake needs 13 images (the base includes the hidden dot),
    // later ones more than the 4 that fill one 200x200 canvas.
    let limit = DEFAULT_HISTORY_LIMIT;
    paste_many(&mut vm, limit as i32 + 20);
    assert!(has_base(&vm));
    assert!(ops_len(&vm) >= limit && ops_len(&vm) < limit + 5);

    // The incrementally updated display equals a full re-render.
    let before = vm.render_export(ExportMode::DrawingOnly);
    let shown = vm.layer_cache(Document::DRAWING_LAYER).unwrap().raster();
    assert_eq!(shown, &before);

    // Undo still works for the full history and redo restores everything.
    for _ in 0..limit {
        assert!(vm.undo().unwrap());
    }
    assert!(!vm.undo().unwrap());
    assert_eq!(drawing_pixel(&vm, 9, 9), Color::rgb(9, 0, 0));
    for _ in 0..limit {
        assert!(vm.redo().unwrap());
    }
    assert_eq!(vm.render_export(ExportMode::DrawingOnly), before);

    // Reloading bakes the rest; the picture stays the same and unmodified.
    let path = dir.path().join("baked.paint");
    vm.save_project_as(&path).unwrap();
    let mut reloaded = new_vm();
    reloaded.open_project(&path).unwrap();
    assert_eq!(ops_len(&reloaded), 0);
    assert!(!reloaded.is_modified());
    assert_eq!(reloaded.render_export(ExportMode::DrawingOnly), before);

    // Content hidden outside the canvas comes back with a larger underlay.
    for vm in [&mut vm, &mut reloaded] {
        vm.import_image(&large).unwrap();
        assert_eq!(drawing_pixel(vm, 350, 350), BLUE);
    }
}

#[test]
fn small_drawings_stay_vector() {
    let mut vm = new_vm();
    for i in 0..DEFAULT_HISTORY_LIMIT + 50 {
        drag(&mut vm, &[(i as f32, 10.0), (i as f32, 40.0)]);
    }
    assert!(!has_base(&vm));
    assert_eq!(ops_len(&vm), DEFAULT_HISTORY_LIMIT + 50);
}

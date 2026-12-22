use std::borrow::Cow;
use std::fmt;

use paint_domain::{CanvasSize, RasterImage};

/// Image clipboard used by cut / copy / paste (replaced by a fake in E2E
/// tests).
pub trait ImageClipboard: fmt::Debug {
    /// The image on the clipboard; `Ok(None)` when it holds no image.
    fn get_image(&mut self) -> Result<Option<RasterImage>, String>;
    fn set_image(&mut self, image: &RasterImage) -> Result<(), String>;
}

/// The system (Windows) clipboard, opened on first use. Images are
/// exchanged with other applications as bitmaps.
#[derive(Default)]
pub struct SystemClipboard {
    inner: Option<arboard::Clipboard>,
}

impl fmt::Debug for SystemClipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemClipboard")
            .field("open", &self.inner.is_some())
            .finish()
    }
}

impl SystemClipboard {
    fn open(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.inner.is_none() {
            self.inner = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
        }
        self.inner.as_mut().ok_or_else(String::new)
    }
}

impl ImageClipboard for SystemClipboard {
    fn get_image(&mut self) -> Result<Option<RasterImage>, String> {
        match self.open()?.get_image() {
            Ok(data) => image_from_rgba(data.width, data.height, data.bytes.into_owned()).map(Some),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set_image(&mut self, image: &RasterImage) -> Result<(), String> {
        let data = arboard::ImageData {
            width: image.width() as usize,
            height: image.height() as usize,
            bytes: Cow::Borrowed(image.pixels()),
        };
        self.open()?.set_image(data).map_err(|e| e.to_string())
    }
}

fn image_from_rgba(width: usize, height: usize, rgba: Vec<u8>) -> Result<RasterImage, String> {
    let dim = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    let size = CanvasSize::new(dim(width), dim(height)).map_err(|e| e.to_string())?;
    RasterImage::from_rgba(size, rgba).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_clipboard_rgba() {
        let image = image_from_rgba(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(
            image.pixel(1, 0),
            Some(paint_domain::Color::rgba(5, 6, 7, 8))
        );
        assert!(image_from_rgba(2, 1, vec![0; 4]).is_err());
        assert!(image_from_rgba(0, 1, Vec::new()).is_err());
        assert!(
            image_from_rgba(100_000, 1, Vec::new()).is_err(),
            "too large"
        );
    }
}

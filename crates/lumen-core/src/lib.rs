//! Lumen's image engine. No UI code lives here, so everything can be tested on its own.
//!
//! Pixels are stored in sparse 256x256 tiles of premultiplied RGBA8. Tiles are shared with `Arc`, so taking
//! an undo snapshot only copies pointers, and a tile is copied the first time it changes afterwards.
//! The compositor caches its output per tile and recomputes a tile only when one of the inputs that make it up
//! has changed, which it notices by comparing tile pointers - no dirty flags to forget.

pub mod adjust;
pub mod blend;
pub mod color;
pub mod composite;
pub mod document;
pub mod geom;
pub mod io;
pub mod layer;
pub mod raster;
pub mod selection;
pub mod tools;
pub mod transform;

pub use blend::BlendMode;
pub use document::{DocState, Document};
pub use geom::Rect;
pub use layer::{Layer, TextData};
pub use raster::{Raster, Tile, TILE};
pub use selection::{Mask, SelectOp};

/// Largest picture Lumen opens or creates (each side), and the largest total. Protects against "decompression
/// bomb" files that claim to be enormous.
pub const MAX_SIDE: u32 = 30_000;
pub const MAX_PIXELS: u64 = 400_000_000;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Format(String),
    TooBig(u32, u32),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Format(s) => write!(f, "{s}"),
            Error::TooBig(w, h) => write!(f, "The picture is too big ({w} × {h}). Lumen opens up to {MAX_SIDE} px a side."),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn check_size(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || (w as u64) * (h as u64) > MAX_PIXELS {
        return Err(Error::TooBig(w, h));
    }
    Ok(())
}

//! Chippy's engine, free of any UI: where music files live (folders,
//! archives, and files holding several tracks), decoding them to PCM,
//! reading their tags and finding their album art, the playlist, and the
//! settings.

pub mod archive;
pub mod art;
pub mod builtin_font;
pub mod complete;
pub mod decode;
pub mod files;
pub mod formats;
pub mod image;
pub mod lyrics;
pub mod meta;
pub mod notes;
pub mod pills;
pub mod playlist;
pub mod playlist_file;
pub mod psf;
pub mod replaygain;
pub mod roms;
pub mod settings;
pub mod smb;
pub mod vfs;

pub use decode::{open_decoder, DecodeOptions, Decoder};
pub use meta::TrackMeta;
pub use vfs::{Entry, EntryKind, Location, Node, TrackRef};

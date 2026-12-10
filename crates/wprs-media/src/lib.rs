//! WordPress media handling shared by the REST API and wp-admin:
//! MIME tables, upload file names, image sniffing and the image editor
//! operations used for intermediate sizes (wp-includes/functions.php,
//! formatting.php, media.php, class-wp-image-editor*.php and
//! wp-admin/includes/image.php).
//!
//! Image bytes written by the editor differ from PHP's GD/Imagick output
//! (SPEC §2.3); dimensions, file names and stored metadata are ported.
#[path = "formatting.rs"]
pub mod accents;
pub mod avif;
#[path = "media/client_side.rs"]
pub mod client_side;
#[path = "media/editor.rs"]
pub mod editor;
#[path = "media/embed.rs"]
pub mod embed;
#[path = "admin_includes/image.rs"]
pub mod exif;
pub mod filename;
pub mod getid3_av;
pub mod getid3_containers;
pub mod getid3_core;
mod getid3_ebml_ids;
pub mod getid3_extra;
pub mod getid3_flv;
pub mod getid3_handler;
pub mod getid3_lib;
pub mod getid3_modules;
pub mod getid3_tables;
#[path = "admin_includes/media.rs"]
pub mod id3;
pub mod image;
pub use wprs_mime as mime;
pub mod pclzip;
pub mod pclzip_archive;
pub mod pclzip_ops;
#[path = "media/srcset.rs"]
pub mod srcset;
pub mod storage;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    /// A WordPress branch this port does not implement yet.
    Unsupported(String),
    /// A filesystem or codec failure.
    Io(String),
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(what) => write!(f, "not implemented: {what}"),
            Self::Io(what) => write!(f, "media I/O error: {what}"),
        }
    }
}

impl std::error::Error for MediaError {}

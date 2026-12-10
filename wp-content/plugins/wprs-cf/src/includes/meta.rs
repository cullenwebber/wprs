//! includes/Meta/: the `SCF\Meta\MetaLocation` classes that read and write
//! values per object type. `acf_get_meta_instance()` maps a decoded type to
//! one of these; WooOrder belongs to the Commerce integration lane.

pub mod meta_location;
pub mod option;
pub mod user;

/// `acf_get_meta_instance( $type )`: the registered location types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaInstance {
    /// `SCF\Meta\Post`, `Term`, `Comment` (plain `MetaLocation`).
    Plain(crate::wp::meta::MetaType),
    /// `SCF\Meta\User`.
    User,
    /// `SCF\Meta\Option`.
    Option,
}

pub fn acf_get_meta_instance(ty: &str) -> Option<MetaInstance> {
    use crate::wp::meta::MetaType;
    Some(match ty {
        "post" => MetaInstance::Plain(MetaType::Post),
        "term" => MetaInstance::Plain(MetaType::Term),
        "comment" => MetaInstance::Plain(MetaType::Comment),
        "user" => MetaInstance::User,
        "option" => MetaInstance::Option,
        _ => return None,
    })
}

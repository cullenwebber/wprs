//! Granular per-package translation update selection and deferral (WordPress 7.2).
//!
//! Pure, storage-independent logic matching WordPress 7.2's:
//! - `wp_get_translation_update_id()`
//! - `wp_get_deferred_translation_updates()`
//! - `wp_process_translation_update_selection()`

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A single available translation package update (core, plugin, or theme).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationPackage {
    /// Package type: `"core"`, `"plugin"`, or `"theme"`.
    #[serde(rename = "type")]
    pub update_type: String,
    /// Package slug (e.g. `"default"`, `"akismet"`, `"twentytwentyfive"`).
    pub slug: String,
    /// Locale code (e.g. `"fr_FR"`, `"de_DE"`, `"ja"`).
    pub language: String,
    /// Target version string (e.g. `"7.2"`, `"5.3.2"`).
    pub version: String,
    /// Optional download package URL.
    #[serde(default)]
    pub package: String,
}

impl TranslationPackage {
    /// Computes the stable WordPress 7.2 translation update identifier:
    /// `md5( wp_json_encode( { type, slug, language, version } ) )`.
    pub fn id(&self) -> String {
        translation_update_id(&self.update_type, &self.slug, &self.language, &self.version)
    }
}

/// Display row for `update-core.php`'s granular Translations table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationUpdateItem {
    pub id: String,
    #[serde(rename = "type")]
    pub update_type: String,
    pub slug: String,
    pub name: String,
    pub language: String,
    pub language_code: String,
    pub version: String,
    pub checked: bool,
    pub deferred: bool,
}

/// Result of processing a submitted translation update form selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslationSelectionOutcome {
    /// Form contained no currently available update IDs (equivalent to PHP `false`).
    /// Stored deferrals are left unchanged.
    NoValidUpdates,
    /// All updates in the form were unchecked and deferred (equivalent to PHP `array()`).
    AllDeferred,
    /// Selected updates to install, preserving their form/available order.
    Selected(Vec<(String, TranslationPackage)>),
}

/// Computes WordPress 7.2's `wp_get_translation_update_id( $update )`.
pub fn translation_update_id(
    update_type: &str,
    slug: &str,
    language: &str,
    version: &str,
) -> String {
    #[derive(Serialize)]
    struct IdPayload<'a> {
        #[serde(rename = "type")]
        update_type: &'a str,
        slug: &'a str,
        language: &'a str,
        version: &'a str,
    }
    let json = serde_json::to_string(&IdPayload {
        update_type,
        slug,
        language,
        version,
    })
    .unwrap_or_default();
    md5_hex(json.as_bytes())
}

/// Processes a submitted translation update selection, returning the outcome and the
/// updated set of deferred translation update IDs.
///
/// Mirrors WordPress 7.2 `wp_process_translation_update_selection()`:
/// - Only currently available updates included in `form_ids` can be selected or deferred.
/// - Previously deferred updates outside `form_ids` stay deferred.
/// - Newly available updates outside `form_ids` are left unchanged (not deferred).
/// - If `form_ids` contains no currently available updates, returns `NoValidUpdates`
///   and leaves `current_deferred` unchanged.
pub fn process_translation_selection(
    available: &[TranslationPackage],
    current_deferred: &BTreeSet<String>,
    form_ids: &[String],
    selected_ids: &[String],
) -> (TranslationSelectionOutcome, BTreeSet<String>) {
    if form_ids.is_empty() {
        return (
            TranslationSelectionOutcome::NoValidUpdates,
            current_deferred.clone(),
        );
    }

    let available_by_id: BTreeMap<String, TranslationPackage> = available
        .iter()
        .map(|pkg| (pkg.id(), pkg.clone()))
        .collect();

    let form_set: BTreeSet<&str> = form_ids.iter().map(String::as_str).collect();
    let in_form: Vec<(String, TranslationPackage)> = available
        .iter()
        .filter_map(|pkg| {
            let id = pkg.id();
            form_set.contains(id.as_str()).then_some((id, pkg.clone()))
        })
        .collect();

    if in_form.is_empty() {
        return (
            TranslationSelectionOutcome::NoValidUpdates,
            current_deferred.clone(),
        );
    }

    let selected_set: BTreeSet<&str> = selected_ids.iter().map(String::as_str).collect();
    let mut selected = Vec::new();
    let mut newly_deferred = BTreeSet::new();

    for (id, pkg) in &in_form {
        if selected_set.contains(id.as_str()) {
            selected.push((id.clone(), pkg.clone()));
        } else {
            newly_deferred.insert(id.clone());
        }
    }

    // Keep previously deferred updates that are still currently available and NOT in this form.
    let mut next_deferred: BTreeSet<String> = current_deferred
        .iter()
        .filter(|id| available_by_id.contains_key(*id) && !form_set.contains(id.as_str()))
        .cloned()
        .collect();
    next_deferred.extend(newly_deferred);

    let outcome = if selected.is_empty() {
        TranslationSelectionOutcome::AllDeferred
    } else {
        TranslationSelectionOutcome::Selected(selected)
    };
    (outcome, next_deferred)
}

/// RFC 1321 MD5 lowercase hex digest (matches PHP `md5()`).
fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0): (u32, u32, u32, u32) =
        (0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476);

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    let mut hex = String::with_capacity(32);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(t: &str, slug: &str, lang: &str, ver: &str) -> TranslationPackage {
        TranslationPackage {
            update_type: t.into(),
            slug: slug.into(),
            language: lang.into(),
            version: ver.into(),
            package: format!("https://downloads.example/{t}/{slug}-{lang}-{ver}.zip"),
        }
    }

    #[test]
    fn stable_id_matches_wp_json_md5() {
        let p = pkg("core", "default", "fr_FR", "7.2");
        let id = p.id();
        assert_eq!(id.len(), 32);
        assert_eq!(id, translation_update_id("core", "default", "fr_FR", "7.2"));
        assert_ne!(id, translation_update_id("core", "default", "de_DE", "7.2"));
    }

    #[test]
    fn partial_selection_defers_unchecked_and_preserves_outside_form() {
        let core_fr = pkg("core", "default", "fr_FR", "7.2");
        let plugin_de = pkg("plugin", "akismet", "de_DE", "5.3.2");
        let theme_ja = pkg("theme", "twentytwentyfive", "ja", "1.2");
        let available = vec![core_fr.clone(), plugin_de.clone(), theme_ja.clone()];

        // theme_ja was previously deferred and is NOT in this submitted form.
        let mut deferred = BTreeSet::new();
        deferred.insert(theme_ja.id());

        let form_ids = vec![core_fr.id(), plugin_de.id()];
        let selected_ids = vec![core_fr.id()];

        let (outcome, next_deferred) =
            process_translation_selection(&available, &deferred, &form_ids, &selected_ids);

        assert_eq!(
            outcome,
            TranslationSelectionOutcome::Selected(vec![(core_fr.id(), core_fr.clone())])
        );
        assert!(next_deferred.contains(&plugin_de.id()));
        assert!(next_deferred.contains(&theme_ja.id()));
        assert!(!next_deferred.contains(&core_fr.id()));
    }

    #[test]
    fn all_unchecked_returns_all_deferred() {
        let core_fr = pkg("core", "default", "fr_FR", "7.2");
        let (outcome, next_deferred) = process_translation_selection(
            std::slice::from_ref(&core_fr),
            &BTreeSet::new(),
            &[core_fr.id()],
            &[],
        );
        assert_eq!(outcome, TranslationSelectionOutcome::AllDeferred);
        assert!(next_deferred.contains(&core_fr.id()));
    }

    #[test]
    fn unknown_form_ids_leave_deferrals_unchanged() {
        let core_fr = pkg("core", "default", "fr_FR", "7.2");
        let mut deferred = BTreeSet::new();
        deferred.insert(core_fr.id());
        let (outcome, next_deferred) =
            process_translation_selection(&[core_fr], &deferred, &["stale-id".to_owned()], &[]);
        assert_eq!(outcome, TranslationSelectionOutcome::NoValidUpdates);
        assert_eq!(next_deferred, deferred);
    }
}

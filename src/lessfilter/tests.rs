use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use super::{action::*, file_rule::*, *};
use crate::abspath::AbsPath;
use crate::lessfilter::rule_matcher::Test;
use tempfile::tempdir;

const FILEFORMAT_CONFIG: &str = "src/lessfilter/tests/lessfilter.fileformat.toml";

fn load_config(config_path: &str) -> LessfilterConfig {
    let config_str = fs::read_to_string(config_path).unwrap();
    toml::from_str(&config_str).unwrap()
}

/// The action of the best-matching rule of `preset` for `path`, evaluated
/// with the config's own settings and categories.
fn best_action<'a>(
    cfg: &'a LessfilterConfig,
    preset: Preset,
    path: &Path,
) -> Option<&'a Action> {
    let data = FileData::new(
        AbsPath::new(path.to_path_buf()),
        &cfg.settings,
        &cfg.categories,
    );
    cfg.rules
        .get(preset)
        .get_best_match(path, data)
        .and_then(|arr| arr.rule.first())
}

fn write_png(path: &Path) {
    File::create(path)
        .unwrap()
        .write_all(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        .unwrap();
}

fn write_zip(path: &Path) {
    // a minimal empty zip: the End of Central Directory record, which is
    // what file-format's Zip signature (PK\x05\x06) accepts
    let mut eocd = b"PK\x05\x06".to_vec();
    eocd.extend_from_slice(&[0u8; 18]);
    File::create(path).unwrap().write_all(&eocd).unwrap();
}

// ---------------------------------------------------------------
// content-category matching (lessfilter.fileformat.toml)
// ---------------------------------------------------------------

#[test]
fn fileformat_config_chooses_by_score_and_category() {
    let cfg = load_config(FILEFORMAT_CONFIG);
    let dir = tempdir().unwrap();

    // png: the Image rule (40) outranks the custom cat:raster rule (30);
    // unknown action ids deserialize as custom actions
    let png = dir.path().join("photo.png");
    write_png(&png);
    assert_eq!(
        best_action(&cfg, Preset::Preview, &png),
        Some(&Action::Image)
    );

    // ...and the custom [categories] entry feeds the cat: rule directly
    let data = FileData::new(AbsPath::new(png.clone()), &cfg.settings, &cfg.categories);
    let raster = "cat:raster".parse::<FileRule>().unwrap();
    assert!(raster.passes(&png, &data));

    // zip: Compressed matches via the builtin category; the tie with the
    // catch-all Metadata rule is broken by rule order
    let zip = dir.path().join("bundle.zip");
    write_zip(&zip);
    assert_eq!(
        best_action(&cfg, Preset::Preview, &zip),
        Some(&Action::Custom("Compressed".into()))
    );

    // plain text: the Text rule ties the catch-all and wins by order
    let txt = dir.path().join("note.txt");
    File::create(&txt).unwrap().write_all(b"hello").unwrap();
    assert_eq!(
        best_action(&cfg, Preset::Preview, &txt),
        Some(&Action::Text)
    );

    // a directory matches the type:d rule
    assert_eq!(
        best_action(&cfg, Preset::Preview, dir.path()),
        Some(&Action::Directory)
    );
}

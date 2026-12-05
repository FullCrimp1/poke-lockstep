//! Reads the regulation sleek plays from data/regulation.json, the one place it is set, and hands
//! it to the crate as `ENGINE_*` environment variables: `poke_lockstep_sleek::FORMAT`, `poke_lockstep_sleek::BSS_FORMAT`
//! and the pool file `dex.rs` includes.
//!
//! The file is three string fields: `regulation` (`regmc`), `vgc_prefix` (`gen9championsvgc2026`)
//! and `bss_prefix` (`gen9championsbss`). The doubles format id is `vgc_prefix + regulation`, the
//! singles one `bss_prefix + regulation`, and the pool `data/<doubles id>.json`. scripts/regulation.sh,
//! scripts/regulation.py and tools/regulation.js derive the same ids from the same file.

fn main() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/regulation.json");
    println!("cargo:rerun-if-changed={path}");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let field = |key: &str| -> String {
        let quoted = format!("\"{key}\"");
        let rest = text
            .split_once(&quoted)
            .unwrap_or_else(|| panic!("{path}: no \"{key}\" field"))
            .1;
        let rest = rest
            .trim_start()
            .strip_prefix(':')
            .unwrap_or_else(|| panic!("{path}: \"{key}\" needs a value"));
        let rest = rest
            .trim_start()
            .strip_prefix('"')
            .unwrap_or_else(|| panic!("{path}: \"{key}\" must be a string"));
        let value = &rest[..rest
            .find('"')
            .unwrap_or_else(|| panic!("{path}: \"{key}\" is unterminated"))];
        assert!(
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "{path}: \"{key}\" must be a Showdown id (lower-case letters and digits), not {value:?}"
        );
        value.to_string()
    };
    let regulation = field("regulation");
    let format = format!("{}{regulation}", field("vgc_prefix"));
    let bss = format!("{}{regulation}", field("bss_prefix"));
    let pool = concat!(env!("CARGO_MANIFEST_DIR"), "/data/");
    assert!(
        std::path::Path::new(&format!("{pool}{format}.json")).exists(),
        "data/regulation.json names {format}, but data/{format}.json is missing: export it first \
         (node tools/datagen/export.js {format})"
    );
    println!("cargo:rustc-env=ENGINE_REGULATION={regulation}");
    println!("cargo:rustc-env=ENGINE_FORMAT={format}");
    println!("cargo:rustc-env=ENGINE_BSS_FORMAT={bss}");
}

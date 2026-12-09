//! Reads `attribution.toml` and writes it out as a table of `Language`s, so the crate parses
//! nothing and depends on nothing when it runs.

use std::fmt::Write as _;

fn main() {
    println!("cargo:rerun-if-changed=attribution.toml");
    println!("cargo:rerun-if-changed=build.rs");
    let text = std::fs::read_to_string("attribution.toml").expect("attribution.toml is readable");
    let table: toml::Table = toml::from_str(&text).expect("attribution.toml parses");
    let languages = table
        .get("language")
        .and_then(toml::Value::as_array)
        .expect("attribution.toml has [[language]] entries");
    let mut out = String::from("static LANGUAGES: &[Language] = &[\n");
    for language in languages {
        let field = |name: &str| {
            language
                .get(name)
                .unwrap_or_else(|| panic!("a [[language]] has no `{name}`"))
        };
        let string = |name: &str| {
            field(name)
                .as_str()
                .unwrap_or_else(|| panic!("`{name}` is a string"))
                .to_owned()
        };
        let phrases: Vec<String> = field("phrases")
            .as_array()
            .expect("`phrases` is an array")
            .iter()
            .map(|phrase| phrase.as_str().expect("a phrase is a string").to_owned())
            .collect();
        // `{:?}` of a string is a Rust string literal.
        let _ = writeln!(
            out,
            "    Language {{ name: {:?}, phrases: &{:?}, example: {:?} }},",
            string("name"),
            phrases,
            string("example"),
        );
    }
    out.push_str("];\n");
    let dir = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    std::fs::write(std::path::Path::new(&dir).join("languages.rs"), out)
        .expect("OUT_DIR is writable");
}

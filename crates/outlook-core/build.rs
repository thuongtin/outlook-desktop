use std::{env, fs, path::PathBuf};

fn main() {
    // The executable subset of this Rattle crate is also ordinary Rust.
    // Erase only standalone proof annotations. Leave line numbers intact.
    let source = "pagination/src/lib.rt";
    println!("cargo:rerun-if-changed={source}");
    let mut rust = String::new();
    for line in fs::read_to_string(source).unwrap().lines() {
        let clause = line.trim();
        if clause != "#[total]" && !(clause.starts_with("ensures ") && clause.ends_with('}')) {
            rust.push_str(line);
        }
        rust.push('\n');
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("pagination.rs"), rust).unwrap();
}

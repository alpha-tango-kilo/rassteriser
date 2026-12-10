//! Finds libass with pkg-config, compiles the log shim and generates the
//! bindings.

use std::{env, path::PathBuf};

fn main() {
    let libass = pkg_config::Config::new()
        .atleast_version("0.17")
        .probe("libass")
        .expect("libass >= 0.17 not found via pkg-config");

    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-changed=src/log_shim.c");

    cc::Build::new()
        .file("src/log_shim.c")
        .includes(&libass.include_paths)
        .warnings(true)
        .compile("rassterise_log_shim");

    let bindings = bindgen::Builder::default()
        .header("wrapper.h")
        .clang_args(
            libass
                .include_paths
                .iter()
                .map(|path| format!("-I{}", path.display())),
        )
        .allowlist_function("ass_.*")
        .allowlist_function("rassterise_.*")
        .allowlist_type("(ASS|ass|Rassterise).*")
        .allowlist_var("(ASS|ass)_.*")
        // Takes a va_list callback; use rassterise_set_log_sink instead.
        .blocklist_function("ass_set_message_cb")
        .newtype_enum("ASS_.*")
        .bitfield_enum("ASS_OverrideBits")
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("failed to generate libass bindings");

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    bindings
        .write_to_file(out.join("bindings.rs"))
        .expect("failed to write libass bindings");
}

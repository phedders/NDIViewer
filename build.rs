use std::env;
use std::fs;

fn main() {
    println!("cargo:rerun-if-changed=VERSION.txt");

    let version = fs::read_to_string("VERSION.txt")
        .expect("VERSION.txt is missing")
        .trim()
        .to_string();
    let cargo_version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION is not set");

    if version != cargo_version {
        panic!(
            "VERSION.txt ({version}) does not match the Cargo.toml package version \
             ({cargo_version}); run packaging/sync-version.sh"
        );
    }

    println!("cargo:rustc-env=NDI_VIEWER_VERSION={version}");
}

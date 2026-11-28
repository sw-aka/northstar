fn main() {
    cc::Build::new()
        .file("src/connectivity.c")
        .flag("-fblocks")
        .flag("-std=c11")
        .compile("northstar_connectivity");
    println!("cargo:rustc-link-lib=framework=Network");
    println!("cargo:rustc-link-lib=framework=IOKit");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
    println!("cargo:rerun-if-changed=src/connectivity.c");
    println!("cargo:rerun-if-changed=src/connectivity_snapshot.h");
}

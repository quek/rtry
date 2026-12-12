//! C++ の薄い層 (src/addon.cpp) をコンパイルして cdylib にリンクする

fn main() {
    println!("cargo:rerun-if-changed=src/addon.cpp");
    println!("cargo:rerun-if-changed=src/rtry.h");

    // リンク指定は C++ のオブジェクトの後に出す必要がある（--as-needed で落とされないように）
    // ので、ここではインクルードパスだけ使う
    let fcitx = pkg_config::Config::new()
        .atleast_version("5.1.0")
        .cargo_metadata(false)
        .probe("Fcitx5Core")
        .expect("Fcitx5Core not found (pkg-config)");

    cc::Build::new()
        .cpp(true)
        .std("c++20")
        .includes(&fcitx.include_paths)
        .file("src/addon.cpp")
        .compile("rtry_fcitx5_addon");

    for path in &fcitx.link_paths {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    for lib in &fcitx.libs {
        println!("cargo:rustc-link-lib={lib}");
    }
}

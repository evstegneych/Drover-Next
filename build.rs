use std::{env, fs, path::Path};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Binutils 2.47 can leave raw-dylib thunks outside the PE import
    // descriptors when multiple dependencies import the same Win32 DLL.
    // Use the Rust toolchain's bundled LLD on native MinGW builds.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
        && env::var_os("HOST") == env::var_os("TARGET")
    {
        let rustc = env::var_os("RUSTC").expect("Rust compiler");
        let output = std::process::Command::new(rustc)
            .args(["--print", "target-libdir"])
            .output()
            .expect("query Rust toolchain");
        assert!(
            output.status.success(),
            "cannot find the Rust target directory"
        );
        let lib = String::from_utf8(output.stdout).expect("target directory");
        let tools = Path::new(lib.trim()).parent().unwrap().join("bin/gcc-ld");
        if tools.join("ld.lld.exe").is_file() {
            println!("cargo:rustc-link-arg=-B{}/", tools.display());
            println!("cargo:rustc-link-arg=-fuse-ld=lld");
        }
    }

    let template = "assets/windows/drover-next.rc";
    let icon = "assets/branding/drover-next.ico";
    let notice = "THIRD_PARTY_LICENSES.html";
    for path in [template, icon, notice] {
        println!("cargo:rerun-if-changed={path}");
    }

    let root = env::current_dir().expect("package directory");
    let absolute = |path: &str| root.join(path).to_string_lossy().replace('\\', "/");
    let version = env::var("CARGO_PKG_VERSION").expect("Cargo package version");
    let version_numbers = format!(
        "{},{},{},0",
        env::var("CARGO_PKG_VERSION_MAJOR").unwrap(),
        env::var("CARGO_PKG_VERSION_MINOR").unwrap(),
        env::var("CARGO_PKG_VERSION_PATCH").unwrap()
    );
    let output = env::var_os("OUT_DIR").expect("Cargo output directory");
    let rc = Path::new(&output).join("drover-next.rc");
    let text = fs::read_to_string(template).expect("Windows resource template");
    fs::write(
        &rc,
        text.replace("@ICON@", &absolute(icon))
            .replace("@NOTICE@", &absolute(notice))
            .replace("@VERSION_NUMBERS@", &version_numbers)
            .replace("@VERSION@", &version),
    )
    .expect("generated Windows resource");
    embed_resource::compile_for(
        &rc,
        ["drover-next-ui", "drover-next-setup"],
        embed_resource::NONE,
    )
    .manifest_required()
    .expect("embed the Windows application icon, version and third-party notices");
}

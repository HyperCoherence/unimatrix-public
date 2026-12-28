//! Builds parakeet.cpp, which runs Fluid Speech Pro, from the submodule in
//! `parakeet.cpp`, and links it into `unimatrix-speech`. Only its library is
//! built, with ggml for the processor (and Vulkan with the `gpu` feature).

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let source = manifest.join("parakeet.cpp");
    if !source.join("CMakeLists.txt").is_file() || !source.join("third_party/ggml/CMakeLists.txt").is_file() {
        panic!("parakeet.cpp is missing: run `git submodule update --init --recursive`");
    }
    for watched in ["CMakeLists.txt", "include", "src", "third_party/ggml-patches", "third_party/ggml/src", "third_party/ggml/include"] {
        println!("cargo:rerun-if-changed={}", source.join(watched).display());
    }
    println!("cargo:rerun-if-changed=src/threads.cpp");

    apply_ggml_patches(&source);

    // The C API's one missing setting, the number of compute threads. Its library
    // is listed before parakeet's, which it calls into.
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file(manifest.join("src/threads.cpp"))
        .compile("unimatrix_parakeet_threads");

    let mut config = cmake::Config::new(&source);
    for (name, value) in [
        ("PARAKEET_BUILD_CLI", "OFF"),
        ("PARAKEET_BUILD_SERVER", "OFF"),
        ("PARAKEET_BUILD_TESTS", "OFF"),
        ("PARAKEET_WITH_CED", "OFF"),
        ("PARAKEET_WITH_VOICEDETECT", "OFF"),
        ("PARAKEET_SHARED", "OFF"),
        ("BUILD_SHARED_LIBS", "OFF"),
        // ggml's own thread pool, so the program needs no OpenMP runtime beside it.
        ("GGML_OPENMP", "OFF"),
        ("GGML_BUILD_TESTS", "OFF"),
        ("GGML_BUILD_EXAMPLES", "OFF"),
    ] {
        config.define(name, value);
    }
    config.define("PARAKEET_GGML_VULKAN", if env::var_os("CARGO_FEATURE_GPU").is_some() { "ON" } else { "OFF" });
    // The processor features a release is built for, set in .cargo/config.toml, so it
    // runs on any x86-64 computer with AVX2 rather than only on the one that built it.
    // parakeet.cpp would otherwise build for the computer building it.
    let x86 = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64");
    for (name, value) in env::vars().filter(|(name, _)| name.starts_with("GGML_")) {
        // The x86 features mean nothing to an Arm processor, such as a Mac's.
        if !x86 && matches!(name.as_str(), "GGML_AVX" | "GGML_AVX2" | "GGML_FMA" | "GGML_F16C" | "GGML_BMI2") {
            continue;
        }
        config.define(&name, &value);
    }
    // On a Mac ggml would add its Metal and Accelerate backends, which are not linked below. The
    // processor is quick enough there too, as everywhere else.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        config.define("GGML_METAL", "OFF");
        config.define("GGML_BLAS", "OFF");
        config.define("GGML_ACCELERATE", "OFF");
    }
    for name in ["GGML_NATIVE", "GGML_AVX", "GGML_AVX2", "GGML_FMA", "GGML_F16C", "GGML_BMI2"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    // Always optimised: in a debug build speech would be far too slow to try.
    config.profile("Release");
    // parakeet.cpp has no install step, so only the library is built, and its
    // libraries are taken from where the build leaves them.
    config.build_target("parakeet");
    let build = config.build().join("build");

    let mut found = Vec::new();
    collect_libraries(&build, &mut found);
    // parakeet first, then ggml, its backends, and the base they share.
    for name in ["parakeet", "ggml", "ggml-cpu", "ggml-vulkan", "ggml-base"] {
        let Some(dir) = found.iter().find(|(library, _)| library == name).map(|(_, dir)| dir) else {
            if matches!(name, "parakeet" | "ggml" | "ggml-cpu" | "ggml-base") {
                panic!("parakeet.cpp's build left no {name} library under {}", build.display());
            }
            continue;
        };
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static={name}");
    }
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => println!("cargo:rustc-link-lib=dylib=stdc++"),
        Ok("macos") => println!("cargo:rustc-link-lib=dylib=c++"),
        // ggml reads the processor's name from the registry.
        Ok("windows") => println!("cargo:rustc-link-lib=dylib=advapi32"),
        _ => {}
    }
    if env::var_os("CARGO_FEATURE_GPU").is_some() {
        println!("cargo:rustc-link-lib=dylib={}", if cfg!(windows) { "vulkan-1" } else { "vulkan" });
    }
}

/// The static libraries under the build folder, by name, with the folder each is in.
fn collect_libraries(dir: &Path, found: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_libraries(&path, found);
            continue;
        }
        let Some(file) = path.file_name().and_then(|name| name.to_str()) else { continue };
        let name = file.strip_suffix(".lib").or_else(|| file.strip_prefix("lib").and_then(|rest| rest.strip_suffix(".a")));
        if let Some(name) = name {
            found.push((name.to_string(), dir.to_path_buf()));
        }
    }
}

/// parakeet.cpp patches its copy of ggml while it configures, through a bash script
/// that finds whichever bash comes first. Applying the same patches here with git,
/// skipping those already applied, gives every computer the same build.
fn apply_ggml_patches(source: &Path) {
    let ggml = source.join("third_party/ggml");
    let Ok(entries) = std::fs::read_dir(source.join("third_party/ggml-patches")) else { return };
    let mut patches: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "patch")).collect();
    patches.sort();
    let git = |args: &[&str], patch: &Path| Command::new("git").arg("-C").arg(&ggml).args(args).arg(patch).output().is_ok_and(|out| out.status.success());
    for patch in patches {
        if git(&["apply", "--check", "--reverse"], &patch) {
            continue;
        }
        if !git(&["apply"], &patch) {
            println!("cargo:warning=could not apply {} to parakeet.cpp's ggml", patch.display());
        }
    }
}

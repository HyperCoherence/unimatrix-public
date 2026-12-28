//! Builds NeuTTS (`neutts/runtime`) as static libraries with telemetry stripped
//! and links them into `unimatrix-voice`.

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let workspace = manifest.parent().and_then(Path::parent).expect("crates/voice lives under workspace root");
    let source = manifest.join("neutts/runtime");
    if !source.join("CMakeLists.txt").is_file() || !source.join("third_party/ggml/CMakeLists.txt").is_file() {
        panic!("neutts is missing: run `git submodule update --init --recursive`");
    }

    println!("cargo:rerun-if-changed=build.rs");
    for watched in [
        "CMakeLists.txt",
        "VERSION",
        "cmake",
        "include",
        "src",
        "third_party/ggml/CMakeLists.txt",
        "third_party/ggml/cmake",
        "third_party/ggml/include",
        "third_party/ggml/src",
    ] {
        println!("cargo:rerun-if-changed={}", source.join(watched).display());
    }
    for name in [
        "CC",
        "CLANG_CL",
        "GGML_NATIVE",
        "GGML_AVX",
        "GGML_AVX2",
        "GGML_FMA",
        "GGML_F16C",
        "GGML_BMI2",
        "MACOSX_DEPLOYMENT_TARGET",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }

    let mut config = cmake::Config::new(&source);
    for (name, value) in [
        ("BUILD_SHARED_LIBS", "OFF"),
        ("NEUTTS_SHARED", "OFF"),
        ("NEUTTS_CLI", "OFF"),
        ("NEUTTS_TESTS", "OFF"),
        ("NEUTTS_CHINESE", "OFF"),
        ("NEUTTS_JAPANESE", "OFF"),
        // Telemetry compiled out and its default endpoint erased.
        ("NEUTTS_TELEMETRY_DEFAULT", "-1"),
        ("NEUTTS_TELEMETRY_URL", ""),
        // ggml's own thread pool, so no OpenMP runtime is needed beside the binary.
        ("GGML_OPENMP", "OFF"),
        ("GGML_BUILD_TESTS", "OFF"),
        ("GGML_BUILD_EXAMPLES", "OFF"),
    ] {
        config.define(name, value);
    }

    // Build for a fixed AVX2 feature set on x86-64 (from .cargo/config.toml), never host-native.
    let x86 = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64");
    for (name, value) in env::vars().filter(|(name, _)| name.starts_with("GGML_")) {
        if !x86 && matches!(name.as_str(), "GGML_AVX" | "GGML_AVX2" | "GGML_FMA" | "GGML_F16C" | "GGML_BMI2") {
            continue;
        }
        config.define(&name, &value);
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "macos" {
        config.define("GGML_METAL", "OFF");
        config.define("GGML_BLAS", "OFF");
        config.define("GGML_ACCELERATE", "OFF");
        if let Ok(target) = env::var("MACOSX_DEPLOYMENT_TARGET") {
            if !target.is_empty() {
                config.define("CMAKE_OSX_DEPLOYMENT_TARGET", target);
            }
        }
    }

    if target_env == "msvc" {
        let clang_cl = find_clang_cl(workspace).unwrap_or_else(|| {
            panic!("clang-cl was not found; run sh packaging/windows/llvm.sh before building unimatrix-voice.")
        });
        let clang_cmake = cmake_path(&clang_cl);
        config.define("CMAKE_C_COMPILER", &clang_cmake);
        config.define("CMAKE_CXX_COMPILER", &clang_cmake);
        // cmake-rs overrides CMAKE_CXX_FLAGS without CMake's default /EHsc.
        config.cxxflag("/EHsc");
        // neutts sets CMAKE_MSVC_RUNTIME_LIBRARY to MultiThreaded (/MT) for its standalone DLL;
        // match Rust's dynamic CRT (/MD) so both share one UCRT instance with no LNK4098 mismatch.
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
        let crt_override = out_dir.join("msvc_md.cmake");
        std::fs::write(
            &crt_override,
            "set(CMAKE_C_COMPILE_OPTIONS_MSVC_RUNTIME_LIBRARY_MultiThreaded -MD)\n\
             set(CMAKE_CXX_COMPILE_OPTIONS_MSVC_RUNTIME_LIBRARY_MultiThreaded -MD)\n",
        )
        .expect("write msvc_md.cmake");
        config.define("CMAKE_PROJECT_neutts_INCLUDE", cmake_path(&crt_override));
        if let Some(ninja) = find_ninja() {
            config.generator("Ninja");
            config.define("CMAKE_MAKE_PROGRAM", cmake_path(&ninja));
        } else {
            config.generator("NMake Makefiles");
        }
    }

    // Always optimised: unoptimised synthesis is far too slow to use.
    config.profile("Release");
    config.build_target("neutts");
    let build = config.build().join("build");

    let mut found = Vec::new();
    collect_libraries(&build, &mut found);

    // Topological link order: callers before callees for single-pass linkers.
    for name in [
        "neutts",
        "neutts_engine",
        "neutts_norm_english",
        "neutts_norm_french",
        "neutts_norm_german",
        "neutts_norm_spanish",
        "neutts_norm_portuguese",
        "neutts_norm_korean",
        "neutts_norm_light",
        "neutts_norm_frontend",
        "neutts_norm_num2words",
        "neutts_norm_base",
        "neutts_icu_i18n",
        "neutts_icu_common",
        "neutts_icu_data",
        "ggml",
        "ggml-cpu",
        "ggml-base",
    ] {
        let Some(dir) = found.iter().find(|(library, _)| library == name).map(|(_, dir)| dir) else {
            panic!("neutts's build left no {name} library under {}", build.display());
        };
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static={name}");
    }

    match target_os.as_str() {
        "linux" => {
            println!("cargo:rustc-link-lib=dylib=stdc++");
            println!("cargo:rustc-link-lib=dylib=pthread");
            println!("cargo:rustc-link-lib=dylib=dl");
        }
        "macos" => {
            println!("cargo:rustc-link-lib=dylib=c++");
            for framework in ["Accelerate", "CoreML", "CoreVideo", "Foundation", "CoreFoundation", "Security"] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
            // Rust links with `-nodefaultlibs`, which omits Apple clang's compiler-rt archive
            // (`libclang_rt.osx.a`) providing SME ABI helpers (`___arm_tpidr2_save`/`_restore`)
            // emitted by clang 17+ for neutts's runtime-dispatched SME kernels.
            let compiler = env::var("CC").unwrap_or_else(|_| "clang".to_string());
            if let Ok(out) = Command::new(&compiler).arg("--print-runtime-dir").output() {
                if out.status.success() {
                    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !dir.is_empty() && Path::new(&dir).join("libclang_rt.osx.a").is_file() {
                        println!("cargo:rustc-link-search=native={dir}");
                        println!("cargo:rustc-link-lib=static=clang_rt.osx");
                    }
                }
            }
        }
        "windows" => {
            println!("cargo:rustc-link-lib=dylib=advapi32");
        }
        _ => {}
    }
}

/// Finds `clang-cl.exe` in order: `CLANG_CL` env var, portable LLVM in `target/`, then Visual Studio's own.
fn find_clang_cl(workspace: &Path) -> Option<PathBuf> {
    if let Ok(path) = env::var("CLANG_CL") {
        let path = path.trim();
        if !path.is_empty() {
            let p = PathBuf::from(path);
            if p.is_file() {
                return Some(p);
            }
            panic!("CLANG_CL is set to {}, which does not exist.", p.display());
        }
    }

    // Portable LLVM unpacked by packaging/windows/llvm.sh into <workspace>/target/llvm-*/
    let mut target_dirs = vec![workspace.join("target")];
    if let Ok(cargo_target) = env::var("CARGO_TARGET_DIR") {
        let p = PathBuf::from(cargo_target);
        if !target_dirs.contains(&p) {
            target_dirs.push(p);
        }
    }
    for target_dir in target_dirs {
        let Ok(entries) = std::fs::read_dir(&target_dir) else { continue };
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("llvm-")))
            .collect();
        dirs.sort();
        dirs.reverse();
        for dir in dirs {
            let candidate = dir.join("bin/clang-cl.exe");
            if dir.join("ready").is_file() && candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Visual Studio's own C++ Clang tools.
    for vs in visual_studio_installs() {
        for rel in ["VC/Tools/Llvm/x64/bin/clang-cl.exe", "VC/Tools/Llvm/bin/clang-cl.exe"] {
            let candidate = vs.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn find_ninja() -> Option<PathBuf> {
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join("ninja.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for vs in visual_studio_installs() {
        let candidate = vs.join("Common7/IDE/CommonExtensions/Microsoft/CMake/Ninja/ninja.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn visual_studio_installs() -> Vec<PathBuf> {
    let Some(pf86) = env::var_os("ProgramFiles(x86)") else { return Vec::new() };
    let vswhere = PathBuf::from(pf86).join("Microsoft Visual Studio/Installer/vswhere.exe");
    if !vswhere.is_file() {
        return Vec::new();
    }
    let Ok(out) = Command::new(vswhere).args(["-all", "-products", "*", "-property", "installationPath"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn cmake_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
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

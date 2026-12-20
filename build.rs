//! Release builds run `scripts/build-frontend.sh` (Elm `--optimize`,
//! esbuild `--minify`, Tailwind `--minify` into `dist/`) and embed `dist/`
//! and `static/` into the binary, text files gzipped ahead of time.
//! Debug builds do nothing here: the dev server reads `dist/` and `static/`
//! from disk on each request, so editing Elm, JS or CSS never recompiles
//! Rust, and editing Rust never re-runs the frontend build.

use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-check-cfg=cfg(embed_frontend)");
    println!("cargo:rerun-if-env-changed=BLOG_EMBED");
    println!("cargo:rerun-if-env-changed=BLOG_SKIP_FRONTEND_BUILD");
    let release = env::var("PROFILE").map(|p| p == "release").unwrap_or(false);
    if !release && env::var_os("BLOG_EMBED").is_none() {
        return;
    }
    for dir in ["frontend/src", "frontend/elm.json", "assets", "templates", "static", "scripts/build-frontend.sh"] {
        println!("cargo:rerun-if-changed={dir}");
    }
    println!("cargo:rustc-cfg=embed_frontend");

    // The Dockerfile builds the frontend in its own step (so npm and Elm
    // caches are layers of their own) and sets BLOG_SKIP_FRONTEND_BUILD.
    if env::var_os("BLOG_SKIP_FRONTEND_BUILD").is_none() {
        let status = Command::new("bash")
            .arg("scripts/build-frontend.sh")
            .arg("--release")
            .status()
            .unwrap_or_else(|e| panic!("could not run scripts/build-frontend.sh: {e}"));
        assert!(status.success(), "frontend build failed");
    }
    for required in ["dist/assets/js/app.js", "dist/assets/js/elm.js", "dist/assets/css/app.css", "dist/assets/js/sea/index.js"] {
        assert!(Path::new(required).exists(), "{required} missing: run scripts/build-frontend.sh --release");
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut files = Vec::new();
    collect(Path::new("dist"), Path::new("dist"), &mut files);
    collect(Path::new("static"), Path::new("static"), &mut files);
    files.sort();

    let mut code = String::from("pub static FILES: &[(&str, &[u8], Option<&[u8]>)] = &[\n");
    for (i, (url, path)) in files.iter().enumerate() {
        let abs = fs::canonicalize(path).unwrap();
        let gz = if is_text(url) {
            let gz_path = out_dir.join(format!("asset-{i}.gz"));
            let out = fs::File::create(&gz_path).unwrap();
            let ok = Command::new("gzip").args(["-9", "-n", "-c"]).arg(&abs).stdout(out).status();
            assert!(ok.map(|s| s.success()).unwrap_or(false), "gzip failed for {url}");
            format!("Some(include_bytes!({:?}))", gz_path.display().to_string())
        } else {
            "None".to_string()
        };
        writeln!(code, "    ({url:?}, include_bytes!({:?}), {gz}),", abs.display().to_string()).unwrap();
    }
    code.push_str("];\n");
    fs::write(out_dir.join("embedded.rs"), code).unwrap();

    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    println!("cargo:rustc-env=BLOG_BUILD_ID={id}");
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            out.push((format!("/{rel}"), path));
        }
    }
}

fn is_text(url: &str) -> bool {
    [".js", ".css", ".svg", ".json", ".txt", ".map"].iter().any(|ext| url.ends_with(ext))
}

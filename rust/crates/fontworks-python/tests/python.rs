//! Runs `tests/api.py` against the built module with the system python3.
#[test]
fn the_python_api_runs() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = manifest.join("../../target/debug");
    let Some(lib) = ["libfontforge.dylib", "libfontforge.so"].iter().map(|n| target.join(n)).find(|p| p.exists()) else {
        eprintln!("libfontforge not built; run cargo build -p fontworks-python");
        return;
    };
    let dir = std::env::temp_dir().join(format!("fontworks-py-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(lib, dir.join("fontforge.so")).unwrap();
    std::fs::write(dir.join("psMat.py"), "import sys\nfrom fontforge import psMat as _m\nsys.modules[__name__] = _m\n").unwrap();
    let out = std::process::Command::new("python3")
        .env("PYTHONPATH", &dir)
        .arg(manifest.join("tests/api.py"))
        .arg(manifest.join("../../../tests/fonts/Ambrosia.sfd"))
        .arg(&dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{}{}", text, String::from_utf8_lossy(&out.stderr));
    assert!(text.starts_with("Ambrosia Ambrosia 1000.0 246 True\na 97 370.0 2"), "{text}");
    assert!(text.contains("700.0 True 45") && text.contains("193 A (2.0, 0.0, 0.0, 2.0, 1.0, 2.0)"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

//! Runs a script as `fontforge -script` does, without the app:
//! `ffs -script FILE.pe ARGS...` or `ffs -c CODE ARGS...`.
fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(fontworks_core::ffscript::cli(&argv).unwrap_or(2));
}

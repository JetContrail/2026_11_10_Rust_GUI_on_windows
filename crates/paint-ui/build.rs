//! Fails the Windows GNU build early when the `dlltool.exe` that rustc would use
//! is not GNU binutils (#38).
//!
//! rustc creates import libraries with the first `dlltool.exe` on `PATH`. An LLVM
//! dlltool (e.g. from llvm-mingw) produces libraries that GNU ld links
//! incorrectly: the build succeeds but `paint.exe` crashes at startup with
//! 0xC0000005 before any window appears.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PATH");

    let target = env::var("TARGET").unwrap_or_default();
    if !cfg!(windows) || target != "x86_64-pc-windows-gnu" {
        return;
    }
    let rustflags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    if rustflags.contains("dlltool=") {
        return;
    }
    let Some(dlltool) = first_on_path("dlltool.exe") else {
        return;
    };
    let Ok(output) = Command::new(&dlltool).arg("--version").output() else {
        return;
    };
    if String::from_utf8_lossy(&output.stdout).contains("GNU") {
        return;
    }
    eprintln!(
        "\n\n{} は GNU binutils の dlltool ではありません (llvm-mingw などが PATH の先頭にあります)。\n\
         このままビルドすると paint.exe が起動直後に 0xC0000005 で終了します (#38)。\n\
         次のどちらかでビルドしてください:\n\
         \x20 ./scripts/build.ps1\n\
         \x20 $env:PATH = \"$(rustc --print sysroot)\\lib\\rustlib\\x86_64-pc-windows-gnu\\bin\\self-contained;$env:PATH\"\n\n\
         {} is not GNU binutils dlltool; the linked paint.exe would crash at startup.\n\
         Build with ./scripts/build.ps1 instead.\n",
        dlltool.display(),
        dlltool.display(),
    );
    std::process::exit(1);
}

fn first_on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

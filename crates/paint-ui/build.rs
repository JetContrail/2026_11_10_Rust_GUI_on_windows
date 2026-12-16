//! Fails the Windows GNU build early when the `dlltool.exe` that rustc would use
//! cannot produce working import libraries (#38).
//!
//! rustc creates import libraries with `-C dlltool` or else the first
//! `dlltool.exe` on `PATH`.
//! - An LLVM dlltool (e.g. from llvm-mingw) produces libraries that GNU ld links
//!   incorrectly: the build succeeds but `paint.exe` crashes at startup with
//!   0xC0000005 before any window appears.
//! - GNU dlltool runs the `as.exe` in its own directory; without it every
//!   dependency fails with "CreateProcess" (e.g. rustup's self-contained dlltool).

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PATH");

    let target = env::var("TARGET").unwrap_or_default();
    if !cfg!(windows) || target != "x86_64-pc-windows-gnu" {
        return;
    }
    let rustflags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    let dlltool = match dlltool_flag(&rustflags) {
        Some(path) if path.parent().is_some_and(|dir| !dir.as_os_str().is_empty()) => path,
        Some(name) => match first_on_path(&name) {
            Some(path) => path,
            None => return,
        },
        None => match first_on_path(Path::new("dlltool.exe")) {
            Some(path) => path,
            None => fail("PATH に dlltool.exe がありません / dlltool.exe is not on PATH"),
        },
    };
    let Ok(output) = Command::new(&dlltool).arg("--version").output() else {
        return;
    };
    if !String::from_utf8_lossy(&output.stdout).contains("GNU") {
        fail(&format!(
            "{} は GNU binutils の dlltool ではありません (llvm-mingw など)。\n\
             このままでは paint.exe が起動直後に 0xC0000005 で終了します。\n\
             / not GNU binutils dlltool; paint.exe would crash at startup.",
            dlltool.display()
        ));
    }
    if !dlltool.with_file_name("as.exe").is_file() {
        fail(&format!(
            "{} と同じフォルダーに as.exe がありません (rustup 同梱の dlltool など)。\n\
             / no as.exe next to this dlltool.",
            dlltool.display()
        ));
    }
}

fn fail(reason: &str) -> ! {
    eprintln!(
        "\n\n{reason}\n\n\
         GNU 版 MinGW-w64 (MinGW-Builds) を入れて bin を PATH に追加し、./scripts/build.ps1 でビルドしてください。\n\
         README の「ビルド方法」と #38 を参照。\n\
         Install GNU MinGW-w64, add its bin folder to PATH and build with ./scripts/build.ps1 (see README).\n"
    );
    std::process::exit(1);
}

fn dlltool_flag(encoded_rustflags: &str) -> Option<PathBuf> {
    encoded_rustflags
        .split('\x1f')
        .filter_map(|flag| flag.split_once("dlltool=").map(|(_, path)| path))
        .next_back()
        .map(PathBuf::from)
}

fn first_on_path(name: &Path) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

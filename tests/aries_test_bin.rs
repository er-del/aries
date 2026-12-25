//! Shared helper for integration tests that spawn `aries.exe`.
//! Always isolates Credential Manager (`ARIES_DISABLE_CREDMAN=1`) and UI memory
//! (`ARIES_UI_MEMORY_DIR=<temp>`) so tests never read or write real user state.

#![allow(dead_code)]

use std::path::Path;

pub const DISABLE_CREDMAN_ENV: &str = "ARIES_DISABLE_CREDMAN";
pub const UI_MEMORY_DIR_ENV: &str = "ARIES_UI_MEMORY_DIR";

pub fn apply_std_isolation(cmd: &mut std::process::Command, mem_dir: &Path) {
    cmd.env(DISABLE_CREDMAN_ENV, "1")
        .env(UI_MEMORY_DIR_ENV, mem_dir);
}

pub fn apply_tokio_isolation(cmd: &mut tokio::process::Command, mem_dir: &Path) {
    cmd.env(DISABLE_CREDMAN_ENV, "1")
        .env(UI_MEMORY_DIR_ENV, mem_dir);
}

pub fn command(mem_dir: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_aries"));
    apply_std_isolation(&mut cmd, mem_dir);
    cmd
}

pub fn tokio_command(mem_dir: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_aries"));
    apply_tokio_isolation(&mut cmd, mem_dir);
    cmd
}

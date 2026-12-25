fn main() {
    println!("cargo:rerun-if-changed=ui/theme.slint");
    println!("cargo:rerun-if-changed=ui/command_bar.slint");
    println!("cargo:rerun-if-changed=ui/command_bar_designs.slint");
    println!("cargo:rerun-if-changed=ui/aries_surface.slint");
    println!("cargo:rerun-if-changed=ui/main_window.slint");
    println!("cargo:rerun-if-changed=ui/confirm_prompt.slint");
    println!("cargo:rerun-if-changed=ui/setup_wizard.slint");
    println!("cargo:rerun-if-changed=assets/aries.svg");
    println!("cargo:rerun-if-changed=assets/ui/icons");
    println!("cargo:rerun-if-changed=assets/ui/cursor");
    slint_build::compile("ui/command_bar.slint").expect("failed to compile ui/command_bar.slint");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        embed_windows_version_info();
    }
}

fn embed_windows_version_info() {
    #[cfg(windows)]
    {
        use std::path::PathBuf;
        use std::process::Command;

        println!("cargo:rerun-if-changed=build.rs");
        println!("cargo:rerun-if-changed=assets/aries.ico");

        let parse_part = |name: &str| -> u16 {
            std::env::var(name)
                .unwrap_or_else(|e| panic!("missing {name}: {e}"))
                .parse::<u16>()
                .unwrap_or_else(|e| panic!("invalid {name}: {e}"))
        };
        let major = parse_part("CARGO_PKG_VERSION_MAJOR");
        let minor = parse_part("CARGO_PKG_VERSION_MINOR");
        let patch = parse_part("CARGO_PKG_VERSION_PATCH");
        let num_ver = format!("{major},{minor},{patch},0");
        let str_ver = format!("{major}.{minor}.{patch}.0");

        let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("missing OUT_DIR"));
        let rc_path = out_dir.join("aries.rc");
        let res_path = out_dir.join("aries.res");

        let ico_path = std::env::current_dir()
            .expect("missing cwd")
            .join("assets")
            .join("aries.ico");
        let ico_line = if ico_path.exists() {
            format!(
                "1 ICON \"{}\"\n",
                ico_path.display().to_string().replace('\\', "\\\\")
            )
        } else {
            String::new()
        };

        let rc_source = format!(
            "{ico_line}1 VERSIONINFO\n\
FILEVERSION {num_ver}\n\
PRODUCTVERSION {num_ver}\n\
FILEFLAGSMASK 0x3fL\n\
FILEFLAGS 0x0L\n\
FILEOS 0x40004L\n\
FILETYPE 0x1L\n\
FILESUBTYPE 0x0L\n\
BEGIN\n\
  BLOCK \"StringFileInfo\"\n\
  BEGIN\n\
    BLOCK \"040904B0\"\n\
    BEGIN\n\
      VALUE \"FileDescription\", \"Aries\\0\"\n\
      VALUE \"FileVersion\", \"{str_ver}\\0\"\n\
      VALUE \"InternalName\", \"aries\\0\"\n\
      VALUE \"LegalCopyright\", \"Aries contributors (MIT OR Apache-2.0)\\0\"\n\
      VALUE \"OriginalFilename\", \"aries.exe\\0\"\n\
      VALUE \"ProductName\", \"Aries\\0\"\n\
      VALUE \"ProductVersion\", \"{str_ver}\\0\"\n\
    END\n\
  END\n\
  BLOCK \"VarFileInfo\"\n\
  BEGIN\n\
    VALUE \"Translation\", 0x0409, 1200\n\
  END\n\
END\n"
        );
        std::fs::write(&rc_path, rc_source)
            .unwrap_or_else(|e| panic!("failed to write {}: {e}", rc_path.display()));

        let target = std::env::var("TARGET").expect("missing TARGET");
        let mut cmd =
            cc::windows_registry::find(&target, "rc.exe").unwrap_or_else(|| Command::new("rc.exe"));
        let output = cmd
            .arg("/nologo")
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .output()
            .unwrap_or_else(|e| panic!("failed to run rc.exe for {}: {e}", rc_path.display()));
        if !output.status.success() {
            panic!(
                "rc.exe failed with {}\nstdout:\n{}\nstderr:\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }

        println!("cargo:rustc-link-arg-bin=aries={}", res_path.display());
    }
}

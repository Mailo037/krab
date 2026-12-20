//! Embeds the application icon and manifest into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    // Ship the console entry point inside the single-file Windows download.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=windows/launcher.rs");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let status = std::process::Command::new(std::env::var_os("RUSTC").unwrap())
            .args([
                "--edition=2021",
                "-Copt-level=s",
                "-Cpanic=abort",
                "-Cstrip=symbols",
                "--target",
            ])
            .arg(std::env::var_os("TARGET").unwrap())
            .arg("windows/launcher.rs")
            .arg("-o")
            .arg(out.join("krab.com"))
            .status()
            .expect("build Windows console launcher");
        assert!(status.success(), "Windows console launcher failed to build");
    }

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        const MANIFEST_TEMPLATE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="dev.krab.Krab" version="{VERSION}.0"/>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>"#;
        let manifest = MANIFEST_TEMPLATE.replace(
            "{VERSION}",
            &std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into()),
        );
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/icon.ico").exists() {
            res.set_icon("assets/icon.ico");
        }
        res.set_manifest(&manifest);
        res.set("ProductName", "Krab");
        res.set("FileDescription", "Krab snipping tool");
        if let Err(e) = res.compile() {
            // A missing resource compiler must not break the build; the app
            // also sets DPI awareness at runtime.
            println!("cargo:warning=could not embed Windows resources: {e}");
        }
    }
}

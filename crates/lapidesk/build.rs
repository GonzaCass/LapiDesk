fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "LapiDesk");
        res.set("FileDescription", "LapiDesk - Lightweight Remote Desktop in Rust");
        res.set("CompanyName", "LapiDesk Open Source");
        res.set("LegalCopyright", "Copyright (c) 2026 GonzaCass (MIT License)");
        res.set("OriginalFilename", "lapidesk.exe");
        res.set("InternalName", "lapidesk");
        res.set("FileVersion", "0.1.0.0");
        res.set("ProductVersion", "0.1.0.0");
        res.set_manifest(
            r#"
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="requireAdministrator" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#,
        );
        let _ = res.compile();
    }
}

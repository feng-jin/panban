//! Stamps the Windows executable with the product version and icon.

fn main() {
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/icon.ico");
        resource.set("ProductName", "PanBan");
        resource.set("FileDescription", "PanBan 盯盘");
        resource.set("LegalCopyright", "行情数据来自公开接口，仅供个人参考");
        resource.set_version_info(winresource::VersionInfo::default());
        if let Err(error) = resource.compile() {
            println!("cargo:warning=windows resource failed: {error}");
        }
    }
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
}
